//! Thumbnail / preview cache and bounded worker pool.
//!
//! Jobs are addressed by a content fingerprint (image id + size + mtime) and a
//! spec name. Cache files are immutable once written, so old files are safe to
//! leave for the LRU pass or overwrite through an atomic rename. Visible-first
//! requests use a high-priority queue; the background scan fills the low queue.

use crate::model::{PREVIEW_SPEC, THUMB_SPEC};
use fast_image_resize::images::Image as FirImage;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ExtendedColorType, ImageReader, RgbImage};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

pub const THUMB_EDGE: u32 = 512;
pub const PREVIEW_EDGE: u32 = 1600;
pub const JPEG_QUALITY: u8 = 82;
const MAX_DECODE_BYTES: u64 = 1536 * 1024 * 1024;

/// Default thumbnail/preview cache budget: 2 GiB. Holds the full 22.5k-image
/// thumbnail cache (~1 GB) with headroom; configurable via env/API.
pub const DEFAULT_CACHE_BUDGET_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// When over budget, prune until usage is back to ~90% of the budget
/// (hysteresis avoids pruning on every tiny write).
pub const CACHE_PRUNE_TARGET_PERCENT: u64 = 90;

/// Result of one LRU/orphan cache prune pass.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CachePruneReport {
    pub scanned_files: usize,
    pub scanned_bytes: u64,
    pub orphan_files_removed: usize,
    pub orphan_bytes_removed: u64,
    pub lru_files_removed: usize,
    pub lru_bytes_removed: u64,
    pub protected_files: usize,
    pub remaining_files: usize,
    pub remaining_bytes: u64,
}

/// Retry backoff for transient thumbnail failures (locked file, temporary I/O
/// error, etc.). The delay doubles with each failed attempt, starting at
/// `base_delay` and capped at `max_delay`. `metadata_state='error'` rows are
/// not enqueued at all; a changed fingerprint gets a new cache key and is not
/// affected by the old failure; [`ThumbService::retry_thumbnail`] bypasses the
/// active backoff for an explicit manual retry.
#[derive(Clone, Copy, Debug)]
pub struct ThumbRetryPolicy {
    pub base_delay: Duration,
    pub max_delay: Duration,
}

impl Default for ThumbRetryPolicy {
    fn default() -> Self {
        ThumbRetryPolicy {
            base_delay: Duration::from_secs(10),
            max_delay: Duration::from_secs(300),
        }
    }
}

/// Outcome of a non-blocking background enqueue request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnqueueOutcome {
    Queued,
    AlreadyQueued,
    Cached,
    Backoff,
}

/// Deterministic cache name for an image fingerprint and size variant.
pub fn cache_rel_path(id: i64, size_bytes: i64, mtime_ns: i64, spec: &str) -> String {
    let edge = if spec == PREVIEW_SPEC {
        PREVIEW_EDGE
    } else {
        THUMB_EDGE
    };
    let dir = if spec == PREVIEW_SPEC {
        "previews"
    } else {
        "thumbs"
    };
    let shard = (id as u64) & 0xff;
    format!(
        "{dir}/{shard:02x}/{id:x}_{:x}_{:x}_{spec}_{edge}.jpg",
        size_bytes as u64, mtime_ns as u64
    )
}

pub fn cache_abs_path(
    cache_dir: &Path,
    id: i64,
    size_bytes: i64,
    mtime_ns: i64,
    spec: &str,
) -> PathBuf {
    cache_dir.join(cache_rel_path(id, size_bytes, mtime_ns, spec))
}

#[derive(Clone, Debug)]
pub struct RenderSpec {
    pub max_edge: u32,
    pub quality: u8,
}

impl RenderSpec {
    pub fn thumb() -> Self {
        RenderSpec {
            max_edge: THUMB_EDGE,
            quality: JPEG_QUALITY,
        }
    }
    pub fn preview() -> Self {
        RenderSpec {
            max_edge: PREVIEW_EDGE,
            quality: 86,
        }
    }
}

