//! Tauri shell for MeirAI Lens.
//!
//! This crate stays thin: it owns the app-data paths, background scan
//! lifecycle, cache-scoped URI protocols, and commands that forward to the
//! portable `meirai-lens-engine` crate.

use meirai_lens_engine::db::{
    self, add_root as db_add_root, favorite_count, hide_folder, image_ids_for_folder,
    image_ids_for_root, list_folder_tree, list_roots, list_saved_filters, load_settings,
    open_catalog, open_reader, remove_root, save_filter, set_favorite, set_root_online,
    set_spoiler, store_settings, total_images, unhide_all_folders, unhide_folder,
};
use meirai_lens_engine::index::{
    backfill_stale_metadata, enqueue_background_thumbs, get_image_detail, image_source,
    image_source_with_state, read_raw_metadata, scan_root_with_options, BackfillAction,
    BackfillOptions, ScanOptions,
};
use meirai_lens_engine::model::{
    AppSettings, FolderVisibilityChange, ImageDetail, LibraryStatus, RawMetadataResponse,
    RemovedRoot, RootFolderTree, RootInfo, SavedFilter, ScanStatus, SearchRequest, SearchResponse,
    SortKey, PREVIEW_SPEC, THUMB_SPEC,
};
use meirai_lens_engine::rusqlite::Connection;
use meirai_lens_engine::search::{search_images as engine_search_images, SearchError};
use meirai_lens_engine::sys::{path_incurs_seek_penalty, resolve_scan_io_workers};
use meirai_lens_engine::thumbs::{cache_abs_path, CachePruneReport, ThumbService};
use meirai_lens_engine::watcher::{
    WatchDebouncer, WatchInput, WatchSet, DEFAULT_WATCH_DEBOUNCE_MS,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{Manager, State};

/// Minimum interval between full cache-prune passes when nothing changed.
const CACHE_PRUNE_INTERVAL: Duration = Duration::from_secs(300);

/// Throttle/decision state for full cache-prune passes (M6-06).
struct CacheMaintenance {
    last_prune: Mutex<Option<Instant>>,
    interval: Duration,
}

impl CacheMaintenance {
    fn new(interval: Duration) -> Self {
        Self {
            last_prune: Mutex::new(None),
            interval,
        }
    }

    fn due(&self, now: Instant) -> bool {
        match self.last_prune.lock().ok().and_then(|guard| *guard) {
            Some(last) => now.saturating_duration_since(last) >= self.interval,
            None => true,
        }
    }

    fn mark_pruned(&self, now: Instant) {
        if let Ok(mut guard) = self.last_prune.lock() {
            *guard = Some(now);
        }
    }

    /// Run a full cache prune when forced (startup/root removal/changed scan)
    /// or when the periodic interval has elapsed; otherwise skip it.
    fn prune_if_due(
        &self,
        db_path: &Path,
        thumbs: &Arc<ThumbService>,
        force: bool,
    ) -> Result<Option<CachePruneReport>, String> {
        let now = Instant::now();
        if !force && !self.due(now) {
            return Ok(None);
        }
        let report = prune_cache_with_catalog(db_path, thumbs)?;
        self.mark_pruned(Instant::now());
        Ok(Some(report))
    }
}

/// Small bounded pool of query-only SQLite readers (M6-02). Connections are
/// created lazily, returned after each query, and never shared concurrently.
struct ReadPool {
    path: PathBuf,
    max_conns: usize,
    idle: Mutex<Vec<Connection>>,
    opened: AtomicU64,
    checkouts: AtomicU64,
}

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ReadPoolStats {
    opened: u64,
    checkouts: u64,
    idle: usize,
    status_recomputes: u64,
}

impl ReadPool {
    fn new(path: PathBuf, max_conns: usize) -> Self {
        Self {
            path,
            max_conns: max_conns.max(1),
            idle: Mutex::new(Vec::new()),
            opened: AtomicU64::new(0),
            checkouts: AtomicU64::new(0),
        }
    }

    fn with_reader<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, String>,
    ) -> Result<T, String> {
        self.checkouts.fetch_add(1, Ordering::Relaxed);
        let pooled = self
            .idle
            .lock()
            .map_err(|_| "reader pool poisoned".to_string())?
            .pop();
        let conn = match pooled {
            Some(conn) => conn,
            None => {
                let conn = open_reader(&self.path).map_err(|e| e.to_string())?;
                self.opened.fetch_add(1, Ordering::Relaxed);
                conn
            }
        };
        let result = f(&conn);
        if let Ok(mut idle) = self.idle.lock() {
            if idle.len() < self.max_conns {
                idle.push(conn);
            }
        }
        result
    }

    fn opened(&self) -> u64 {
        self.opened.load(Ordering::Relaxed)
    }

    fn checkouts(&self) -> u64 {
        self.checkouts.load(Ordering::Relaxed)
    }

    fn idle_len(&self) -> usize {
        self.idle.lock().map(|guard| guard.len()).unwrap_or(0)
    }
}

#[derive(Clone)]
struct StatusSnapshot {
    version: u64,
    roots: Vec<RootInfo>,
    total_images: i64,
    favorite_count: i64,
}

struct ScanController {
    status: Mutex<ScanStatus>,
    running: AtomicBool,
    pending: AtomicBool,
    completed_seq: AtomicU64,
    /// Bumped after any catalog mutation that changes library counts/root list.
    library_version: AtomicU64,
    /// Serializes scan starts against root removal. A scan cannot start while
    /// `removing` is set, and removal refuses to run while a scan is active.
    lifecycle: Mutex<()>,
    removing: AtomicBool,
    maintenance: CacheMaintenance,
}

/// RAII reset for the `removing` lifecycle flag.
struct RemovingGuard(Arc<ScanController>);

impl RemovingGuard {
    fn acquire(scan: Arc<ScanController>) -> Result<Self, String> {
        {
            let _lifecycle = scan
                .lifecycle
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if scan.running.load(Ordering::SeqCst) {
                return Err(
                    "A folder scan is in progress. Wait for it to finish, then remove the folder."
                        .into(),
                );
            }
            scan.removing.store(true, Ordering::SeqCst);
        }
        Ok(Self(scan))
    }
}

impl Drop for RemovingGuard {
    fn drop(&mut self) {
        self.0.removing.store(false, Ordering::SeqCst);
    }
}

struct AppState {
    db_path: PathBuf,
    cache_dir: PathBuf,
    thumbs: Arc<ThumbService>,
    scan: Arc<ScanController>,
    readers: Arc<ReadPool>,
    status_cache: Mutex<Option<StatusSnapshot>>,
    status_recomputes: AtomicU64,
    /// First-paint signal from the UI; gates startup scan and backfill (M1-09).
    ui_ready: Arc<AtomicBool>,
    /// Number of active visible thumbnail/preview I/O requests; backfill pauses
    /// while this is non-zero so the UI gets disk/CPU priority (M1-08).
    ui_io_busy: Arc<AtomicUsize>,
}

