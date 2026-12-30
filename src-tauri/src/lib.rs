//! Tauri shell for AI Folder Browser.
//!
//! This crate stays thin: it owns the app-data paths, background scan
//! lifecycle, cache-scoped URI protocols, and commands that forward to the
//! portable `afb-engine` crate.

use afb_engine::db::{
    self, add_root as db_add_root, favorite_count, list_roots, list_saved_filters, load_settings,
    open_catalog, open_reader, remove_root, save_filter, set_favorite, set_root_online,
    store_setting, total_images,
};
use afb_engine::index::{
    enqueue_background_thumbs, get_image_detail, image_source, read_raw_metadata, scan_root,
};
use afb_engine::model::{
    AppSettings, ImageDetail, LibraryStatus, RawMetadataResponse, RootInfo, SavedFilter,
    ScanStatus, SearchRequest, SearchResponse, SortKey,
};
use afb_engine::search::{search_images as engine_search_images, SearchError};
use afb_engine::thumbs::ThumbService;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{Manager, State};

struct ScanController {
    status: Mutex<ScanStatus>,
    running: AtomicBool,
    pending: AtomicBool,
}

struct AppState {
    db_path: PathBuf,
    cache_dir: PathBuf,
    thumbs: Arc<ThumbService>,
    scan: Arc<ScanController>,
}

fn data_dir_from_handle(app: &tauri::AppHandle) -> PathBuf {
    if let Ok(dir) = std::env::var("AFB_DATA_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    app.path()
        .app_local_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("ai-folder-browser"))
}