/// Decode an image, resize it with a SIMD-accelerated resizer, and encode a
/// JPEG. Returns (source_width, source_height, bytes_written).
pub fn render_jpeg(src: &Path, dst: &Path, spec: &RenderSpec) -> Result<(u32, u32, u64), String> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create cache dir: {e}"))?;
    }
    let decoded = decode_limited(src)?;
    let (sw, sh) = (decoded.width(), decoded.height());
    if sw == 0 || sh == 0 {
        return Err("image has zero dimensions".into());
    }
    let rgb = composite_to_rgb(decoded);
    let (dw, dh) = fit_within(sw, sh, spec.max_edge);
    let resized = if dw == sw && dh == sh {
        None
    } else {
        let mut fir_dst = FirImage::new(dw, dh, PixelType::U8x3);
        let mut resizer = Resizer::new();
        let options =
            ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom));
        resizer
            .resize(&rgb, &mut fir_dst, &options)
            .map_err(|e| format!("resize: {e}"))?;
        Some(fir_dst)
    };

    let tmp = tmp_path_for(dst);
    let file = fs::File::create(&tmp).map_err(|e| format!("create temp thumb: {e}"))?;
    let mut writer = std::io::BufWriter::new(file);
    {
        let mut encoder = JpegEncoder::new_with_quality(&mut writer, spec.quality);
        match &resized {
            Some(img) => encoder
                .encode(img.buffer(), dw, dh, ExtendedColorType::Rgb8)
                .map_err(|e| format!("encode: {e}"))?,
            None => encoder
                .encode(rgb.as_raw(), sw, sh, ExtendedColorType::Rgb8)
                .map_err(|e| format!("encode: {e}"))?,
        }
    }
    use std::io::Write;
    writer.flush().map_err(|e| format!("flush: {e}"))?;
    drop(writer);
    let bytes = fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
    // Windows rename fails if the destination exists. Cache writers are
    // deduplicated by key, so normally it does not; remove a stale destination
    // defensively for crash-recovered cache files.
    if dst.exists() {
        let _ = fs::remove_file(dst);
    }
    fs::rename(&tmp, dst).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename thumb: {e}")
    })?;
    Ok((sw, sh, bytes))
}

fn decode_limited(src: &Path) -> Result<DynamicImage, String> {
    let mut reader = ImageReader::open(src)
        .map_err(|e| format!("open image: {e}"))?
        .with_guessed_format()
        .map_err(|e| format!("sniff image: {e}"))?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    reader.decode().map_err(|e| format!("decode: {e}"))
}

fn composite_to_rgb(img: DynamicImage) -> RgbImage {
    if !img.color().has_alpha() {
        return img.to_rgb8();
    }
    // Composite transparent AI outputs over the gallery's raised surface so
    // thumbnails do not turn black in transparent areas.
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    let mut out = RgbImage::new(w, h);
    for (dst_px, src_px) in out.pixels_mut().zip(rgba.pixels()) {
        let a = src_px[3] as u32;
        let inv = 255 - a;
        let blend = |c: u8, bg: u8| -> u8 { ((c as u32 * a + bg as u32 * inv + 127) / 255) as u8 };
        *dst_px = image::Rgb([
            blend(src_px[0], 0x18),
            blend(src_px[1], 0x19),
            blend(src_px[2], 0x1b),
        ]);
    }
    out
}

pub fn fit_within(w: u32, h: u32, max_edge: u32) -> (u32, u32) {
    if w == 0 || h == 0 {
        return (1, 1);
    }
    let longest = w.max(h);
    if longest <= max_edge {
        return (w, h);
    }
    let scale = max_edge as f64 / longest as f64;
    let nw = ((w as f64 * scale).round() as u32).clamp(1, max_edge);
    let nh = ((h as f64 * scale).round() as u32).clamp(1, max_edge);
    (nw, nh)
}

fn tmp_path_for(dst: &Path) -> PathBuf {
    let pid = std::process::id();
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut name = dst
        .file_name()
        .map(|s| s.to_os_string())
        .unwrap_or_else(|| "thumb.jpg".into());
    name.push(format!(".{pid}.{nonce}.tmp"));
    dst.with_file_name(name)
}

// ---------------------------------------------------------------------------
// Worker service
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Job {
    cache_key: String,
    src: PathBuf,
    dst: PathBuf,
    spec: RenderSpec,
    id: i64,
    spec_name: &'static str,
}

#[derive(Clone, Debug)]
struct FailureState {
    id: i64,
    spec_name: &'static str,
    attempts: u32,
    next_retry_at: Instant,
    last_error: String,
}

struct JobEntry {
    job: Job,
    high: bool,
    in_flight: bool,
}

struct State {
    entries: HashMap<String, JobEntry>,
    high_q: VecDeque<String>,
    low_q: VecDeque<String>,
    waiters: HashMap<String, Vec<Sender<Result<PathBuf, String>>>>,
    failures: HashMap<String, FailureState>,
    /// Cache keys of in-flight jobs whose image was removed from the catalog.
    /// Workers discard any output they already wrote instead of leaving an
    /// orphan cache file behind.
    cancelled_keys: HashSet<String>,
    /// Image IDs currently in the UI viewport (protected from LRU pruning).
    visible_ids: HashSet<i64>,
    shutdown: bool,
}

struct Inner {
    cache_dir: PathBuf,
    retry_policy: ThumbRetryPolicy,
    cache_budget_bytes: AtomicU64,
    state: Mutex<State>,
    cv: Condvar,
    completed: AtomicU64,
    failed: AtomicU64,
    active: AtomicUsize,
}

/// A bounded, priority-aware thumbnail service. Worker threads decode and
/// write outside the state lock; the caller's thread waits on a channel.
pub struct ThumbService {
    inner: Arc<Inner>,
    worker_count: usize,
}