impl AppState {
    fn bump_library_version(&self) {
        self.scan.library_version.fetch_add(1, Ordering::SeqCst);
    }
}

/// RAII counter around visible thumbnail/preview work.
struct UiIoBusyGuard(Arc<AtomicUsize>);

impl UiIoBusyGuard {
    fn new(counter: Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        Self(counter)
    }
}

impl Drop for UiIoBusyGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Bundle identifier used before the MeirAI Lens rebrand. Kept here only for
/// the one-time app-data migration and its tests.
const LEGACY_BUNDLE_IDENTIFIER: &str = "com.aifolderbrowser.app";

fn env_data_dir_override() -> Option<PathBuf> {
    let dir = std::env::var_os("MEIRAI_LENS_DATA_DIR")?;
    if dir.to_string_lossy().trim().is_empty() {
        None
    } else {
        Some(PathBuf::from(dir))
    }
}

fn data_dir_from_handle(app: &tauri::AppHandle) -> PathBuf {
    env_data_dir_override().unwrap_or_else(|| {
        app.path()
            .app_local_data_dir()
            .unwrap_or_else(|_| std::env::temp_dir().join("meirai-lens"))
    })
}

fn data_dir_from_app(app: &tauri::App) -> PathBuf {
    env_data_dir_override().unwrap_or_else(|| {
        app.path()
            .app_local_data_dir()
            .unwrap_or_else(|_| std::env::temp_dir().join("meirai-lens"))
    })
}

/// Location the pre-rebrand app used for its catalog/cache. Returns `None`
/// when the platform base directory cannot be determined.
fn legacy_data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|base| base.join(LEGACY_BUNDLE_IDENTIFIER))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|home| {
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join(LEGACY_BUNDLE_IDENTIFIER)
        })
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|home| PathBuf::from(home).join(".local").join("share"))
            })
            .map(|base| base.join(LEGACY_BUNDLE_IDENTIFIER))
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let target = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else if file_type.is_file() {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Copy the legacy catalog + cache into the new bundle's data directory when
/// the new catalog does not exist yet and the legacy catalog does. The legacy
/// directory is left untouched as a backup. Returns `true` when a migration
/// happened.
fn migrate_legacy_app_data(new_dir: &Path, legacy_dir: &Path) -> Result<bool, String> {
    if new_dir.join("catalog.sqlite").exists() {
        return Ok(false);
    }
    if !legacy_dir.join("catalog.sqlite").is_file() {
        return Ok(false);
    }
    std::fs::create_dir_all(new_dir)
        .map_err(|e| format!("could not create new app-data directory: {e}"))?;
    // Only migrate our own catalog + image cache. WebView browser state
    // (EBWebView), logs, and other runtime files are left alone.
    for name in ["catalog.sqlite", "catalog.sqlite-wal", "catalog.sqlite-shm"] {
        let src = legacy_dir.join(name);
        if src.is_file() {
            std::fs::copy(&src, new_dir.join(name))
                .map_err(|e| format!("could not copy legacy {name}: {e}"))?;
        }
    }
    let legacy_cache = legacy_dir.join("cache");
    if legacy_cache.is_dir() {
        copy_dir_recursive(&legacy_cache, &new_dir.join("cache"))
            .map_err(|e| format!("could not copy legacy cache: {e}"))?;
    }
    Ok(new_dir.join("catalog.sqlite").is_file())
}

fn normalize_root(input: &str) -> String {
    let trimmed = input.trim().trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return input.trim().to_string();
    }
    // Keep "C:" as "C:\" on Windows.
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        return format!("{trimmed}\\");
    }
    trimmed.to_string()
}

fn thumb_workers() -> usize {
    std::env::var("MEIRAI_LENS_THUMB_WORKERS")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|n| (1..=16).contains(n))
        .unwrap_or(12)
}

fn scan_workers_for_root(root_path: &str, scan_profile: &str) -> usize {
    let env_override = std::env::var("MEIRAI_LENS_SCAN_WORKERS")
        .ok()
        .and_then(|s| s.parse::<usize>().ok());
    let seek_penalty = path_incurs_seek_penalty(Path::new(root_path));
    resolve_scan_io_workers(scan_profile, seek_penalty, env_override)
}

/// Thumbnail/preview cache budget in bytes, configurable in MiB (default 2048
/// MiB = 2 GiB, enough for the full ~1 GiB 22.5k thumbnail cache).
fn cache_budget_bytes() -> u64 {
    let mb = std::env::var("MEIRAI_LENS_CACHE_BUDGET_MB")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(2048);
    mb.saturating_mul(1024 * 1024)
}