fn data_dir_from_app(app: &tauri::App) -> PathBuf {
    if let Ok(dir) = std::env::var("AFB_DATA_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    app.path()
        .app_local_data_dir()
        .unwrap_or_else(|_| std::env::temp_dir().join("ai-folder-browser"))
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
    std::env::var("AFB_THUMB_WORKERS")
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .filter(|n| (1..=16).contains(n))
        .unwrap_or(12)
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

    let mut tuples: Vec<(i64, String)> = Vec::new();
    let mut online: Vec<bool> = Vec::new();
    for root in &roots {
        let available = Path::new(&root.path).is_dir();
        let _ = set_root_online(&conn, root.id, available);
        online.push(available);
        tuples.push((root.id, root.path.clone()));
        if !available {
            update_status(scan, |s| {
                s.errors += 1;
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
        let outcome = scan_root(&mut conn, root.id, &root.path, |progress| {
            update_status(scan, |s| {
                s.files_seen = base_seen + progress.files_seen;
                s.indexed = base_indexed + progress.indexed;
                s.unchanged = base_unchanged + progress.unchanged;
                s.errors = base_errors + progress.errors;
            });
        });
        match outcome {
            Ok(out) => {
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

    // Background thumbnail fill at low priority. Visible-first requests from
    // the UI are promoted ahead of this queue by the thumbnail service.
    let queued = enqueue_background_thumbs(&conn, &tuples, thumbs.cache_dir(), &online, thumbs)
        .map_err(|e| e.message)? as u64;
    drop(conn);
    update_status(scan, |s| {
        s.phase = if queued > 0 {
            "thumbs".into()
        } else {
            "idle".into()
        };
        s.thumbs_total = queued;
        s.thumbs_done = 0;
        s.message = if queued > 0 {
            format!("Building thumbnails ({queued} queued)")
        } else {
            "Up to date".into()
        };
    });
    if queued > 0 {
        loop {
            let (pending, _, _) = thumbs.stats();
            let done = queued.saturating_sub(pending as u64);
            update_status(scan, |s| {
                s.thumbs_done = done;
                s.thumbs_total = queued;
            });
            if pending == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        update_status(scan, |s| {
            s.thumbs_done = queued;
            s.message = "Up to date".into();
        });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

#[tauri::command]
fn library_status(state: State<'_, AppState>) -> Result<LibraryStatus, String> {
    let conn = open_reader(&state.db_path).map_err(|e| e.to_string())?;
    let roots = list_roots(&conn).map_err(|e| e.to_string())?;
    let scan = state
        .scan
        .status
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();
    let total = total_images(&conn).map_err(|e| e.to_string())?;
    let favs = favorite_count(&conn).map_err(|e| e.to_string())?;
    Ok(LibraryStatus {
        roots,
        scan,
        total_images: total,
        favorite_count: favs,
        parser_version: afb_engine::metadata::PARSER_VERSION,
        db_path: state.db_path.to_string_lossy().to_string(),
        cache_dir: state.cache_dir.to_string_lossy().to_string(),
    })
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

    trigger_scan(
        state.db_path.clone(),
        state.thumbs.clone(),
        state.scan.clone(),
    );

    let conn = open_reader(&state.db_path).map_err(|e| e.to_string())?;
    let roots = list_roots(&conn).map_err(|e| e.to_string())?;
    roots
        .into_iter()
        .find(|r| r.id == root_id)
        .ok_or_else(|| "Folder was added but could not be read back".to_string())
}

#[tauri::command]
fn rescan(state: State<'_, AppState>) -> bool {
    trigger_scan(
        state.db_path.clone(),
        state.thumbs.clone(),
        state.scan.clone(),
    )
}

#[tauri::command]
async fn remove_root_cmd(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    let db_path = state.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let conn = open_catalog(&db_path).map_err(|e| e.to_string())?;
        remove_root(&conn, id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn search_images(
    state: State<'_, AppState>,
    request: SearchRequest,
) -> Result<SearchResponse, String> {
    let db_path = state.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<SearchResponse, String> {
        let conn = open_reader(&db_path).map_err(|e| e.to_string())?;
        engine_search_images(&conn, &request).map_err(|e: SearchError| e.message)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn get_image_detail_cmd(
    state: State<'_, AppState>,
    id: i64,
) -> Result<Option<ImageDetail>, String> {
    let db_path = state.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<Option<ImageDetail>, String> {
        let conn = open_reader(&db_path).map_err(|e| e.to_string())?;
        get_image_detail(&conn, id).map_err(|e| e.message)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn raw_metadata(state: State<'_, AppState>, id: i64) -> Result<RawMetadataResponse, String> {
    let db_path = state.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<RawMetadataResponse, String> {
        let conn = open_reader(&db_path).map_err(|e| e.to_string())?;
        read_raw_metadata(&conn, id).map_err(|e| e.message)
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
    tauri::async_runtime::spawn_blocking(move || -> Result<bool, String> {
        let conn = open_catalog(&db_path).map_err(|e| e.to_string())?;
        set_favorite(&conn, id, favorite).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn ensure_thumbnail(state: State<'_, AppState>, id: i64) -> Result<String, String> {
    let db_path = state.db_path.clone();
    let thumbs = state.thumbs.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<String, String> {
        let conn = open_reader(&db_path).map_err(|e| e.to_string())?;
        let (src, size, mtime) = image_source(&conn, id)
            .map_err(|e| e.message)?
            .ok_or_else(|| "Image not found".to_string())?;
        let path = thumbs.ensure_thumbnail(id, &src, size, mtime)?;
        Ok(path.to_string_lossy().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn ensure_preview(state: State<'_, AppState>, id: i64) -> Result<String, String> {
    let db_path = state.db_path.clone();
    let thumbs = state.thumbs.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<String, String> {
        let conn = open_reader(&db_path).map_err(|e| e.to_string())?;
        let (src, size, mtime) = image_source(&conn, id)
            .map_err(|e| e.message)?
            .ok_or_else(|| "Image not found".to_string())?;
        let path = thumbs.ensure_preview(id, &src, size, mtime)?;
        Ok(path.to_string_lossy().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn resolve_source(id: i64, db_path: &Path) -> Result<PathBuf, String> {
    let conn = open_reader(db_path).map_err(|e| e.to_string())?;
    let (src, _, _) = image_source(&conn, id)
        .map_err(|e| e.message)?
        .ok_or_else(|| "Image not found".to_string())?;
    if !src.is_file() {
        return Err("Original file is offline or missing".into());
    }
    Ok(src)
}

#[tauri::command]
async fn open_image(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    let db_path = state.db_path.clone();
    let path = tauri::async_runtime::spawn_blocking(move || resolve_source(id, &db_path))
        .await
        .map_err(|e| e.to_string())??;
    platform::open_path(&path)
}

#[tauri::command]
async fn reveal_image(state: State<'_, AppState>, id: i64) -> Result<(), String> {
    let db_path = state.db_path.clone();
    let path = tauri::async_runtime::spawn_blocking(move || resolve_source(id, &db_path))
        .await
        .map_err(|e| e.to_string())??;
    platform::reveal_path(&path)
}

#[tauri::command]
fn list_filters(state: State<'_, AppState>) -> Result<Vec<SavedFilter>, String> {
    let conn = open_reader(&state.db_path).map_err(|e| e.to_string())?;
    list_saved_filters(&conn).map_err(|e| e.to_string())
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
    let db_path = state.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<AppSettings, String> {
        let conn = open_reader(&db_path).map_err(|e| e.to_string())?;
        Ok(load_settings(&conn))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn save_setting_cmd(
    state: State<'_, AppState>,
    key: String,
    value: String,
) -> Result<(), String> {
    let db_path = state.db_path.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let conn = open_catalog(&db_path).map_err(|e| e.to_string())?;
        store_setting(&conn, &key, &value).map_err(|e| e.to_string())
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
            let db_path = data_dir.join("catalog.sqlite");
            let cache_dir = data_dir.join("cache");
            std::fs::create_dir_all(&cache_dir).map_err(|e| e.to_string())?;
            let conn = open_catalog(&db_path).map_err(|e| e.to_string())?;

            // Dev / test convenience: seed an initial root if the catalog is
            // empty. Normal use adds folders through the folder picker.
            let initial_root = std::env::var("AFB_INITIAL_ROOT").ok();
            if let Some(root) = initial_root.as_deref() {
                let root = normalize_root(root);
                if Path::new(&root).is_dir() {
                    let _ = db_add_root(&conn, &root);
                }
            }
            let roots = list_roots(&conn)?;
            drop(conn);

            let thumbs = Arc::new(ThumbService::new(cache_dir.clone(), thumb_workers()));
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
            });
            let state = AppState {
                db_path: db_path.clone(),
                cache_dir,
                thumbs: thumbs.clone(),
                scan: scan.clone(),
            };
            app.manage(state);

            let no_autoscan = std::env::var("AFB_NO_AUTOSCAN").ok().as_deref() == Some("1");
            if !roots.is_empty() && !no_autoscan {
                trigger_scan(db_path, thumbs, scan);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            library_status,
            add_root,
            rescan,
            remove_root_cmd,
            search_images,
            get_image_detail_cmd,
            raw_metadata,
            set_favorite_cmd,
            ensure_thumbnail,
            ensure_preview,
            open_image,
            reveal_image,
            list_filters,
            save_filter_cmd,
            delete_filter_cmd,
            get_settings_cmd,
            save_setting_cmd,
        ])
        .run(tauri::generate_context!())
        .expect("error while running AI Folder Browser");
}