impl ThumbService {
    pub fn new(cache_dir: PathBuf, workers: usize) -> Self {
        Self::with_retry_policy(cache_dir, workers, ThumbRetryPolicy::default())
    }

    /// Same as [`ThumbService::new`] but with an explicit transient-failure
    /// backoff policy (useful for tests and tuning).
    pub fn with_retry_policy(
        cache_dir: PathBuf,
        workers: usize,
        retry_policy: ThumbRetryPolicy,
    ) -> Self {
        Self::build(cache_dir, workers, retry_policy, DEFAULT_CACHE_BUDGET_BYTES)
    }

    /// Create a service with an explicit cache budget (M1-13).
    pub fn with_cache_budget(cache_dir: PathBuf, workers: usize, budget_bytes: u64) -> Self {
        Self::build(
            cache_dir,
            workers,
            ThumbRetryPolicy::default(),
            budget_bytes,
        )
    }

    fn build(
        cache_dir: PathBuf,
        workers: usize,
        retry_policy: ThumbRetryPolicy,
        budget_bytes: u64,
    ) -> Self {
        let workers = workers.clamp(1, 32);
        let inner = Arc::new(Inner {
            cache_dir,
            retry_policy,
            cache_budget_bytes: AtomicU64::new(budget_bytes),
            state: Mutex::new(State {
                entries: HashMap::new(),
                high_q: VecDeque::new(),
                low_q: VecDeque::new(),
                waiters: HashMap::new(),
                failures: HashMap::new(),
                cancelled_keys: HashSet::new(),
                visible_ids: HashSet::new(),
                shutdown: false,
            }),
            cv: Condvar::new(),
            completed: AtomicU64::new(0),
            failed: AtomicU64::new(0),
            active: AtomicUsize::new(0),
        });
        for i in 0..workers {
            let inner = inner.clone();
            std::thread::Builder::new()
                .name(format!("afb-thumb-{i}"))
                .spawn(move || worker_loop(inner))
                .expect("spawn thumbnail worker");
        }
        ThumbService {
            inner,
            worker_count: workers,
        }
    }

    pub fn worker_count(&self) -> usize {
        self.worker_count
    }

    pub fn cache_dir(&self) -> &Path {
        &self.inner.cache_dir
    }

    pub fn stats(&self) -> (usize, u64, u64) {
        let pending = self
            .inner
            .state
            .lock()
            .map(|s| s.entries.len())
            .unwrap_or(0);
        (
            pending,
            self.inner.completed.load(Ordering::Relaxed),
            self.inner.failed.load(Ordering::Relaxed),
        )
    }

    fn make_job(&self, id: i64, src: &Path, size_bytes: i64, mtime_ns: i64, spec: &str) -> Job {
        let dst = cache_abs_path(&self.inner.cache_dir, id, size_bytes, mtime_ns, spec);
        let (render, spec_name) = if spec == PREVIEW_SPEC {
            (RenderSpec::preview(), PREVIEW_SPEC)
        } else {
            (RenderSpec::thumb(), THUMB_SPEC)
        };
        Job {
            cache_key: dst.to_string_lossy().to_string(),
            src: src.to_path_buf(),
            dst,
            spec: render,
            id,
            spec_name,
        }
    }

    /// Ensure a thumbnail exists. Returns immediately on a cache hit; otherwise
    /// enqueues at high priority (promoting a queued low-priority job) and
    /// blocks until a worker finishes. Active transient-failure backoff is
    /// respected so viewport re-renders do not hammer a failing file.
    pub fn ensure_thumbnail(
        &self,
        id: i64,
        src: &Path,
        size_bytes: i64,
        mtime_ns: i64,
    ) -> Result<PathBuf, String> {
        let job = self.make_job(id, src, size_bytes, mtime_ns, THUMB_SPEC);
        self.ensure_job(job, true, false)
    }

    pub fn ensure_preview(
        &self,
        id: i64,
        src: &Path,
        size_bytes: i64,
        mtime_ns: i64,
    ) -> Result<PathBuf, String> {
        let job = self.make_job(id, src, size_bytes, mtime_ns, PREVIEW_SPEC);
        self.ensure_job(job, true, false)
    }

    /// Explicit manual retry: clears any failure backoff for this fingerprint
    /// and runs the thumbnail at high priority.
    pub fn retry_thumbnail(
        &self,
        id: i64,
        src: &Path,
        size_bytes: i64,
        mtime_ns: i64,
    ) -> Result<PathBuf, String> {
        let job = self.make_job(id, src, size_bytes, mtime_ns, THUMB_SPEC);
        self.ensure_job(job, true, true)
    }

    /// Explicit manual retry for a preview (same backoff semantics as
    /// [`ThumbService::retry_thumbnail`]).
    pub fn retry_preview(
        &self,
        id: i64,
        src: &Path,
        size_bytes: i64,
        mtime_ns: i64,
    ) -> Result<PathBuf, String> {
        let job = self.make_job(id, src, size_bytes, mtime_ns, PREVIEW_SPEC);
        self.ensure_job(job, true, true)
    }