fn watch_debounce_ms() -> u64 {
    std::env::var("MEIRAI_LENS_WATCH_DEBOUNCE_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|ms| (50..=60_000).contains(ms))
        .unwrap_or(DEFAULT_WATCH_DEBOUNCE_MS)
}

fn update_status(scan: &ScanController, f: impl FnOnce(&mut ScanStatus)) {
    if let Ok(mut status) = scan.status.lock() {
        f(&mut status);
    }
}

/// Start a background scan unless one is already running. A request that
/// arrives mid-scan is remembered and starts automatically when the current
/// scan/thumbnail pass finishes.
fn trigger_scan(db_path: PathBuf, thumbs: Arc<ThumbService>, scan: Arc<ScanController>) -> bool {
    let _lifecycle = scan
        .lifecycle
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if scan.removing.load(Ordering::SeqCst) {
        // Folder removal owns catalog mutation right now; do not start a scan
        // that could race the delete. Watcher events re-trigger on later bursts.
        return false;
    }
    if scan.running.swap(true, Ordering::SeqCst) {
        scan.pending.store(true, Ordering::SeqCst);
        return false;
    }
    update_status(&scan, |s| {
        *s = ScanStatus {
            running: true,
            phase: "starting".into(),
            message: "Preparing scan".into(),
            ..Default::default()
        };
    });
    drop(_lifecycle);
    std::thread::Builder::new()
        .name("afb-scan".into())
        .spawn(move || {
            let result = run_scan_cycle(&db_path, &thumbs, &scan);
            if let Err(err) = result {
                update_status(&scan, |s| {
                    s.message = format!("Scan failed: {err}");
                    s.errors += 1;
                });
            }
            update_status(&scan, |s| {
                s.running = false;
                s.phase = "idle".into();
            });
            scan.library_version.fetch_add(1, Ordering::SeqCst);
            scan.completed_seq.fetch_add(1, Ordering::SeqCst);
            scan.running.store(false, Ordering::SeqCst);
            if scan.pending.swap(false, Ordering::SeqCst) {
                let _ = trigger_scan(db_path, thumbs, scan);
            }
        })
        .expect("spawn scan thread");
    true
}

fn run_scan_cycle(
    db_path: &Path,
    thumbs: &Arc<ThumbService>,
    scan: &Arc<ScanController>,
) -> Result<(), String> {
    let mut conn = open_catalog(db_path).map_err(|e| e.to_string())?;
    let settings = load_settings(&conn);
    let roots = list_roots(&conn).map_err(|e| e.to_string())?;
    update_status(scan, |s| {
        s.running = true;
        s.phase = "scanning".into();
        s.roots_total = roots.len();
        s.files_seen = 0;
        s.indexed = 0;
        s.unchanged = 0;
        s.errors = 0;
        s.thumbs_done = 0;
        s.thumbs_total = 0;
        s.message = if roots.is_empty() {
            "No folders yet".into()
        } else {
            "Scanning folders".into()
        };
    });

    let tuples: Vec<(i64, String)> = roots
        .iter()
        .map(|root| (root.id, root.path.clone()))
        .collect();
    let online: Vec<bool> = roots
        .iter()
        .map(|root| Path::new(&root.path).is_dir())
        .collect();
    // M1-12: rebuild the low-priority background thumbnail queue from online
    // catalog rows lacking cache files immediately at startup, before waiting
    // for the filesystem scan. M1-11: error rows are skipped in the engine.
    let _ = enqueue_background_thumbs(&conn, &tuples, thumbs.cache_dir(), &online, thumbs);
    let mut scan_changed = false;
    for (root_index, root) in roots.iter().enumerate() {
        let available = online[root_index];
        let _ = set_root_online(&conn, root.id, available);
        if !available {
            // Offline roots are skipped without being counted as errors; the
            // status message explains why the folder was not scanned.
            update_status(scan, |s| {
                s.message = format!("Folder offline: {}", root.path);
            });
            continue;
        }
        update_status(scan, |s| {
            s.message = format!("Scanning {}", root.path);
        });
        let base_seen = scan.status.lock().map(|s| s.files_seen).unwrap_or(0);
        let base_indexed = scan.status.lock().map(|s| s.indexed).unwrap_or(0);
        let base_unchanged = scan.status.lock().map(|s| s.unchanged).unwrap_or(0);
        let base_errors = scan.status.lock().map(|s| s.errors).unwrap_or(0);
        let workers = scan_workers_for_root(&root.path, &settings.scan_profile);
        let outcome = scan_root_with_options(
            &mut conn,
            root.id,
            &root.path,
            ScanOptions::with_workers(workers),
            |progress| {
                update_status(scan, |s| {
                    s.files_seen = base_seen + progress.files_seen;
                    s.indexed = base_indexed + progress.indexed;
                    s.unchanged = base_unchanged + progress.unchanged;
                    s.errors = base_errors + progress.errors;
                });
            },
        );
        match outcome {
            Ok(out) => {
                if out.indexed > 0 || out.missing_marked > 0 {
                    scan_changed = true;
                }
                update_status(scan, |s| {
                    s.files_seen = base_seen + out.files_seen;
                    s.indexed = base_indexed + out.indexed;
                    s.unchanged = base_unchanged + out.unchanged;
                    s.errors = base_errors + out.errors;
                });
            }
            Err(err) => {
                update_status(scan, |s| {
                    s.errors = base_errors + 1;
                    s.message = format!("Scan problem: {}", err.message);
                });
            }
        }
    }

    // Queue rows discovered or changed by the scan. Jobs already queued by the
    // startup resume (or by visible viewport requests) are deduplicated; cache
    // hits are skipped; error rows are never queued.
    enqueue_background_thumbs(&conn, &tuples, thumbs.cache_dir(), &online, thumbs)
        .map_err(|e| e.message)?;
    drop(conn);
    track_background_thumbs(thumbs, scan);
    if let Err(err) = scan.maintenance.prune_if_due(db_path, thumbs, scan_changed) {
        eprintln!("MeirAI Lens: cache prune failed: {err}");
    }
    Ok(())
}

/// Reflect the current background thumbnail queue in the scan status and wait
/// until it drains (including jobs resumed at startup or requested by the UI).
fn track_background_thumbs(thumbs: &Arc<ThumbService>, scan: &Arc<ScanController>) {
    let (pending, _, _) = thumbs.stats();
    if pending == 0 {
        update_status(scan, |s| {
            s.phase = "idle".into();
            s.thumbs_done = 0;
            s.thumbs_total = 0;
            s.message = "Up to date".into();
        });
        return;
    }
    let mut total = pending as u64;
    update_status(scan, |s| {
        s.phase = "thumbs".into();
        s.thumbs_total = total;
        s.thumbs_done = 0;
        s.message = format!("Building thumbnails ({total} queued)");
    });
    loop {
        let (pending, _, _) = thumbs.stats();
        if pending == 0 {
            break;
        }
        if pending as u64 > total {
            total = pending as u64;
        }
        let done = total.saturating_sub(pending as u64);
        update_status(scan, |s| {
            s.thumbs_done = done;
            s.thumbs_total = total;
        });
        std::thread::sleep(Duration::from_millis(250));
    }
    update_status(scan, |s| {
        s.thumbs_done = total;
        s.thumbs_total = total;
        s.phase = "idle".into();
        s.message = "Up to date".into();
    });
}

/// Low-priority metadata-only parser-version backfill (M1-08). Waits for the
/// first-paint signal, pauses while a scan or visible preview/thumbnail I/O is
/// active, and updates stale rows in small committed batches so an interrupted
/// pass resumes on the next launch. Never touches thumbnail/preview caches.
fn run_backfill_thread(
    db_path: &Path,
    scan: &Arc<ScanController>,
    ui_ready: &Arc<AtomicBool>,
    ui_io_busy: &Arc<AtomicUsize>,
) -> Result<(), String> {
    while !ui_ready.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut conn = open_catalog(db_path).map_err(|e| e.to_string())?;
    let roots = list_roots(&conn).map_err(|e| e.to_string())?;
    if roots.is_empty() {
        return Ok(());
    }
    let tuples: Vec<(i64, String)> = roots
        .iter()
        .map(|root| (root.id, root.path.clone()))
        .collect();
    let options = BackfillOptions::default();
    let outcome = backfill_stale_metadata(&mut conn, &tuples, &options, |_progress| {
        if scan.running.load(Ordering::SeqCst) || ui_io_busy.load(Ordering::SeqCst) > 0 {
            BackfillAction::Pause
        } else {
            BackfillAction::Continue
        }
    })
    .map_err(|e| e.message)?;
    if outcome.updated > 0 || outcome.skipped > 0 {
        eprintln!(
            "MeirAI Lens: metadata backfill updated {} rows ({} skipped, {} errors)",
            outcome.updated, outcome.skipped, outcome.errors
        );
    }
    Ok(())
}

/// Startup background queue rebuild when the filesystem autoscan is disabled
/// (for example seeded test data). Does not scan folders.
fn resume_background_queue(
    db_path: &Path,
    thumbs: &Arc<ThumbService>,
    scan: &Arc<ScanController>,
    readers: &Arc<ReadPool>,
) -> Result<(), String> {
    let roots = readers.with_reader(|conn| list_roots(conn).map_err(|e| e.to_string()))?;
    if roots.is_empty() {
        return Ok(());
    }
    let tuples: Vec<(i64, String)> = roots
        .iter()
        .map(|root| (root.id, root.path.clone()))
        .collect();
    let online: Vec<bool> = roots
        .iter()
        .map(|root| Path::new(&root.path).is_dir())
        .collect();
    readers.with_reader(|conn| {
        enqueue_background_thumbs(conn, &tuples, thumbs.cache_dir(), &online, thumbs)
            .map(|_| ())
            .map_err(|e| e.message)
    })?;
    track_background_thumbs(thumbs, scan);
    if let Err(err) = scan.maintenance.prune_if_due(db_path, thumbs, true) {
        eprintln!("MeirAI Lens: cache prune failed: {err}");
    }
    Ok(())
}

/// Remove orphan/old-fingerprint cache files and enforce the configured LRU
/// budget against current catalog fingerprints (M1-13).
fn prune_cache_with_catalog(
    db_path: &Path,
    thumbs: &Arc<ThumbService>,
) -> Result<CachePruneReport, String> {
    let conn = open_reader(db_path).map_err(|e| e.to_string())?;
    let mut valid: HashSet<PathBuf> = HashSet::new();
    {
        let mut stmt = conn
            .prepare("SELECT id, size_bytes, mtime_ns FROM images")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (id, size, mtime) = row.map_err(|e| e.to_string())?;
            for spec in [THUMB_SPEC, PREVIEW_SPEC] {
                valid.insert(cache_abs_path(thumbs.cache_dir(), id, size, mtime, spec));
            }
        }
    }
    let report = thumbs.prune_cache(Some(&valid))?;
    if report.orphan_files_removed > 0 || report.lru_files_removed > 0 {
        eprintln!(
            "MeirAI Lens: cache prune removed {} orphan files ({} bytes) and {} LRU files ({} bytes); {} bytes remain",
            report.orphan_files_removed,
            report.orphan_bytes_removed,
            report.lru_files_removed,
            report.lru_bytes_removed,
            report.remaining_bytes
        );
    }
    Ok(report)
}