    /// Clear all transient-failure backoff records (used by the manual Rescan
    /// action so the next queue rebuild/visible request retries immediately).
    pub fn clear_retry_backoff(&self) {
        if let Ok(mut state) = self.inner.state.lock() {
            state.failures.clear();
        }
    }

    pub fn cache_budget_bytes(&self) -> u64 {
        self.inner.cache_budget_bytes.load(Ordering::Relaxed)
    }

    pub fn set_cache_budget_bytes(&self, bytes: u64) {
        self.inner
            .cache_budget_bytes
            .store(bytes, Ordering::Relaxed);
    }

    /// Replace the protected current-viewport image IDs. Pruning keeps every
    /// thumbnail/preview file belonging to these IDs (M1-13).
    pub fn set_visible_ids(&self, ids: impl IntoIterator<Item = i64>) {
        if let Ok(mut state) = self.inner.state.lock() {
            state.visible_ids.clear();
            state.visible_ids.extend(ids);
        }
    }

    /// Drop queued/backoff work for images that were removed from the catalog
    /// (for example when a folder root is removed). Queued entries wake their
    /// waiters with an error immediately; in-flight workers discard any cache
    /// file they produce for a removed image instead of leaving an orphan.
    pub fn drop_images(&self, ids: &HashSet<i64>) {
        if ids.is_empty() {
            return;
        }
        if let Ok(mut state) = self.inner.state.lock() {
            state.visible_ids.retain(|id| !ids.contains(id));
            state
                .failures
                .retain(|_, failure| !ids.contains(&failure.id));
            let keys: Vec<String> = state
                .entries
                .iter()
                .filter(|(_, entry)| ids.contains(&entry.job.id))
                .map(|(key, _)| key.clone())
                .collect();
            for key in keys {
                let in_flight = state
                    .entries
                    .get(&key)
                    .map(|entry| entry.in_flight)
                    .unwrap_or(false);
                if in_flight {
                    state.cancelled_keys.insert(key);
                } else if state.entries.remove(&key).is_some() {
                    if let Some(waiters) = state.waiters.remove(&key) {
                        for tx in waiters {
                            let _ = tx.send(Err("image was removed from the catalog".into()));
                        }
                    }
                }
            }
            self.inner.cv.notify_all();
        }
    }

    /// Wait until no queued/in-flight job belongs to any removed image ID.
    /// Used before an orphan cache prune so cancelled in-flight renders have
    /// already cleaned up their outputs. Returns false if the timeout expires.
    pub fn wait_images_done(&self, ids: &HashSet<i64>, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            {
                let Ok(state) = self.inner.state.lock() else {
                    return true;
                };
                if !state
                    .entries
                    .values()
                    .any(|entry| ids.contains(&entry.job.id))
                {
                    return true;
                }
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Prune orphan and least-recently-used cache files (M1-13).
    ///
    /// Usage is tracked by cache-file mtime: successful renders create a fresh
    /// file and visible cache hits touch mtime. When total valid cache bytes
    /// exceed the budget, oldest files are removed until usage drops to
    /// `CACHE_PRUNE_TARGET_PERCENT` (~90%) of the budget; under budget no LRU
    /// eviction happens. Files for queued/in-flight jobs and visible image IDs
    /// are never evicted. `valid_paths`, when supplied, marks all other `.jpg`
    /// files under `thumbs/`/`previews/` as orphans (stale fingerprints or
    /// deleted rows) and removes them too.
    pub fn prune_cache(
        &self,
        valid_paths: Option<&HashSet<PathBuf>>,
    ) -> Result<CachePruneReport, String> {
        let budget = self.cache_budget_bytes();
        let target = ((budget as u128 * CACHE_PRUNE_TARGET_PERCENT as u128) / 100) as u64;
        let (protected_paths, visible_ids) = {
            let state = self
                .inner
                .state
                .lock()
                .map_err(|_| "thumbnail queue poisoned")?;
            let paths: HashSet<PathBuf> = state
                .entries
                .values()
                .map(|entry| entry.job.dst.clone())
                .collect();
            (paths, state.visible_ids.clone())
        };

        let mut files: Vec<CacheFile> = Vec::new();
        collect_cache_files(&self.inner.cache_dir, &mut files);
        let mut report = CachePruneReport::default();
        let mut survivors: Vec<CacheFile> = Vec::new();

        for file in files {
            report.scanned_files += 1;
            report.scanned_bytes = report.scanned_bytes.saturating_add(file.bytes);
            let protected = protected_paths.contains(&file.path)
                || cache_file_image_id(&file.path)
                    .map(|id| visible_ids.contains(&id))
                    .unwrap_or(false);
            if protected {
                report.protected_files += 1;
            }
            let is_orphan = valid_paths
                .map(|valid| !valid.contains(&file.path))
                .unwrap_or(false);
            if is_orphan && !protected {
                match fs::remove_file(&file.path) {
                    Ok(()) => {
                        report.orphan_files_removed += 1;
                        report.orphan_bytes_removed =
                            report.orphan_bytes_removed.saturating_add(file.bytes);
                        continue;
                    }
                    Err(_) => {
                        survivors.push(file);
                        continue;
                    }
                }
            }
            survivors.push(file);
        }

        let mut total_bytes: u64 = survivors.iter().map(|f| f.bytes).sum();
        if total_bytes > budget {
            // LRU: oldest mtime first, deterministic path tie-breaker.
            survivors.sort_by(|a, b| {
                a.modified
                    .cmp(&b.modified)
                    .then_with(|| a.path.cmp(&b.path))
            });
            for file in &survivors {
                if total_bytes <= target {
                    break;
                }
                let protected = protected_paths.contains(&file.path)
                    || cache_file_image_id(&file.path)
                        .map(|id| visible_ids.contains(&id))
                        .unwrap_or(false);
                if protected {
                    continue;
                }
                if fs::remove_file(&file.path).is_ok() {
                    total_bytes = total_bytes.saturating_sub(file.bytes);
                    report.lru_files_removed += 1;
                    report.lru_bytes_removed = report.lru_bytes_removed.saturating_add(file.bytes);
                }
            }
        }

        let removed_files = report.orphan_files_removed + report.lru_files_removed;
        let removed_bytes = report.orphan_bytes_removed + report.lru_bytes_removed;
        report.remaining_files = report.scanned_files.saturating_sub(removed_files);
        report.remaining_bytes = report.scanned_bytes.saturating_sub(removed_bytes);
        Ok(report)
    }

    fn ensure_job(&self, job: Job, high: bool, bypass_backoff: bool) -> Result<PathBuf, String> {
        if job.dst.is_file() {
            touch_cache_file(&job.dst);
            return Ok(job.dst);
        }
        let (tx, rx) = mpsc::channel();
        {
            let mut state = self
                .inner
                .state
                .lock()
                .map_err(|_| "thumbnail queue poisoned")?;
            if state.shutdown {
                return Err("thumbnail service is shut down".into());
            }
            let key = job.cache_key.clone();
            if bypass_backoff {
                state.failures.remove(&key);
            } else if let Some(failure) = state.failures.get(&key) {
                if Instant::now() < failure.next_retry_at {
                    return Err(format!(
                        "thumbnail retry backoff active: {}",
                        failure.last_error
                    ));
                }
            }
            if let Some(entry) = state.entries.get_mut(&key) {
                if high && !entry.high && !entry.in_flight {
                    entry.high = true;
                    state.high_q.push_back(key.clone());
                }
                state.waiters.entry(key).or_default().push(tx);
            } else {
                state.entries.insert(
                    key.clone(),
                    JobEntry {
                        job,
                        high,
                        in_flight: false,
                    },
                );
                if high {
                    state.high_q.push_back(key.clone());
                } else {
                    state.low_q.push_back(key.clone());
                }
                state.waiters.insert(key, vec![tx]);
            }
            self.inner.cv.notify_all();
        }
        rx.recv()
            .map_err(|_| "thumbnail worker dropped the job".to_string())?
    }

    /// Queue background work without blocking. Existing queued high-priority
    /// jobs are never demoted, cache hits are skipped without locking, and
    /// duplicate/backoff requests are ignored.
    pub fn enqueue_background(
        &self,
        id: i64,
        src: &Path,
        size_bytes: i64,
        mtime_ns: i64,
    ) -> Result<EnqueueOutcome, String> {
        let job = self.make_job(id, src, size_bytes, mtime_ns, THUMB_SPEC);
        if job.dst.is_file() {
            return Ok(EnqueueOutcome::Cached);
        }
        let mut state = self
            .inner
            .state
            .lock()
            .map_err(|_| "thumbnail queue poisoned")?;
        if state.shutdown {
            return Err("thumbnail service is shut down".into());
        }
        let key = job.cache_key.clone();
        if state.entries.contains_key(&key) {
            return Ok(EnqueueOutcome::AlreadyQueued);
        }
        if let Some(failure) = state.failures.get(&key) {
            if Instant::now() < failure.next_retry_at {
                return Ok(EnqueueOutcome::Backoff);
            }
        }
        state.entries.insert(
            key.clone(),
            JobEntry {
                job,
                high: false,
                in_flight: false,
            },
        );
        state.low_q.push_back(key);
        self.inner.cv.notify_all();
        Ok(EnqueueOutcome::Queued)
    }

    /// Wait until queues are empty and no worker is active. Intended for tests,
    /// benchmarks and a clean shutdown; the UI should never block on this.
    pub fn wait_idle(&self, timeout: Duration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            let state = match self.inner.state.lock() {
                Ok(s) => s,
                Err(_) => return false,
            };
            if state.entries.is_empty() {
                return true;
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                return false;
            }
            let (guard, _) = match self
                .inner
                .cv
                .wait_timeout(state, deadline.saturating_duration_since(now))
            {
                Ok(v) => v,
                Err(_) => return false,
            };
            drop(guard);
        }
    }

    pub fn shutdown(&self) {
        if let Ok(mut state) = self.inner.state.lock() {
            state.shutdown = true;
            state.high_q.clear();
            state.low_q.clear();
            // Drop queued (not in-flight) entries so pending reflects only work
            // a worker is actively finishing; `wait_idle` can then observe it.
            state.entries.retain(|_, entry| entry.in_flight);
            // Wake waiters with an error rather than leaving them blocked.
            for (_, senders) in state.waiters.drain() {
                for tx in senders {
                    let _ = tx.send(Err("thumbnail service shut down".into()));
                }
            }
            self.inner.cv.notify_all();
        }
    }
}

impl Drop for ThumbService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct CacheFile {
    path: PathBuf,
    bytes: u64,
    modified: SystemTime,
}

/// Minimum age before a visible cache hit rewrites the file mtime. Recent hits
/// skip the write-open entirely; LRU recency only needs coarse granularity.
const TOUCH_MIN_INTERVAL: Duration = Duration::from_secs(60);

/// Track cache usage for LRU: update mtime on visible cache hits. Background
/// enqueues deliberately do not touch files, so only actual usage refreshes
/// recency. Recently touched files skip the write-open to avoid metadata writes
/// on every visible remount.
fn touch_cache_file(path: &Path) {
    let now = SystemTime::now();
    if let Ok(meta) = fs::metadata(path) {
        if let Ok(modified) = meta.modified() {
            if now
                .duration_since(modified)
                .map(|age| age < TOUCH_MIN_INTERVAL)
                .unwrap_or(false)
            {
                return;
            }
        }
    }
    if let Ok(file) = fs::OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(now);
    }
}