/// Debounced filesystem watcher loop (M1-10). Native events are filtered
/// (temp/partial/non-image ignored) and coalesced; overflow notices become an
/// incremental rescan; watcher-triggered scans run low priority and wait while
/// a visible preview/thumbnail request or another scan is active.
const WATCH_ROOT_SYNC_INTERVAL: Duration = Duration::from_secs(2);

fn watcher_wait_timeout(
    now: Instant,
    last_sync: Option<Instant>,
    debounce_deadline: Option<Instant>,
) -> Duration {
    // Block until the next root sync (2 s) or debounce deadline instead of
    // spinning at 10 Hz while idle. Filesystem events still wake recv immediately.
    let until_sync = last_sync
        .map(|last| (last + WATCH_ROOT_SYNC_INTERVAL).saturating_duration_since(now))
        .unwrap_or(Duration::ZERO);
    let mut timeout = until_sync.max(Duration::from_millis(1));
    if let Some(deadline) = debounce_deadline {
        timeout = timeout.min(
            deadline
                .saturating_duration_since(now)
                .max(Duration::from_millis(1)),
        );
    }
    timeout
}

fn run_watcher_thread(
    db_path: &Path,
    thumbs: &Arc<ThumbService>,
    scan: &Arc<ScanController>,
    readers: &Arc<ReadPool>,
    ui_ready: &Arc<AtomicBool>,
    ui_io_busy: &Arc<AtomicUsize>,
) -> Result<(), String> {
    while !ui_ready.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(100));
    }
    let (tx, rx) = mpsc::channel::<WatchInput>();
    let mut watcher = WatchSet::new(tx)?;
    let mut debouncer = WatchDebouncer::new(Duration::from_millis(watch_debounce_ms()));
    let mut last_sync: Option<Instant> = None;
    loop {
        let now = Instant::now();
        if last_sync
            .map(|t| now.saturating_duration_since(t) >= WATCH_ROOT_SYNC_INTERVAL)
            .unwrap_or(true)
        {
            if let Ok(roots) =
                readers.with_reader(|conn| list_roots(conn).map_err(|e| e.to_string()))
            {
                let paths: Vec<PathBuf> = roots
                    .into_iter()
                    .map(|root| PathBuf::from(root.path))
                    .collect();
                watcher.sync_roots(&paths);
            }
            last_sync = Some(now);
        }
        let timeout = watcher_wait_timeout(Instant::now(), last_sync, debouncer.next_deadline());
        match rx.recv_timeout(timeout) {
            Ok(input) => debouncer.record(input, Instant::now()),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        while let Ok(input) = rx.try_recv() {
            debouncer.record(input, Instant::now());
        }
        if debouncer.poll(Instant::now()).is_some() {
            loop {
                while rx.try_recv().is_ok() {}
                if ui_io_busy.load(Ordering::SeqCst) == 0 && !scan.running.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            // If every enabled root has gone offline, skip the rescan (no
            // watcher-originated error/event storm); re-sync will watch it
            // again when the drive/folder comes back.
            let any_online = readers
                .with_reader(|conn| list_roots(conn).map_err(|e| e.to_string()))
                .map(|roots| roots.iter().any(|root| Path::new(&root.path).is_dir()))
                .unwrap_or(false);
            if any_online {
                let _ = trigger_scan(db_path.to_path_buf(), thumbs.clone(), scan.clone());
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

#[tauri::command]
fn library_status(state: State<'_, AppState>) -> Result<LibraryStatus, String> {
    let version = state.scan.library_version.load(Ordering::SeqCst);
    let cached = state
        .status_cache
        .lock()
        .map_err(|_| "status cache poisoned".to_string())?
        .as_ref()
        .filter(|snapshot| snapshot.version == version)
        .cloned();
    let snapshot = match cached {
        Some(snapshot) => snapshot,
        None => {
            state.status_recomputes.fetch_add(1, Ordering::Relaxed);
            let snapshot = state.readers.with_reader(|conn| {
                let roots = list_roots(conn).map_err(|e| e.to_string())?;
                let total = total_images(conn).map_err(|e| e.to_string())?;
                let favs = favorite_count(conn).map_err(|e| e.to_string())?;
                Ok(StatusSnapshot {
                    version,
                    roots,
                    total_images: total,
                    favorite_count: favs,
                })
            })?;
            if let Ok(mut guard) = state.status_cache.lock() {
                let replace = guard
                    .as_ref()
                    .map(|existing| existing.version <= snapshot.version)
                    .unwrap_or(true);
                if replace {
                    *guard = Some(snapshot.clone());
                }
            }
            snapshot
        }
    };
    let scan = state
        .scan
        .status
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();
    Ok(LibraryStatus {
        roots: snapshot.roots,
        scan,
        total_images: snapshot.total_images,
        favorite_count: snapshot.favorite_count,
        parser_version: meirai_lens_engine::metadata::PARSER_VERSION,
        scan_seq: state.scan.completed_seq.load(Ordering::SeqCst),
        db_path: state.db_path.to_string_lossy().to_string(),
        cache_dir: state.cache_dir.to_string_lossy().to_string(),
    })
}

#[tauri::command]
fn read_pool_stats_cmd(state: State<'_, AppState>) -> ReadPoolStats {
    ReadPoolStats {
        opened: state.readers.opened(),
        checkouts: state.readers.checkouts(),
        idle: state.readers.idle_len(),
        status_recomputes: state.status_recomputes.load(Ordering::Relaxed),
    }
}

#[tauri::command]
async fn add_root(state: State<'_, AppState>, path: String) -> Result<RootInfo, String> {
    let normalized = normalize_root(&path);
    if !Path::new(&normalized).is_dir() {
        return Err(format!("Not a folder: {normalized}"));
    }
    let db_path = state.db_path.clone();
    let normalized_clone = normalized.clone();
    let root_id = tauri::async_runtime::spawn_blocking(move || -> Result<i64, String> {
        let conn = open_catalog(&db_path).map_err(|e| e.to_string())?;
        db_add_root(&conn, &normalized_clone).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;

    state.bump_library_version();
    trigger_scan(
        state.db_path.clone(),
        state.thumbs.clone(),
        state.scan.clone(),
    );

    let roots = state
        .readers
        .with_reader(|conn| list_roots(conn).map_err(|e| e.to_string()))?;
    roots
        .into_iter()
        .find(|r| r.id == root_id)
        .ok_or_else(|| "Folder was added but could not be read back".to_string())
}

/// Called by the frontend after the first catalog frame has painted (M1-09).
/// Releases the catalog-first startup scan and the low-priority metadata
/// backfill; repeated/StrictMode calls are harmless.
#[tauri::command]
fn startup_ready(state: State<'_, AppState>) -> bool {
    let no_autoscan = std::env::var("MEIRAI_LENS_NO_AUTOSCAN").ok().as_deref() == Some("1");
    let mut started_scan = false;
    if !no_autoscan && !state.scan.running.load(Ordering::SeqCst) {
        if let Ok(roots) = state
            .readers
            .with_reader(|conn| list_roots(conn).map_err(|e| e.to_string()))
        {
            if !roots.is_empty() {
                started_scan = trigger_scan(
                    state.db_path.clone(),
                    state.thumbs.clone(),
                    state.scan.clone(),
                );
            }
        }
    }
    // Set readiness after trigger_scan marks the scan running, so the backfill
    // thread either pauses for the scan or starts immediately when autoscan is off.
    state.ui_ready.store(true, Ordering::SeqCst);
    started_scan
}

#[tauri::command]
fn rescan(state: State<'_, AppState>) -> bool {
    // A manual Rescan also clears transient thumbnail-failure backoff so the
    // queue rebuild after the scan retries failed rows immediately.
    state.thumbs.clear_retry_backoff();
    trigger_scan(
        state.db_path.clone(),
        state.thumbs.clone(),
        state.scan.clone(),
    )
}

#[tauri::command]
async fn remove_root_cmd(state: State<'_, AppState>, id: i64) -> Result<RemovedRoot, String> {
    // Reject removal while a scan is active and block new/watcher scans until
    // the catalog delete and queue cleanup have finished.
    let _removing = RemovingGuard::acquire(state.scan.clone())?;
    let db_path = state.db_path.clone();
    let (removed, removed_ids) =
        tauri::async_runtime::spawn_blocking(move || -> Result<(RemovedRoot, Vec<i64>), String> {
            let conn = open_catalog(&db_path).map_err(|e| e.to_string())?;
            let ids = image_ids_for_root(&conn, id).map_err(|e| e.to_string())?;
            let removed = remove_root(&conn, id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "Folder is no longer in the library".to_string())?;
            Ok((removed, ids))
        })
        .await
        .map_err(|e| e.to_string())??;

    state.bump_library_version();
    // Drop queued/backoff jobs for the removed images and forget their viewport
    // protection. In-flight workers cancel and discard any cache output.
    let removed_set: HashSet<i64> = removed_ids.into_iter().collect();
    state.thumbs.drop_images(&removed_set);

    // If the last folder was removed, reflect the empty library in status.
    if let Ok(true) = state.readers.with_reader(|conn| {
        list_roots(conn)
            .map(|roots| roots.is_empty())
            .map_err(|e| e.to_string())
    }) {
        update_status(&state.scan, |s| {
            s.phase = "idle".into();
            s.message = "No folders yet".into();
            s.roots_total = 0;
            s.thumbs_done = 0;
            s.thumbs_total = 0;
        });
    }

    // Reclaim orphaned thumbnail/preview cache files in the background after
    // cancelled in-flight renders (if any) have finished writing/cleanup.
    let cleanup_db = state.db_path.clone();
    let cleanup_thumbs = state.thumbs.clone();
    let cleanup_scan = state.scan.clone();
    let cleanup_ids = removed_set;
    if !cleanup_ids.is_empty() {
        let _ = std::thread::Builder::new()
            .name("afb-cache-clean".into())
            .spawn(move || {
                cleanup_thumbs.wait_images_done(&cleanup_ids, Duration::from_secs(15));
                if let Err(err) =
                    cleanup_scan
                        .maintenance
                        .prune_if_due(&cleanup_db, &cleanup_thumbs, true)
                {
                    eprintln!("MeirAI Lens: cache prune after folder removal failed: {err}");
                }
            });
    }
    Ok(removed)
}

#[tauri::command]
async fn search_images(
    state: State<'_, AppState>,
    request: SearchRequest,
) -> Result<SearchResponse, String> {
    let readers = state.readers.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<SearchResponse, String> {
        readers.with_reader(|conn| {
            engine_search_images(conn, &request).map_err(|e: SearchError| e.message)
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn get_image_detail_cmd(
    state: State<'_, AppState>,
    id: i64,
) -> Result<Option<ImageDetail>, String> {
    let readers = state.readers.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<Option<ImageDetail>, String> {
        readers.with_reader(|conn| get_image_detail(conn, id).map_err(|e| e.message))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn raw_metadata(state: State<'_, AppState>, id: i64) -> Result<RawMetadataResponse, String> {
    let readers = state.readers.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<RawMetadataResponse, String> {
        readers.with_reader(|conn| read_raw_metadata(conn, id).map_err(|e| e.message))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn set_favorite_cmd(
    state: State<'_, AppState>,
    id: i64,
    favorite: bool,
) -> Result<bool, String> {
    let db_path = state.db_path.clone();
    let ok = tauri::async_runtime::spawn_blocking(move || -> Result<bool, String> {
        let conn = open_catalog(&db_path).map_err(|e| e.to_string())?;
        set_favorite(&conn, id, favorite).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    if ok {
        state.bump_library_version();
    }
    Ok(ok)
}

/// Frontend reports the currently visible gallery image IDs so LRU cache
/// pruning never evicts thumbnails/previews for the current viewport (M1-13).
#[tauri::command]
fn set_visible_images(state: State<'_, AppState>, ids: Vec<i64>) {
    state.thumbs.set_visible_ids(ids);
}

#[tauri::command]
async fn ensure_thumbnail(state: State<'_, AppState>, id: i64) -> Result<String, String> {
    let readers = state.readers.clone();
    let thumbs = state.thumbs.clone();
    let ui_io_busy = state.ui_io_busy.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<String, String> {
        let _busy = UiIoBusyGuard::new(ui_io_busy);
        let (src, size, mtime, state) = readers.with_reader(|conn| {
            image_source_with_state(conn, id)
                .map_err(|e| e.message)?
                .ok_or_else(|| "Image not found".to_string())
        })?;
        if state == "error" {
            return Err("Image metadata could not be read; thumbnail skipped".into());
        }
        let path = thumbs.ensure_thumbnail(id, &src, size, mtime)?;
        Ok(path.to_string_lossy().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn ensure_preview(state: State<'_, AppState>, id: i64) -> Result<String, String> {
    let readers = state.readers.clone();
    let thumbs = state.thumbs.clone();
    let ui_io_busy = state.ui_io_busy.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<String, String> {
        let _busy = UiIoBusyGuard::new(ui_io_busy);
        let (src, size, mtime, state) = readers.with_reader(|conn| {
            image_source_with_state(conn, id)
                .map_err(|e| e.message)?
                .ok_or_else(|| "Image not found".to_string())
        })?;
        if state == "error" {
            return Err("Image metadata could not be read; preview skipped".into());
        }
        let path = thumbs.ensure_preview(id, &src, size, mtime)?;
        Ok(path.to_string_lossy().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn resolve_source(id: i64, readers: &ReadPool) -> Result<PathBuf, String> {
    let src = readers.with_reader(|conn| {
        let (src, _, _) = image_source(conn, id)
            .map_err(|e| e.message)?
            .ok_or_else(|| "Image not found".to_string())?;
        Ok(src)
    })?;
    if !src.is_file() {
        return Err("Original file is offline or missing".into());
    }
    Ok(src)
}

#[tauri::command]
async fn open_image(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    let readers = state.readers.clone();
    let path = tauri::async_runtime::spawn_blocking(move || resolve_source(id, &readers))
        .await
        .map_err(|e| e.to_string())??;
    platform::open_path(&path)
}

#[tauri::command]
async fn reveal_image(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    let readers = state.readers.clone();
    let path = tauri::async_runtime::spawn_blocking(move || resolve_source(id, &readers))
        .await
        .map_err(|e| e.to_string())??;
    platform::reveal_path(&path)
}

#[tauri::command]
fn list_filters(state: State<'_, AppState>) -> Result<Vec<SavedFilter>, String> {
    state
        .readers
        .with_reader(|conn| list_saved_filters(conn).map_err(|e| e.to_string()))
}

#[tauri::command]
async fn save_filter_cmd(
    state: State<'_, AppState>,
    name: String,
    query: String,
    sort: SortKey,
) -> Result<i64, String> {
    let db_path = state.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<i64, String> {
        let conn = open_catalog(&db_path).map_err(|e| e.to_string())?;
        save_filter(&conn, name.trim(), query.trim(), sort).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn list_folder_tree_cmd(state: State<'_, AppState>) -> Result<Vec<RootFolderTree>, String> {
    state
        .readers
        .with_reader(|conn| list_folder_tree(conn).map_err(|e| e.to_string()))
}

#[tauri::command]
async fn hide_folder_cmd(
    state: State<'_, AppState>,
    root_id: i64,
    rel_path: String,
) -> Result<FolderVisibilityChange, String> {
    let db_path = state.db_path.clone();
    let change =
        tauri::async_runtime::spawn_blocking(move || -> Result<FolderVisibilityChange, String> {
            let conn = open_catalog(&db_path).map_err(|e| e.to_string())?;
            hide_folder(&conn, root_id, &rel_path).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())??;
    state.bump_library_version();
    // Cancel queued/backoff jobs for newly hidden images, but keep cached
    // thumbnail/preview files so unhide is instant.
    if let Ok(ids) = state.readers.with_reader(|conn| {
        image_ids_for_folder(conn, root_id, &change.rel_path, true).map_err(|e| e.to_string())
    }) {
        let ids: HashSet<i64> = ids.into_iter().collect();
        state.thumbs.drop_images(&ids);
    }
    Ok(change)
}

#[tauri::command]
async fn unhide_folder_cmd(
    state: State<'_, AppState>,
    root_id: i64,
    rel_path: String,
) -> Result<FolderVisibilityChange, String> {
    let db_path = state.db_path.clone();
    let result =
        tauri::async_runtime::spawn_blocking(move || -> Result<FolderVisibilityChange, String> {
            let conn = open_catalog(&db_path).map_err(|e| e.to_string())?;
            unhide_folder(&conn, root_id, &rel_path).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())??;
    state.bump_library_version();
    Ok(result)
}

#[tauri::command]
async fn unhide_all_folders_cmd(state: State<'_, AppState>) -> Result<u64, String> {
    let db_path = state.db_path.clone();
    let restored = tauri::async_runtime::spawn_blocking(move || -> Result<u64, String> {
        let conn = open_catalog(&db_path).map_err(|e| e.to_string())?;
        unhide_all_folders(&conn).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    state.bump_library_version();
    Ok(restored)
}

#[tauri::command]
async fn set_spoiler_cmd(
    state: State<'_, AppState>,
    id: i64,
    spoiled: bool,
) -> Result<bool, String> {
    let db_path = state.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<bool, String> {
        let conn = open_catalog(&db_path).map_err(|e| e.to_string())?;
        set_spoiler(&conn, id, spoiled).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn delete_filter_cmd(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    let db_path = state.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let conn = open_catalog(&db_path).map_err(|e| e.to_string())?;
        db::delete_saved_filter(&conn, id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn get_settings_cmd(state: State<'_, AppState>) -> Result<AppSettings, String> {
    let readers = state.readers.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<AppSettings, String> {
        Ok(readers.with_reader(|conn| Ok(load_settings(conn)))?)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn save_settings_cmd(
    state: State<'_, AppState>,
    settings: AppSettings,
) -> Result<AppSettings, String> {
    let db_path = state.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<AppSettings, String> {
        let conn = open_catalog(&db_path).map_err(|e| e.to_string())?;
        store_settings(&conn, &settings).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

// ---------------------------------------------------------------------------
// Cache-scoped image protocol
// ---------------------------------------------------------------------------

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                out.push(((h << 4) | l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn serve_cache_file(cache_dir: &Path, request_path: &str) -> tauri::http::Response<Vec<u8>> {
    let decoded = percent_decode(request_path);
    #[cfg(windows)]
    let candidate_str = decoded.trim_start_matches('/');
    #[cfg(not(windows))]
    let candidate_str = decoded.as_str();
    let not_found = || {
        tauri::http::Response::builder()
            .status(404)
            .header("Content-Type", "text/plain")
            .body(b"Not found".to_vec())
            .unwrap()
    };
    let Ok(candidate) = PathBuf::from(candidate_str).canonicalize() else {
        return not_found();
    };
    let Ok(cache_canon) = cache_dir.canonicalize() else {
        return not_found();
    };
    if !candidate.starts_with(&cache_canon) || !candidate.is_file() {
        return not_found();
    }
    match std::fs::read(&candidate) {
        Ok(bytes) => tauri::http::Response::builder()
            .status(200)
            .header("Content-Type", "image/jpeg")
            .header("Cache-Control", "public, max-age=31536000, immutable")
            .body(bytes)
            .unwrap(),
        Err(_) => not_found(),
    }
}

// ---------------------------------------------------------------------------
// Platform actions (small module to keep the rest portable)
// ---------------------------------------------------------------------------

mod platform {
    use std::path::Path;

    pub fn open_path(path: &Path) -> Result<(), String> {
        let s = path.to_string_lossy();
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            std::process::Command::new("explorer.exe")
                .raw_arg(format!("\"{s}\""))
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("Could not open file: {e}"))
        }
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("open")
                .arg(path)
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("Could not open file: {e}"))
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            std::process::Command::new("xdg-open")
                .arg(path)
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("Could not open file: {e}"))
        }
    }

    pub fn reveal_path(path: &Path) -> Result<(), String> {
        let s = path.to_string_lossy();
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            std::process::Command::new("explorer.exe")
                .raw_arg(format!("/select,\"{s}\""))
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("Could not reveal file: {e}"))
        }
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("open")
                .arg("-R")
                .arg(path)
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("Could not reveal file: {e}"))
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let parent = path.parent().unwrap_or(path);
            std::process::Command::new("xdg-open")
                .arg(parent)
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("Could not reveal file: {e}"))
        }
    }
}

// ---------------------------------------------------------------------------
// App startup
// ---------------------------------------------------------------------------

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .register_uri_scheme_protocol("thumb", |app, request| {
            let dir = data_dir_from_handle(app.app_handle()).join("cache");
            serve_cache_file(&dir, request.uri().path())
        })
        .register_uri_scheme_protocol("preview", |app, request| {
            let dir = data_dir_from_handle(app.app_handle()).join("cache");
            serve_cache_file(&dir, request.uri().path())
        })
        .setup(|app| {
            let data_dir = data_dir_from_app(app);
            // One-time legacy → MeirAI Lens data migration. Only applies to
            // the default bundle directory (not explicit env overrides).
            if env_data_dir_override().is_none() {
                if let Some(legacy_dir) = legacy_data_dir() {
                    match migrate_legacy_app_data(&data_dir, &legacy_dir) {
                        Ok(true) => eprintln!(
                            "MeirAI Lens: migrated legacy app data from {} to {}",
                            legacy_dir.display(),
                            data_dir.display()
                        ),
                        Ok(false) => {}
                        Err(err) => eprintln!("MeirAI Lens: legacy data migration skipped: {err}"),
                    }
                }
            }
            let db_path = data_dir.join("catalog.sqlite");
            let cache_dir = data_dir.join("cache");
            std::fs::create_dir_all(&cache_dir).map_err(|e| e.to_string())?;
            let conn = open_catalog(&db_path).map_err(|e| e.to_string())?;

            // Dev / test convenience: seed an initial root if the catalog is
            // empty. Normal use adds folders through the folder picker.
            let initial_root = std::env::var("MEIRAI_LENS_INITIAL_ROOT").ok();
            if let Some(root) = initial_root.as_deref() {
                let root = normalize_root(root);
                if Path::new(&root).is_dir() {
                    let _ = db_add_root(&conn, &root);
                }
            }
            let roots = list_roots(&conn)?;
            drop(conn);

            let thumbs = Arc::new(ThumbService::with_cache_budget(
                cache_dir.clone(),
                thumb_workers(),
                cache_budget_bytes(),
            ));
            let scan = Arc::new(ScanController {
                status: Mutex::new(ScanStatus {
                    phase: "idle".into(),
                    message: if roots.is_empty() {
                        "No folders yet".into()
                    } else {
                        "Ready".into()
                    },
                    ..Default::default()
                }),
                running: AtomicBool::new(false),
                pending: AtomicBool::new(false),
                completed_seq: AtomicU64::new(0),
                library_version: AtomicU64::new(0),
                lifecycle: Mutex::new(()),
                removing: AtomicBool::new(false),
                maintenance: CacheMaintenance::new(CACHE_PRUNE_INTERVAL),
            });
            let readers = Arc::new(ReadPool::new(db_path.clone(), 4));
            let ui_ready = Arc::new(AtomicBool::new(false));
            let ui_io_busy = Arc::new(AtomicUsize::new(0));
            let state = AppState {
                db_path: db_path.clone(),
                cache_dir,
                thumbs: thumbs.clone(),
                scan: scan.clone(),
                readers: readers.clone(),
                status_cache: Mutex::new(None),
                status_recomputes: AtomicU64::new(0),
                ui_ready: ui_ready.clone(),
                ui_io_busy: ui_io_busy.clone(),
            };
            app.manage(state);

            if !roots.is_empty() {
                // M1-08: low-priority metadata-only parser backfill thread. It
                // waits for first paint, then pauses while a scan or visible
                // thumbnail/preview I/O is active.
                let backfill_db = db_path.clone();
                let backfill_scan = scan.clone();
                let backfill_ready = ui_ready.clone();
                let backfill_busy = ui_io_busy.clone();
                std::thread::Builder::new()
                    .name("afb-backfill".into())
                    .spawn(move || {
                        if let Err(err) = run_backfill_thread(
                            &backfill_db,
                            &backfill_scan,
                            &backfill_ready,
                            &backfill_busy,
                        ) {
                            eprintln!("MeirAI Lens: metadata backfill failed: {err}");
                        }
                    })
                    .ok();

                let no_autoscan =
                    std::env::var("MEIRAI_LENS_NO_AUTOSCAN").ok().as_deref() == Some("1");
                if no_autoscan {
                    // M1-12: even without a startup catalog scan, resume the
                    // low-priority background thumbnail queue for catalog rows
                    // lacking cache files.
                    let db_path = db_path.clone();
                    let thumbs = thumbs.clone();
                    let scan = scan.clone();
                    let readers = readers.clone();
                    std::thread::Builder::new()
                        .name("afb-thumb-resume".into())
                        .spawn(move || {
                            if let Err(err) =
                                resume_background_queue(&db_path, &thumbs, &scan, &readers)
                            {
                                eprintln!("MeirAI Lens: thumbnail queue resume failed: {err}");
                            }
                        })
                        .ok();
                }
                // M1-09: normal startup does not scan here. The frontend calls
                // `startup_ready` after the catalog's first frame is painted,
                // which starts the background incremental scan.
            }

            // M1-10: debounced low-priority filesystem watcher. Always spawn
            // (it syncs enabled roots every 2 s, so roots added later are
            // watched too); offline roots are skipped and watcher-triggered
            // scans pause while a visible preview/thumbnail request is active.
            let watch_db = db_path.clone();
            let watch_thumbs = thumbs.clone();
            let watch_scan = scan.clone();
            let watch_readers = readers.clone();
            let watch_ready = ui_ready.clone();
            let watch_busy = ui_io_busy.clone();
            std::thread::Builder::new()
                .name("afb-watch".into())
                .spawn(move || {
                    if let Err(err) = run_watcher_thread(
                        &watch_db,
                        &watch_thumbs,
                        &watch_scan,
                        &watch_readers,
                        &watch_ready,
                        &watch_busy,
                    ) {
                        eprintln!("MeirAI Lens: filesystem watcher stopped: {err}");
                    }
                })
                .ok();
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            library_status,
            read_pool_stats_cmd,
            add_root,
            startup_ready,
            rescan,
            remove_root_cmd,
            search_images,
            get_image_detail_cmd,
            raw_metadata,
            set_favorite_cmd,
            set_spoiler_cmd,
            set_visible_images,
            ensure_thumbnail,
            ensure_preview,
            open_image,
            reveal_image,
            list_filters,
            list_folder_tree_cmd,
            hide_folder_cmd,
            unhide_folder_cmd,
            unhide_all_folders_cmd,
            save_filter_cmd,
            delete_filter_cmd,
            get_settings_cmd,
            save_settings_cmd,
        ])
        .run(tauri::generate_context!())
        .expect("error while running MeirAI Lens");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_legacy_app_data_once_and_never_overwrites_new_catalog() {
        let tmp = tempfile::tempdir().unwrap();
        let legacy = tmp.path().join(LEGACY_BUNDLE_IDENTIFIER);
        let new_dir = tmp.path().join("com.meirino.meirailens");
        std::fs::create_dir_all(legacy.join("cache").join("thumbs")).unwrap();
        std::fs::write(legacy.join("catalog.sqlite"), b"legacy-catalog").unwrap();
        std::fs::write(legacy.join("cache").join("thumbs").join("a.jpg"), b"thumb").unwrap();
        std::fs::create_dir_all(legacy.join("EBWebView")).unwrap();
        std::fs::write(legacy.join("EBWebView").join("state.bin"), b"webview").unwrap();

        // First run with the new bundle identifier copies catalog + cache.
        assert!(migrate_legacy_app_data(&new_dir, &legacy).unwrap());
        assert!(!new_dir.join("EBWebView").exists());
        assert_eq!(
            std::fs::read(new_dir.join("catalog.sqlite")).unwrap(),
            b"legacy-catalog"
        );
        assert_eq!(
            std::fs::read(new_dir.join("cache").join("thumbs").join("a.jpg")).unwrap(),
            b"thumb"
        );
        // Legacy copy is kept as a backup.
        assert!(legacy.join("catalog.sqlite").is_file());

        // A second run must not touch the already-migrated new catalog.
        std::fs::write(new_dir.join("catalog.sqlite"), b"new-catalog").unwrap();
        assert!(!migrate_legacy_app_data(&new_dir, &legacy).unwrap());
        assert_eq!(
            std::fs::read(new_dir.join("catalog.sqlite")).unwrap(),
            b"new-catalog"
        );
    }

    #[test]
    fn legacy_migration_is_a_no_op_without_a_legacy_catalog() {
        let tmp = tempfile::tempdir().unwrap();
        let legacy = tmp.path().join(LEGACY_BUNDLE_IDENTIFIER);
        let new_dir = tmp.path().join("com.meirino.meirailens");
        std::fs::create_dir_all(&legacy).unwrap();
        assert!(!migrate_legacy_app_data(&new_dir, &legacy).unwrap());
        assert!(!new_dir.join("catalog.sqlite").exists());
    }

    #[test]
    fn read_pool_lazily_opens_and_reuses_connections() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("catalog.sqlite");
        {
            let _conn = open_catalog(&db).unwrap();
        }
        let pool = ReadPool::new(db, 2);
        let total = pool
            .with_reader(|conn| total_images(conn).map_err(|e| e.to_string()))
            .unwrap();
        assert_eq!(total, 0);
        let total2 = pool
            .with_reader(|conn| total_images(conn).map_err(|e| e.to_string()))
            .unwrap();
        assert_eq!(total2, 0);
        assert_eq!(pool.opened(), 1, "second checkout should reuse connection");
        assert_eq!(pool.checkouts(), 2);
    }

    #[test]
    fn cache_maintenance_skips_until_due_and_marks_after_force() {
        let maint = CacheMaintenance::new(Duration::from_secs(300));
        let start = Instant::now();
        assert!(maint.due(start));
        maint.mark_pruned(start);
        assert!(!maint.due(start + Duration::from_secs(10)));
        assert!(!maint.due(start + Duration::from_secs(299)));
        assert!(maint.due(start + Duration::from_secs(300)));
    }

    #[test]
    fn watcher_wait_timeout_blocks_until_sync_or_debounce_deadline() {
        let start = Instant::now();
        assert_eq!(
            watcher_wait_timeout(start, None, None),
            Duration::from_millis(1)
        );
        let timeout = watcher_wait_timeout(start, Some(start), None);
        assert_eq!(timeout, WATCH_ROOT_SYNC_INTERVAL);
        // A near debounce deadline wins over the 2 s root-sync wait.
        let deadline = start + Duration::from_millis(250);
        let timeout = watcher_wait_timeout(start, Some(start), Some(deadline));
        assert_eq!(timeout, Duration::from_millis(250));
    }
}