/// Cache filenames start with the image ID in lowercase hex:
/// `<id:x>_<size:x>_<mtime:x>_<spec>_<edge>.jpg`.
fn cache_file_image_id(path: &Path) -> Option<i64> {
    let name = path.file_name()?.to_str()?;
    let prefix = name.split('_').next()?;
    i64::from_str_radix(prefix, 16).ok()
}

fn collect_cache_files(dir: &Path, out: &mut Vec<CacheFile>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if file_type.is_dir() {
            collect_cache_files(&path, out);
            continue;
        }
        if !file_type.is_file() {
            continue;
        }
        let is_jpg = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("jpg"))
            .unwrap_or(false);
        if !is_jpg {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        out.push(CacheFile {
            path,
            bytes: meta.len(),
            modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        });
    }
}

fn pop_next(inner: &Inner) -> Option<Job> {
    let mut state = inner.state.lock().ok()?;
    loop {
        let mut found: Option<(String, Job)> = None;
        // High priority first; skip stale queue entries (promotion, cache hit).
        while let Some(key) = state.high_q.pop_front() {
            let take = state
                .entries
                .get(&key)
                .map(|e| !e.in_flight && e.high)
                .unwrap_or(false);
            if take {
                if let Some(e) = state.entries.get_mut(&key) {
                    e.in_flight = true;
                    found = Some((key, e.job.clone()));
                    break;
                }
            }
        }
        if found.is_none() {
            while let Some(key) = state.low_q.pop_front() {
                let take = state
                    .entries
                    .get(&key)
                    .map(|e| !e.in_flight && !e.high)
                    .unwrap_or(false);
                if take {
                    if let Some(e) = state.entries.get_mut(&key) {
                        e.in_flight = true;
                        found = Some((key, e.job.clone()));
                        break;
                    }
                }
            }
        }
        if let Some((_key, job)) = found {
            inner.active.fetch_add(1, Ordering::Relaxed);
            return Some(job);
        }
        if state.shutdown {
            return None;
        }
        state = inner.cv.wait(state).ok()?;
    }
}

fn worker_loop(inner: Arc<Inner>) {
    while let Some(job) = pop_next(&inner) {
        let mut result: Result<PathBuf, String> = (|| {
            if job.dst.is_file() {
                return Ok(job.dst.clone()); // another job produced it
            }
            render_jpeg(&job.src, &job.dst, &job.spec)?;
            Ok(job.dst.clone())
        })();
        inner.active.fetch_sub(1, Ordering::Relaxed);
        if let Ok(mut state) = inner.state.lock() {
            let cancelled = state.cancelled_keys.remove(&job.cache_key);
            if cancelled {
                if result.is_ok() {
                    let _ = fs::remove_file(&job.dst);
                }
                result = Err("image was removed from the catalog".into());
            }
            let ok = result.is_ok();
            if ok {
                inner.completed.fetch_add(1, Ordering::Relaxed);
                clear_failure(&mut state.failures, &job);
            } else {
                inner.failed.fetch_add(1, Ordering::Relaxed);
                if !cancelled {
                    if let Err(err) = &result {
                        record_failure(&mut state.failures, &job, err, &inner.retry_policy);
                    }
                }
            }
            state.entries.remove(&job.cache_key);
            if let Some(waiters) = state.waiters.remove(&job.cache_key) {
                for tx in waiters {
                    let _ = tx.send(result.clone());
                }
            }
            inner.cv.notify_all();
        } else if result.is_ok() {
            inner.completed.fetch_add(1, Ordering::Relaxed);
        } else {
            inner.failed.fetch_add(1, Ordering::Relaxed);
        }
    }
}

fn clear_failure(failures: &mut HashMap<String, FailureState>, job: &Job) {
    failures.remove(&job.cache_key);
    // A success on a new fingerprint also clears stale failures for older
    // fingerprints of the same image/spec.
    failures.retain(|key, state| {
        key == &job.cache_key || state.id != job.id || state.spec_name != job.spec_name
    });
}

fn record_failure(
    failures: &mut HashMap<String, FailureState>,
    job: &Job,
    error: &str,
    policy: &ThumbRetryPolicy,
) {
    let attempts = failures
        .get(&job.cache_key)
        .map(|state| state.attempts)
        .unwrap_or(0)
        .saturating_add(1);
    // Keep one failure record per image/spec: a changed file fingerprint
    // replaces the old failure instead of accumulating stale entries.
    failures.retain(|key, state| {
        key == &job.cache_key || state.id != job.id || state.spec_name != job.spec_name
    });
    failures.insert(
        job.cache_key.clone(),
        FailureState {
            id: job.id,
            spec_name: job.spec_name,
            attempts,
            next_retry_at: Instant::now() + retry_delay(policy, attempts),
            last_error: error.to_string(),
        },
    );
}

fn retry_delay(policy: &ThumbRetryPolicy, attempts: u32) -> Duration {
    let shift = attempts.saturating_sub(1).min(20);
    let multiplier = 1u32.checked_shl(shift).unwrap_or(u32::MAX);
    let delay = policy.base_delay.saturating_mul(multiplier);
    if delay > policy.max_delay {
        policy.max_delay
    } else {
        delay
    }
}

/// Tiny helper used by tests to prove that only valid cache paths can be read
/// through a cache-scoped URI handler.
pub fn is_inside_dir(canonical_dir: &Path, candidate: &Path) -> bool {
    candidate
        .canonicalize()
        .map(|p| p.starts_with(canonical_dir))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_png(path: &Path, w: u32, h: u32) {
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8])
        });
        img.save(path).unwrap();
    }

    #[test]
    fn fit_within_preserves_aspect_ratio() {
        assert_eq!(fit_within(1024, 2048, 512), (256, 512));
        assert_eq!(fit_within(4096, 1024, 512), (512, 128));
        assert_eq!(fit_within(300, 200, 512), (300, 200));
        assert_eq!(fit_within(0, 10, 512), (1, 1));
    }

    #[test]
    fn renders_jpeg_thumbnail_and_hits_cache() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("source image.png");
        make_png(&src, 800, 400);
        let dst = dir.path().join("cache").join("t.jpg");
        let (w, h, bytes) = render_jpeg(&src, &dst, &RenderSpec::thumb()).unwrap();
        assert_eq!((w, h), (800, 400));
        assert!(bytes > 100);
        let decoded = image::open(&dst).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (512, 256));
        // No temp files left behind.
        let leftovers: Vec<_> = fs::read_dir(dst.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn worker_service_deduplicates_and_promotes_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let srcs: Vec<PathBuf> = (0..12)
            .map(|i| {
                let p = dir.path().join(format!("img{i}.png"));
                make_png(&p, 640 + i * 10, 480);
                p
            })
            .collect();
        let svc = Arc::new(ThumbService::new(cache.clone(), 3));
        for (i, p) in srcs.iter().enumerate() {
            svc.enqueue_background(i as i64, p, 10, 100).unwrap();
        }
        // Concurrent visible-first requests for a low-priority queued job.
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let svc = svc.clone();
                let p = srcs[11].clone();
                std::thread::spawn(move || {
                    svc.ensure_thumbnail(i as i64 + 100, &p, 10, 100)
                        .map(|q| q.is_file())
                })
            })
            .collect();
        for h in handles {
            assert!(h.join().unwrap().unwrap());
        }
        assert!(svc.wait_idle(Duration::from_secs(20)));
        let (pending, completed, failed) = svc.stats();
        assert_eq!(pending, 0);
        assert_eq!(failed, 0);
        assert!(completed >= 12);
        let expected = cache_abs_path(&cache, 100, 10, 100, THUMB_SPEC);
        assert!(expected.is_file());
    }

    #[test]
    fn drop_images_clears_queue_visible_and_cancels_in_flight() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let svc = ThumbService::new(cache.clone(), 1);
        // Stop worker threads so the test controls the queue state exactly.
        svc.shutdown();
        // The service clamps shutdown state, so build queued/in-flight entries
        // directly through the shared state after shutdown.
        let make_job = |key: &str, in_flight_key: &str| Job {
            cache_key: in_flight_key.to_string(),
            src: dir.path().join("source.png"),
            dst: cache.join(key),
            spec: RenderSpec::thumb(),
            id: 7,
            spec_name: THUMB_SPEC,
        };
        let inflight_key = "inflight-key".to_string();
        let queued_key = "queued-key".to_string();
        let (tx, rx) = mpsc::channel();
        {
            let mut state = svc.inner.state.lock().unwrap();
            state.visible_ids.insert(7);
            state.failures.insert(
                inflight_key.clone(),
                FailureState {
                    id: 7,
                    spec_name: THUMB_SPEC,
                    attempts: 1,
                    next_retry_at: Instant::now(),
                    last_error: "transient".into(),
                },
            );
            state.entries.insert(
                inflight_key.clone(),
                JobEntry {
                    job: make_job("7_inflight.jpg", &inflight_key),
                    high: false,
                    in_flight: true,
                },
            );
            state.entries.insert(
                queued_key.clone(),
                JobEntry {
                    job: make_job("7_queued.jpg", &queued_key),
                    high: false,
                    in_flight: false,
                },
            );
            state.waiters.insert(queued_key.clone(), vec![tx]);
        }

        let ids: HashSet<i64> = [7].into_iter().collect();
        svc.drop_images(&ids);
        let state = svc.inner.state.lock().unwrap();
        assert!(!state.visible_ids.contains(&7));
        assert!(state.failures.is_empty());
        assert!(state.cancelled_keys.contains(&inflight_key));
        assert!(state.entries.contains_key(&inflight_key));
        assert!(!state.entries.contains_key(&queued_key));
        assert!(matches!(rx.try_recv(), Ok(Err(msg)) if msg.contains("removed from the catalog")));
    }

    #[test]
    fn prune_protects_in_flight_and_visible_cache_files() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let mut paths = Vec::new();
        let now = SystemTime::now();
        for id in 1..=4i64 {
            let path = cache_abs_path(&cache, id, 100, 100, THUMB_SPEC);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, vec![b'x'; 1000]).unwrap();
            let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
            file.set_modified(now - Duration::from_secs((5 - id as u64) * 60))
                .unwrap();
            paths.push(path);
        }
        // 4 x 1000 = 4000 bytes; budget 1500 -> target 1350.
        let svc = ThumbService::with_cache_budget(cache.clone(), 1, 1500);
        svc.set_visible_ids([1]);
        // Simulate an in-flight job whose destination cache file already exists
        // (for example a prune racing the final rename of a render).
        let job = Job {
            cache_key: paths[1].to_string_lossy().to_string(),
            src: dir.path().join("source.png"),
            dst: paths[1].clone(),
            spec: RenderSpec::thumb(),
            id: 2,
            spec_name: THUMB_SPEC,
        };
        svc.inner.state.lock().unwrap().entries.insert(
            job.cache_key.clone(),
            JobEntry {
                job,
                high: true,
                in_flight: true,
            },
        );
        let report = svc.prune_cache(None).unwrap();
        assert!(paths[0].is_file(), "visible id 1 must survive");
        assert!(paths[1].is_file(), "in-flight id 2 must survive");
        assert!(!paths[2].is_file(), "oldest unprotected id 3 removed");
        assert!(!paths[3].is_file(), "oldest unprotected id 4 removed");
        assert_eq!(report.lru_files_removed, 2, "report: {report:?}");
        assert_eq!(report.protected_files, 2);
        assert_eq!(report.remaining_files, 2);
        assert_eq!(report.remaining_bytes, 2000);
    }

    #[test]
    fn touch_cache_file_throttles_recent_hits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recent.jpg");
        fs::write(&path, b"cache").unwrap();
        let old = SystemTime::now() - Duration::from_secs(300);
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();

        touch_cache_file(&path);
        let touched = fs::metadata(&path).unwrap().modified().unwrap();
        assert!(
            touched.duration_since(old).unwrap() >= Duration::from_secs(200),
            "old cache file should be touched"
        );

        // A second hit inside the 60 s window must not rewrite mtime.
        touch_cache_file(&path);
        let again = fs::metadata(&path).unwrap().modified().unwrap();
        assert_eq!(again, touched, "recent touch should be throttled");
    }

    #[test]
    fn corrupt_source_reports_failure_without_leaving_tmp() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("bad.png");
        fs::write(&src, b"not an image").unwrap();
        let dst = dir.path().join("cache").join("bad.jpg");
        let err = render_jpeg(&src, &dst, &RenderSpec::thumb()).unwrap_err();
        assert!(!err.is_empty());
        assert!(!dst.exists());
    }
}
