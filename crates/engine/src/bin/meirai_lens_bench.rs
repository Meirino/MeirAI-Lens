//! Phase 0 benchmark harness (real data only).
//!
//! Usage:
//!   meirai-lens-bench all --root <dir> --out <dir> [--label <name>]
//!       [--thumb-sample all|N] [--sweep-n 240|0] [--preview-n 48] [--workers N]
//!       [--scan-workers N] [--skip-thumbs]
//!   meirai-lens-bench seed-app --root <dir> --data-dir <dir> [--workers 12] [--no-thumbs]
//!       [--scan-workers N]
//!   meirai-lens-bench queue-build --db <catalog.sqlite> --cache <dir> [--workers 1]
//!   meirai-lens-bench prune-cache --db <catalog.sqlite> --cache <dir> [--budget-mb 2048]
//!   meirai-lens-bench search-bench --db <catalog.sqlite> [--label <name>]
//!   meirai-lens-bench remove-root --db <catalog.sqlite> [--root-id N]
//!   meirai-lens-bench migrate-catalog --db <catalog.sqlite>
//!   meirai-lens-bench hide-folder --db <catalog.sqlite> --folder <rel> [--root-id N] [--unhide]
//!   meirai-lens-bench folder-tree --db <catalog.sqlite>
//!   meirai-lens-bench probe-storage --path <dir>
//!
//! Benchmarks always run against real image folders opened read-only:
//!   Fast local library:  C:\Users\JJMei\ComfyUI\output   (~1.3k images, SSD)
//!   Cold HDD library:    J:\Imagenes\AI Slop             (~22k images, HDD)
//! Every artifact (catalog, caches, results JSON) is written beneath `--out`
//! or `--data-dir`. No synthetic catalogs or generated images are used.

use meirai_lens_engine::db::{
    add_root, hide_folder, image_ids_for_root, list_folder_tree, list_hidden_folders, list_roots,
    now_ms, open_catalog, open_reader, remove_root, unhide_folder, SCHEMA_VERSION,
};
use meirai_lens_engine::index::{
    enqueue_background_thumbs, scan_root_with_options, ScanOptions, DEFAULT_SCAN_IO_WORKERS,
};
use meirai_lens_engine::metadata::PARSER_VERSION;
use meirai_lens_engine::model::{SearchRequest, SortKey, PREVIEW_SPEC, THUMB_SPEC};
use meirai_lens_engine::search::{explain_search, search_images, sqlite_version};
use meirai_lens_engine::sys::process_memory_bytes;
use meirai_lens_engine::thumbs::{cache_abs_path, ThumbService, PREVIEW_EDGE, THUMB_EDGE};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone)]
struct ImageFile {
    path: PathBuf,
    size: i64,
    mtime_ns: i64,
}

fn walk_images(root: &Path, out: &mut Vec<ImageFile>) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                let name = entry.file_name().to_string_lossy().to_string();
                if !matches!(
                    name.as_str(),
                    "$RECYCLE.BIN" | "System Volume Information" | ".git" | "node_modules"
                ) {
                    stack.push(entry.path());
                }
            } else if ft.is_file() {
                let name = entry.file_name().to_string_lossy().to_string();
                let ext = Path::new(&name)
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_lowercase());
                if matches!(
                    ext.as_deref(),
                    Some("png") | Some("jpg") | Some("jpeg") | Some("webp")
                ) {
                    if let Ok(meta) = entry.metadata() {
                        let mtime_ns = meta
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                            .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
                            .unwrap_or(0);
                        out.push(ImageFile {
                            path: entry.path(),
                            size: meta.len() as i64,
                            mtime_ns,
                        });
                    }
                }
            }
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
}

fn mb(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn mem_json() -> Value {
    match process_memory_bytes() {
        Some((ws, peak)) => json!({
            "workingSetMb": round2(mb(ws)),
            "peakWorkingSetMb": round2(mb(peak)),
        }),
        None => Value::Null,
    }
}

fn dir_stats(dir: &Path) -> (u64, u64) {
    let mut files = 0u64;
    let mut bytes = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(e.path());
            } else if ft.is_file() {
                files += 1;
                bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    (files, bytes)
}

fn db_file_size(db: &Path) -> u64 {
    let mut total = 0u64;
    for suffix in ["", "-wal", "-shm"] {
        let mut p = db.as_os_str().to_os_string();
        p.push(suffix);
        total += fs::metadata(PathBuf::from(p)).map(|m| m.len()).unwrap_or(0);
    }
    total
}

fn remove_sqlite_files(db: &Path) {
    for suffix in ["", "-wal", "-shm"] {
        let mut p = db.as_os_str().to_os_string();
        p.push(suffix);
        let _ = fs::remove_file(PathBuf::from(p));
    }
}

#[derive(Clone)]
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 17
    }
    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() as usize) % n
        }
    }
}

/// Deterministic random sample of `k` indices, returned sorted so each run
/// visits files in a stable order.
fn sample_indices(n: usize, k: usize, seed: u64) -> Vec<usize> {
    let k = k.min(n);
    let mut idx: Vec<usize> = (0..n).collect();
    let mut rng = Lcg(seed);
    for i in 0..k {
        let j = i + rng.below(n - i);
        idx.swap(i, j);
    }
    let mut chosen = idx[..k].to_vec();
    chosen.sort_unstable();
    chosen
}

/// Pick `k` evenly spaced entries from an already-sorted sample.
fn evenly_spaced(indices: &[usize], k: usize) -> Vec<usize> {
    if indices.len() <= k {
        return indices.to_vec();
    }
    if k == 0 {
        return Vec::new();
    }
    let step = indices.len() as f64 / k as f64;
    (0..k)
        .map(|i| indices[(i as f64 * step) as usize])
        .collect()
}

// ---------------------------------------------------------------------------
// Thumbnail benchmarks
// ---------------------------------------------------------------------------

struct ThumbRun {
    workers: usize,
    images: usize,
    source_mb: f64,
    elapsed_s: f64,
    images_per_s: f64,
    source_mb_per_s: f64,
    completed: u64,
    failed: u64,
    cache_files: u64,
    cache_mb: f64,
    peak_ws_mb: f64,
}

fn run_thumbs(
    files: &[ImageFile],
    indices: &[usize],
    cache_dir: &Path,
    workers: usize,
    spec: &str,
    keep: bool,
) -> ThumbRun {
    let _ = fs::remove_dir_all(cache_dir);
    fs::create_dir_all(cache_dir).unwrap();
    let svc = Arc::new(ThumbService::new(cache_dir.to_path_buf(), workers));
    let start = Instant::now();
    if spec == PREVIEW_SPEC {
        // Previews are requested on demand from the UI; exercise the public
        // ensure_preview path from caller threads (each worker count is
        // bounded by the number of supplied threads).
        let files = Arc::new(files.to_vec());
        let idx = Arc::new(indices.to_vec());
        let threads = workers.min(idx.len().max(1));
        let failures = Arc::new(std::sync::atomic::AtomicU64::new(0));
        std::thread::scope(|scope| {
            for t in 0..threads {
                let svc = svc.clone();
                let files = files.clone();
                let idx = idx.clone();
                let failures = failures.clone();
                scope.spawn(move || {
                    for pos in (t..idx.len()).step_by(threads) {
                        let f = &files[idx[pos]];
                        let id = (pos + 1) as i64;
                        if svc.ensure_preview(id, &f.path, f.size, f.mtime_ns).is_err() {
                            failures.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                });
            }
        });
        let elapsed = start.elapsed().as_secs_f64();
        let (cache_files, cache_bytes) = dir_stats(cache_dir);
        let peak = process_memory_bytes().map(|(_, p)| mb(p)).unwrap_or(0.0);
        let source_bytes: u64 = indices.iter().map(|&i| files[i].size as u64).sum();
        if !keep {
            let _ = fs::remove_dir_all(cache_dir);
        }
        return ThumbRun {
            workers,
            images: indices.len(),
            source_mb: mb(source_bytes),
            elapsed_s: elapsed,
            images_per_s: indices.len() as f64 / elapsed.max(0.001),
            source_mb_per_s: mb(source_bytes) / elapsed.max(0.001),
            completed: cache_files,
            failed: failures.load(std::sync::atomic::Ordering::Relaxed),
            cache_files,
            cache_mb: mb(cache_bytes),
            peak_ws_mb: peak,
        };
    }
    for (pos, &i) in indices.iter().enumerate() {
        let f = &files[i];
        let id = (pos + 1) as i64;
        svc.enqueue_background(id, &f.path, f.size, f.mtime_ns)
            .unwrap();
    }
    let idle = svc.wait_idle(Duration::from_secs(24 * 3600));
    let elapsed = start.elapsed().as_secs_f64();
    let (pending, completed, failed) = svc.stats();
    if !idle || pending != 0 {
        eprintln!("warning: thumbnail queue did not drain (pending={pending})");
    }
    let (cache_files, cache_bytes) = dir_stats(cache_dir);
    let source_bytes: u64 = indices.iter().map(|&i| files[i].size as u64).sum();
    let peak = process_memory_bytes().map(|(_, p)| mb(p)).unwrap_or(0.0);
    if !keep {
        let _ = fs::remove_dir_all(cache_dir);
    }
    ThumbRun {
        workers,
        images: indices.len(),
        source_mb: mb(source_bytes),
        elapsed_s: elapsed,
        images_per_s: indices.len() as f64 / elapsed.max(0.001),
        source_mb_per_s: mb(source_bytes) / elapsed.max(0.001),
        completed,
        failed,
        cache_files,
        cache_mb: mb(cache_bytes),
        peak_ws_mb: peak,
    }
}

impl ThumbRun {
    fn to_json(&self) -> Value {
        json!({
            "workers": self.workers,
            "images": self.images,
            "sourceMb": round1(self.source_mb),
            "elapsedSeconds": round2(self.elapsed_s),
            "imagesPerSecond": round1(self.images_per_s),
            "sourceMbPerSecond": round1(self.source_mb_per_s),
            "completed": self.completed,
            "failed": self.failed,
            "cacheFiles": self.cache_files,
            "cacheMb": round1(self.cache_mb),
            "peakWorkingSetMb": round1(self.peak_ws_mb),
        })
    }
}

// ---------------------------------------------------------------------------
// Metadata coverage
// ---------------------------------------------------------------------------

fn q_i64(conn: &Connection, sql: &str) -> i64 {
    conn.query_row(sql, [], |r| r.get(0)).unwrap_or(0)
}

fn grouped_counts(conn: &Connection, sql: &str, key: &str, count_key: &str) -> Vec<Value> {
    let mut out = Vec::new();
    if let Ok(mut stmt) = conn.prepare(sql) {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?))
        }) {
            for (name, count) in rows.flatten() {
                let mut obj = serde_json::Map::new();
                obj.insert(
                    key.to_string(),
                    json!(name.unwrap_or_else(|| "(none)".into())),
                );
                obj.insert(count_key.to_string(), json!(count));
                out.push(Value::Object(obj));
            }
        }
    }
    out
}

fn metadata_coverage(conn: &Connection) -> Value {
    let by_source = grouped_counts(
        conn,
        "SELECT source, COUNT(*) FROM images GROUP BY 1 ORDER BY 2 DESC",
        "source",
        "count",
    );
    let by_state = grouped_counts(
        conn,
        "SELECT metadata_state, COUNT(*) FROM images GROUP BY 1 ORDER BY 2 DESC",
        "state",
        "count",
    );
    let by_format = grouped_counts(
        conn,
        "SELECT format, COUNT(*) FROM images GROUP BY 1 ORDER BY 2 DESC",
        "format",
        "count",
    );
    json!({
        "bySource": by_source,
        "byState": by_state,
        "byFormat": by_format,
        "withPrompt": q_i64(conn, "SELECT COUNT(*) FROM images WHERE prompt IS NOT NULL AND prompt <> ''"),
        "withNegativePrompt": q_i64(conn, "SELECT COUNT(*) FROM images WHERE negative IS NOT NULL AND negative <> ''"),
        "withModel": q_i64(conn, "SELECT COUNT(*) FROM images WHERE model IS NOT NULL AND model <> ''"),
        "withSampler": q_i64(conn, "SELECT COUNT(*) FROM images WHERE sampler IS NOT NULL AND sampler <> ''"),
        "withSteps": q_i64(conn, "SELECT COUNT(*) FROM images WHERE steps IS NOT NULL"),
        "withCfg": q_i64(conn, "SELECT COUNT(*) FROM images WHERE cfg_scale IS NOT NULL"),
        "withSeed": q_i64(conn, "SELECT COUNT(*) FROM images WHERE seed_text IS NOT NULL"),
        "withDimensions": q_i64(conn, "SELECT COUNT(*) FROM images WHERE width IS NOT NULL AND height IS NOT NULL"),
        "favorites": q_i64(conn, "SELECT COUNT(*) FROM favorites"),
    })
}

// ---------------------------------------------------------------------------
// Search benchmark
// ---------------------------------------------------------------------------

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).ceil() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn bench_search_case(
    conn: &Connection,
    name: &str,
    query: &str,
    sort: SortKey,
    limit: u32,
    cursor: Option<String>,
    warmups: usize,
    iters: usize,
) -> Value {
    let req = SearchRequest {
        query: query.to_string(),
        sort,
        cursor,
        limit: Some(limit),
    };
    let mut total = 0u64;
    let mut total_capped = false;
    let mut first_count = 0usize;
    let mut next_cursor = None;
    for _ in 0..warmups {
        let _ = search_images(conn, &req);
    }
    let mut times = Vec::with_capacity(iters);
    let mut last_err: Option<String> = None;
    for i in 0..iters {
        let start = Instant::now();
        match search_images(conn, &req) {
            Ok(resp) => {
                times.push(start.elapsed().as_secs_f64() * 1000.0);
                total = resp.total;
                total_capped = resp.total_capped;
                if i == 0 {
                    first_count = resp.items.len();
                    next_cursor = resp.next_cursor.clone();
                }
            }
            Err(e) => {
                last_err = Some(e.message);
                break;
            }
        }
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    json!({
        "name": name,
        "query": query,
        "sort": format!("{sort:?}").to_lowercase(),
        "limit": limit,
        "total": total,
        "totalCapped": total_capped,
        "returned": first_count,
        "p50Ms": round2(percentile(&times, 0.50)),
        "p95Ms": round2(percentile(&times, 0.95)),
        "maxMs": round2(times.last().copied().unwrap_or(0.0)),
        "iterations": times.len(),
        "hasMore": next_cursor.is_some(),
        "error": last_err,
    })
}

fn explain_json(conn: &Connection, req: &SearchRequest) -> Value {
    match explain_search(conn, req) {
        Ok(plan) => json!(plan),
        Err(e) => json!([format!("error: {}", e.message)]),
    }
}

fn top_value(conn: &Connection, column: &str, desc: bool) -> Option<String> {
    let dir = if desc { "DESC" } else { "ASC" };
    conn.query_row(
        &format!(
            "SELECT {column} FROM images WHERE {column} IS NOT NULL AND {column} <> ''
             GROUP BY {column} ORDER BY COUNT(*) {dir} LIMIT 1"
        ),
        [],
        |r| r.get(0),
    )
    .ok()
}

/// Benchmark search on the real catalog just built. Queries are derived from
/// the catalog's actual dominant metadata values, plus general prompt terms.
fn run_real_search_bench(conn: &Connection, db_bytes: u64, total_rows: i64) -> Value {
    let top_model = top_value(conn, "model", true);
    let rare_model = top_value(conn, "model", false);
    let top_sampler = top_value(conn, "sampler", true);
    eprintln!(
        "search queries derived from catalog: model={top_model:?} rare={rare_model:?} sampler={top_sampler:?}"
    );

    let mut cases: Vec<Value> = Vec::new();
    let mut best = |name: &str, query: &str, sort: SortKey, limit: u32, cursor: Option<String>| {
        cases.push(bench_search_case(
            conn, name, query, sort, limit, cursor, 2, 12,
        ));
    };
    best("browse_newest", "", SortKey::Newest, 120, None);
    best("browse_oldest", "", SortKey::Oldest, 120, None);
    let first = search_images(
        conn,
        &SearchRequest {
            query: String::new(),
            sort: SortKey::Newest,
            cursor: None,
            limit: Some(120),
        },
    )
    .ok();
    if let Some(first) = first {
        best(
            "browse_newest_page2",
            "",
            SortKey::Newest,
            120,
            first.next_cursor,
        );
    }
    best(
        "text_broad_masterpiece",
        "masterpiece",
        SortKey::Newest,
        120,
        None,
    );
    best(
        "text_broad_two_terms",
        "masterpiece 1girl",
        SortKey::Newest,
        120,
        None,
    );
    best("prefix_typing", "masterp", SortKey::Newest, 120, None);
    best(
        "phrase_best_quality",
        "\"best quality\"",
        SortKey::Newest,
        120,
        None,
    );
    best(
        "broad_with_exclusion",
        "masterpiece -negative:blurry",
        SortKey::Newest,
        120,
        None,
    );
    best(
        "field_combo",
        "prompt:\"best quality\" steps:>=30 -negative:blurry",
        SortKey::Newest,
        120,
        None,
    );
    if let Some(model) = &top_model {
        let q = format!("model:\"{}\"", model.replace('"', "\\\""));
        best("common_model", &q, SortKey::Newest, 120, None);
        let q_sampler = top_sampler
            .as_ref()
            .map(|s| format!("{q} sampler:\"{}\"", s.replace('"', "\\\"")))
            .unwrap_or_else(|| q.clone());
        best(
            "common_model_and_sampler",
            &q_sampler,
            SortKey::Newest,
            120,
            None,
        );
    }
    if let Some(model) = &rare_model {
        let q = format!("model:\"{}\"", model.replace('"', "\\\""));
        best("rare_model", &q, SortKey::Newest, 120, None);
    }
    if let Some(sampler) = &top_sampler {
        let q = format!("sampler:\"{}\"", sampler.replace('"', "\\\""));
        best("common_sampler", &q, SortKey::Newest, 120, None);
    }
    best("numeric_steps", "steps:>=30", SortKey::Newest, 120, None);
    best(
        "numeric_range",
        "steps:20..40 cfg:>6.5",
        SortKey::Newest,
        120,
        None,
    );
    best(
        "dimensions",
        "width:>=1024 height:>=1024",
        SortKey::Newest,
        120,
        None,
    );
    best(
        "filter_favorites_empty",
        "is:favorite",
        SortKey::Newest,
        120,
        None,
    );

    let plans = json!({
        "browse_newest": explain_json(conn, &SearchRequest { sort: SortKey::Newest, limit: Some(120), ..Default::default() }),
        "text_broad": explain_json(conn, &SearchRequest { query: "masterpiece".into(), limit: Some(120), ..Default::default() }),
        "prefix_typing": explain_json(conn, &SearchRequest { query: "masterp".into(), limit: Some(120), ..Default::default() }),
        "dimensions": explain_json(conn, &SearchRequest { query: "width:>=1024 height:>=1024".into(), limit: Some(120), ..Default::default() }),
        "field_combo": explain_json(conn, &SearchRequest { query: "prompt:\"best quality\" steps:>=30 -negative:blurry".into(), limit: Some(120), ..Default::default() }),
        "filter_only": explain_json(conn, &SearchRequest { query: "is:favorite".into(), limit: Some(120), ..Default::default() }),
    });

    // Case folding check on real metadata: the dominant model queried in
    // lowercase and uppercase must return the same capped count.
    let fold = match &top_model {
        Some(model) => {
            let count = |q: &str| -> u64 {
                search_images(
                    conn,
                    &SearchRequest {
                        query: q.into(),
                        limit: Some(1),
                        ..Default::default()
                    },
                )
                .map(|r| r.total)
                .unwrap_or(0)
            };
            let safe = model.replace('"', "\\\"");
            let lower = count(&format!("model:\"{}\"", safe.to_lowercase()));
            let upper = count(&format!("model:\"{}\"", safe.to_uppercase()));
            json!({ "model": model, "lowerCount": lower, "upperCount": upper, "equal": lower == upper })
        }
        None => Value::Null,
    };

    json!({
        "rows": total_rows,
        "dbBytes": db_bytes,
        "dbMb": round1(mb(db_bytes)),
        "resultCountCap": meirai_lens_engine::search::RESULT_COUNT_CAP,
        "cases": cases,
        "explain": plans,
        "caseFolding": fold,
    })
}

// ---------------------------------------------------------------------------
// seed-app command
// ---------------------------------------------------------------------------

fn seed_app(
    root: &str,
    data_dir: &Path,
    workers: usize,
    scan_workers: usize,
    with_thumbs: bool,
) -> Result<(), String> {
    fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let db_path = data_dir.join("catalog.sqlite");
    let cache_dir = data_dir.join("cache");
    let mut conn = open_catalog(&db_path).map_err(|e| e.to_string())?;
    let root_id = add_root(&conn, root).map_err(|e| e.to_string())?;
    let started = Instant::now();
    let outcome = scan_root_with_options(
        &mut conn,
        root_id,
        root,
        ScanOptions::with_workers(scan_workers),
        |st| {
            if st.files_seen % 2000 == 0 && st.files_seen > 0 && st.phase == "scanning" {
                eprintln!("  scanned {} files, indexed {}", st.files_seen, st.indexed);
            }
        },
    )
    .map_err(|e| e.to_string())?;
    eprintln!(
        "metadata scan: {} files, {} indexed, {} unchanged, {} errors, {} missing, {:.0} ms (scan_io_workers={})",
        outcome.files_seen,
        outcome.indexed,
        outcome.unchanged,
        outcome.errors,
        outcome.missing_marked,
        outcome.duration_ms,
        scan_workers
    );
    if with_thumbs {
        let thumbs = ThumbService::new(cache_dir, workers);
        let roots = list_roots(&conn).map_err(|e| e.to_string())?;
        let tuples: Vec<(i64, String)> = roots.iter().map(|r| (r.id, r.path.clone())).collect();
        let online: Vec<bool> = roots.iter().map(|r| r.online).collect();
        let queued =
            enqueue_background_thumbs(&conn, &tuples, thumbs.cache_dir(), &online, &thumbs)
                .map_err(|e| e.to_string())?;
        eprintln!(
            "thumbnail background queue: {} jobs ({} workers)",
            queued, workers
        );
        if !thumbs.wait_idle(Duration::from_secs(24 * 3600)) {
            eprintln!("warning: background thumbnail queue did not finish");
        }
        let (pending, completed, failed) = thumbs.stats();
        eprintln!("thumbnails: pending={pending} completed={completed} failed={failed}");
    }
    let total = meirai_lens_engine::db::total_images(&conn).map_err(|e| e.to_string())?;
    eprintln!(
        "app data seeded at {}: {} images in {:.1}s",
        data_dir.display(),
        total,
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

/// Measure how long the startup thumbnail queue rebuild takes for an existing
/// catalog. `--cache` is the cache directory to check: point at a fresh
/// directory to queue every online image, or at an existing cache to measure
/// the all-cached skip path. Run with `--workers 1` for a low-noise baseline.
fn queue_build(db: &str, cache_dir: &Path, workers: usize) -> Result<(), String> {
    let conn = open_reader(Path::new(db)).map_err(|e| e.to_string())?;
    let roots = list_roots(&conn).map_err(|e| e.to_string())?;
    let tuples: Vec<(i64, String)> = roots.iter().map(|r| (r.id, r.path.clone())).collect();
    let online: Vec<bool> = roots.iter().map(|r| r.online).collect();
    let total = meirai_lens_engine::db::total_images(&conn).map_err(|e| e.to_string())?;
    let thumbs = ThumbService::new(cache_dir.to_path_buf(), workers);
    let started = Instant::now();
    let queued = enqueue_background_thumbs(&conn, &tuples, thumbs.cache_dir(), &online, &thumbs)
        .map_err(|e| e.message)?;
    let elapsed = started.elapsed().as_secs_f64() * 1000.0;
    println!(
        "queue-build: db={db} rows={total} queued={queued} skipped_cached={} elapsed_ms={:.2} workers={workers}",
        total.saturating_sub(queued as i64),
        elapsed
    );
    drop(thumbs);
    Ok(())
}

/// Time one cache prune pass against a real catalog (M1-14 prune timing).
fn prune_cache(db: &str, cache_dir: &Path, budget_mb: u64) -> Result<(), String> {
    let conn = open_reader(Path::new(db)).map_err(|e| e.to_string())?;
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
                valid.insert(cache_abs_path(cache_dir, id, size, mtime, spec));
            }
        }
    }
    let budget = budget_mb.saturating_mul(1024 * 1024);
    let svc = ThumbService::with_cache_budget(cache_dir.to_path_buf(), 1, budget);
    let started = Instant::now();
    let report = svc.prune_cache(Some(&valid))?;
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    println!(
        "prune-cache: db={db} cache={} budget_mb={budget_mb} scanned_files={} scanned_bytes={} orphan_files_removed={} orphan_bytes_removed={} lru_files_removed={} lru_bytes_removed={} protected_files={} remaining_files={} remaining_bytes={} elapsed_ms={:.2}",
        cache_dir.display(),
        report.scanned_files,
        report.scanned_bytes,
        report.orphan_files_removed,
        report.orphan_bytes_removed,
        report.lru_files_removed,
        report.lru_bytes_removed,
        report.protected_files,
        report.remaining_files,
        report.remaining_bytes,
        elapsed_ms
    );
    Ok(())
}

fn generator_coverage(conn: &Connection) -> Value {
    let mut rows_out = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT generator, generator_confidence, COUNT(*) FROM images
         WHERE missing=0 GROUP BY 1,2 ORDER BY 3 DESC, 1 ASC",
    ) {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        }) {
            for (generator, confidence, count) in rows.flatten() {
                rows_out.push(json!({
                    "generator": generator,
                    "confidence": confidence,
                    "count": count,
                }));
            }
        }
    }
    Value::Array(rows_out)
}

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

fn parse_args() -> (String, Vec<(String, String)>) {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!(
            "usage: meirai-lens-bench <all|seed-app> --root <dir> [--out <dir>] [--data-dir <dir>] [options]\n       meirai-lens-bench queue-build --db <catalog.sqlite> --cache <dir> [--workers 1]"
        );
        std::process::exit(2);
    }
    let mut positional = Vec::new();
    let mut opts = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if let Some(rest) = a.strip_prefix("--") {
            if let Some((k, v)) = rest.split_once('=') {
                opts.push((k.to_string(), v.to_string()));
            } else if i + 1 < args.len() && !args[i + 1].starts_with("--") {
                opts.push((rest.to_string(), args[i + 1].clone()));
                i += 1;
            } else {
                opts.push((rest.to_string(), "true".to_string()));
            }
        } else {
            positional.push(a.clone());
        }
        i += 1;
    }
    (positional.first().cloned().unwrap_or_default(), opts)
}

fn opt(opts: &[(String, String)], key: &str) -> Option<String> {
    opts.iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
}

fn main() {
    let (cmd, opts) = parse_args();
    if cmd == "queue-build" {
        let db = opt(&opts, "db").expect("--db is required for queue-build");
        let cache =
            PathBuf::from(opt(&opts, "cache").expect("--cache is required for queue-build"));
        let workers: usize = opt(&opts, "workers")
            .and_then(|s| s.parse().ok())
            .unwrap_or(1);
        if let Err(e) = queue_build(&db, &cache, workers) {
            eprintln!("queue-build failed: {e}");
            std::process::exit(1);
        }
        return;
    }
    if cmd == "search-bench" {
        let db = opt(&opts, "db").expect("--db is required for search-bench");
        let conn = open_reader(Path::new(&db)).expect("open reader");
        let db_bytes = fs::metadata(&db).map(|m| m.len()).unwrap_or(0);
        let total_rows: i64 = meirai_lens_engine::db::total_images(&conn).unwrap_or(0);
        let report = run_real_search_bench(&conn, db_bytes, total_rows);
        if let Some(cases) = report.get("cases").and_then(|v| v.as_array()) {
            for c in cases {
                println!(
                    "search {:30} total={:>6} p50={:>7.2}ms p95={:>7.2}ms",
                    c["name"].as_str().unwrap_or(""),
                    c["total"].as_u64().unwrap_or(0),
                    c["p50Ms"].as_f64().unwrap_or(0.0),
                    c["p95Ms"].as_f64().unwrap_or(0.0)
                );
            }
        }
        if let Some(label) = opt(&opts, "label") {
            println!("label: {label}");
        }
        if opt(&opts, "plans").is_some() {
            if let Some(plans) = report.get("explain").and_then(|v| v.as_object()) {
                for key in ["browse_newest", "text_broad", "filter_only"] {
                    if let Some(nodes) = plans.get(key).and_then(|v| v.as_array()) {
                        let joined = nodes
                            .iter()
                            .filter_map(|v| v.as_str())
                            .collect::<Vec<_>>()
                            .join(" | ");
                        println!("plan {key}: {joined}");
                    }
                }
            }
        }
        return;
    }
    if cmd == "migrate-catalog" {
        let db = opt(&opts, "db").expect("--db is required for migrate-catalog");
        let bytes_before = db_file_size(Path::new(&db));
        let started = Instant::now();
        let conn = open_catalog(Path::new(&db)).expect("open/migrate catalog");
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .expect("user_version");
        let images: i64 = conn
            .query_row("SELECT COUNT(*) FROM images", [], |r| r.get(0))
            .unwrap_or(0);
        let hidden_rules: i64 = conn
            .query_row("SELECT COUNT(*) FROM hidden_folders", [], |r| r.get(0))
            .unwrap_or(0);
        let flags: (i64, i64) = conn
            .query_row(
                "SELECT COALESCE(SUM(hidden),0), COALESCE(SUM(spoiled),0) FROM images",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));
        println!(
            "migrate-catalog: db={db} schema={} target_schema={} images={} hidden_rules={} hidden_images={} spoiled_images={} catalog_mb_before={:.1} catalog_mb_after={:.1} elapsed_ms={:.2}",
            version,
            SCHEMA_VERSION,
            images,
            hidden_rules,
            flags.0,
            flags.1,
            bytes_before as f64 / (1024.0 * 1024.0),
            db_file_size(Path::new(&db)) as f64 / (1024.0 * 1024.0),
            elapsed_ms
        );
        return;
    }
    if cmd == "probe-storage" {
        let path = opt(&opts, "path").expect("--path is required for probe-storage");
        let probe = meirai_lens_engine::sys::path_incurs_seek_penalty(Path::new(&path));
        let workers_auto = meirai_lens_engine::sys::resolve_scan_io_workers("auto", probe, None);
        let workers_hdd = meirai_lens_engine::sys::resolve_scan_io_workers("hdd", probe, None);
        let workers_ssd = meirai_lens_engine::sys::resolve_scan_io_workers("ssd", probe, None);
        let kind = match probe {
            Some(true) => "hdd",
            Some(false) => "ssd",
            None => "unknown",
        };
        println!(
            "probe-storage: path={path} seek_penalty={probe:?} kind={kind} auto_workers={workers_auto} hdd_workers={workers_hdd} ssd_workers={workers_ssd}"
        );
        return;
    }
    if cmd == "folder-tree" {
        let db = opt(&opts, "db").expect("--db is required for folder-tree");
        let conn = open_reader(Path::new(&db)).expect("open reader");
        let started = Instant::now();
        let tree = list_folder_tree(&conn).expect("list folder tree");
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        let folders: usize = tree.iter().map(|r| r.folders.len()).sum();
        let rules: usize = tree.iter().map(|r| r.hidden_rules.len()).sum();
        let visible: i64 = tree.iter().map(|r| r.visible_images).sum();
        let hidden: i64 = tree.iter().map(|r| r.hidden_images).sum();
        println!(
            "folder-tree: db={db} roots={} folders={} hidden_rules={} visible_images={} hidden_images={} elapsed_ms={:.2}",
            tree.len(),
            folders,
            rules,
            visible,
            hidden,
            elapsed_ms
        );
        return;
    }
    if cmd == "hide-folder" {
        let db = opt(&opts, "db").expect("--db is required for hide-folder");
        let folder = opt(&opts, "folder").expect("--folder is required for hide-folder");
        let unhide = opt(&opts, "unhide").is_some();
        let conn = open_catalog(Path::new(&db)).expect("open catalog");
        let root_id: i64 = match opt(&opts, "root-id").and_then(|s| s.parse().ok()) {
            Some(id) => id,
            None => list_roots(&conn)
                .expect("list roots")
                .first()
                .map(|r| r.id)
                .expect("no roots in catalog"),
        };
        let started = Instant::now();
        let change = if unhide {
            unhide_folder(&conn, root_id, &folder).expect("unhide folder")
        } else {
            hide_folder(&conn, root_id, &folder).expect("hide folder")
        };
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        let hidden_total: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM images WHERE root_id=?1 AND hidden=1",
                [root_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let visible_total: i64 = meirai_lens_engine::db::total_images(&conn).unwrap_or(0);
        let rules = list_hidden_folders(&conn, root_id).unwrap_or_default();
        println!(
            "hide-folder: db={db} root_id={root_id} folder={} hidden={} changed_images={} rules={} hidden_in_root={} visible_total={} elapsed_ms={:.2}",
            change.rel_path,
            change.hidden,
            change.changed_images,
            rules.join(","),
            hidden_total,
            visible_total,
            elapsed_ms
        );
        return;
    }
    if cmd == "remove-root" {
        let db = opt(&opts, "db").expect("--db is required for remove-root");
        let conn = open_catalog(Path::new(&db)).expect("open catalog");
        let root_id: i64 = match opt(&opts, "root-id").and_then(|s| s.parse().ok()) {
            Some(id) => id,
            None => list_roots(&conn)
                .expect("list roots")
                .first()
                .map(|r| r.id)
                .expect("no roots in catalog"),
        };
        let ids = image_ids_for_root(&conn, root_id).expect("list root image ids");
        let bytes_before = db_file_size(Path::new(&db));
        let started = Instant::now();
        let removed = remove_root(&conn, root_id)
            .expect("remove root")
            .expect("root does not exist");
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        let remaining = list_roots(&conn).map(|r| r.len()).unwrap_or(0);
        println!(
            "remove-root: db={db} root_id={root_id} path={} queued_ids={} removed_images={} remaining_roots={} catalog_mb_before={:.1} catalog_mb_after={:.1} elapsed_ms={:.2}",
            removed.path,
            ids.len(),
            removed.removed_images,
            remaining,
            bytes_before as f64 / (1024.0 * 1024.0),
            db_file_size(Path::new(&db)) as f64 / (1024.0 * 1024.0),
            elapsed_ms
        );
        return;
    }
    if cmd == "prune-cache" {
        let db = opt(&opts, "db").expect("--db is required for prune-cache");
        let cache =
            PathBuf::from(opt(&opts, "cache").expect("--cache is required for prune-cache"));
        let budget_mb: u64 = opt(&opts, "budget-mb")
            .and_then(|s| s.parse().ok())
            .unwrap_or(2048);
        if let Err(e) = prune_cache(&db, &cache, budget_mb) {
            eprintln!("prune-cache failed: {e}");
            std::process::exit(1);
        }
        return;
    }
    let root = opt(&opts, "root").expect("--root is required");
    if cmd == "seed-app" {
        let data_dir =
            PathBuf::from(opt(&opts, "data-dir").unwrap_or_else(|| "bench-out/app-data".into()));
        let workers: usize = opt(&opts, "workers")
            .and_then(|s| s.parse().ok())
            .unwrap_or(12);
        let with_thumbs = opt(&opts, "no-thumbs").is_none();
        let scan_workers: usize = opt(&opts, "scan-workers")
            .and_then(|s| s.parse().ok())
            .unwrap_or(DEFAULT_SCAN_IO_WORKERS);
        if let Err(e) = seed_app(&root, &data_dir, workers, scan_workers, with_thumbs) {
            eprintln!("seed-app failed: {e}");
            std::process::exit(1);
        }
        return;
    }
    if cmd != "all" {
        eprintln!("unknown command '{cmd}'");
        std::process::exit(2);
    }
    let out_dir = PathBuf::from(opt(&opts, "out").unwrap_or_else(|| "bench-out/phase0".into()));
    fs::create_dir_all(&out_dir).expect("create out dir");
    let label = opt(&opts, "label").unwrap_or_else(|| {
        Path::new(&root)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "root".into())
    });
    let sweep_n: usize = opt(&opts, "sweep-n")
        .and_then(|s| s.parse().ok())
        .unwrap_or(240);
    let preview_n: usize = opt(&opts, "preview-n")
        .and_then(|s| s.parse().ok())
        .unwrap_or(48);
    let workers_override: Option<usize> = opt(&opts, "workers").and_then(|s| s.parse().ok());
    let scan_workers: usize = opt(&opts, "scan-workers")
        .and_then(|s| s.parse().ok())
        .unwrap_or(DEFAULT_SCAN_IO_WORKERS);
    let skip_thumbs = opt(&opts, "skip-thumbs").is_some();
    let root_path = PathBuf::from(&root);
    if !root_path.is_dir() {
        eprintln!("root folder does not exist: {root}");
        std::process::exit(1);
    }
    let started_wall = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    eprintln!(
        "== Phase 0 benchmark ==\nlabel: {label}\nroot: {root}\nout: {}",
        out_dir.display()
    );

    // 1. Discover files (read-only).
    let mut files = Vec::new();
    walk_images(&root_path, &mut files);
    let total_source_bytes: u64 = files.iter().map(|f| f.size.max(0) as u64).sum();
    eprintln!(
        "discovered {} supported images, {:.2} GB",
        files.len(),
        mb(total_source_bytes) / 1024.0
    );

    // 2. Metadata scan into a real catalog.
    let real_db = out_dir.join("real-catalog.sqlite");
    remove_sqlite_files(&real_db);
    let mut conn = open_catalog(&real_db).expect("open real catalog");
    let root_id = add_root(&conn, &root).expect("add root");
    let scan_start = Instant::now();
    let outcome = scan_root_with_options(
        &mut conn,
        root_id,
        &root,
        ScanOptions::with_workers(scan_workers),
        |_| {},
    )
    .expect("scan root");
    let scan_elapsed = scan_start.elapsed().as_secs_f64();
    let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); ANALYZE; PRAGMA optimize;");
    let real_db_bytes = db_file_size(&real_db);
    let coverage = metadata_coverage(&conn);
    let total_rows: i64 = meirai_lens_engine::db::total_images(&conn).unwrap_or(0);
    let mem_after_meta = mem_json();
    eprintln!(
        "metadata scan: {} files, {} indexed, {} unchanged, {} errors in {:.2}s ({:.2} ms/file), catalog {:.1} MB, total rows {}",
        outcome.files_seen,
        outcome.indexed,
        outcome.unchanged,
        outcome.errors,
        scan_elapsed,
        scan_elapsed * 1000.0 / outcome.files_seen.max(1) as f64,
        mb(real_db_bytes),
        total_rows
    );
    eprintln!("metadata coverage: {coverage}");
    let generator_coverage = generator_coverage(&conn);
    eprintln!("generator coverage: {generator_coverage}");
    eprintln!("memory after metadata scan: {mem_after_meta}");

    // 3. Search benchmark on the real catalog.
    let search_conn = open_reader(&real_db).expect("open real reader");
    let search_report = run_real_search_bench(&search_conn, real_db_bytes, total_rows);
    if let Some(cases) = search_report.get("cases").and_then(|v| v.as_array()) {
        for c in cases {
            let plus = if c["totalCapped"].as_bool().unwrap_or(false) {
                "+"
            } else {
                ""
            };
            eprintln!(
                "search {:30} total={:>6}{} p50={:>7.2}ms p95={:>7.2}ms",
                c["name"].as_str().unwrap_or(""),
                c["total"].as_u64().unwrap_or(0),
                plus,
                c["p50Ms"].as_f64().unwrap_or(0.0),
                c["p95Ms"].as_f64().unwrap_or(0.0)
            );
        }
    }
    drop(search_conn);

    // 4. Thumbnail benchmarks.
    let mut thumb_report = Value::Null;
    if !skip_thumbs {
        let sample: usize = match opt(&opts, "thumb-sample").as_deref() {
            Some("all") | None => files.len(),
            Some(s) => s.parse().unwrap_or(files.len()),
        };
        let sample = sample.min(files.len());
        let indices = sample_indices(files.len(), sample, 0x5EED);
        let sweep_indices = evenly_spaced(&indices, sweep_n.min(sample));
        let mut sweep = Vec::new();
        if !sweep_indices.is_empty() {
            for workers in [4usize, 6, 8, 12] {
                let cache = out_dir.join(format!("thumb-sweep-{workers}"));
                eprintln!(
                    "thumbnail sweep: workers={workers}, images={} ...",
                    sweep_indices.len()
                );
                let run = run_thumbs(&files, &sweep_indices, &cache, workers, THUMB_SPEC, false);
                eprintln!(
                    "  {:.2} img/s, {:.1} MB/s, failed={}, cache={:.1} MB, peakWS={:.0} MB",
                    run.images_per_s, run.source_mb_per_s, run.failed, run.cache_mb, run.peak_ws_mb
                );
                sweep.push(run.to_json());
            }
        }
        // Choose the worker count by throughput unless explicitly overridden
        // (cold-HDD runs pass --workers 12 from the fast-disk sweep to avoid a
        // page-cache-biased sweep on the HDD sample).
        let chosen_workers = workers_override.unwrap_or_else(|| {
            [4usize, 6, 8, 12]
                .iter()
                .copied()
                .zip(sweep.iter())
                .max_by(|a, b| {
                    a.1["imagesPerSecond"]
                        .as_f64()
                        .unwrap_or(0.0)
                        .partial_cmp(&b.1["imagesPerSecond"].as_f64().unwrap_or(0.0))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(w, _)| w)
                .unwrap_or(12)
        });
        let full_cache = out_dir.join("thumb-cache");
        eprintln!(
            "thumbnail run: images={}, workers={chosen_workers} (sample={} of {} discovered) ...",
            indices.len(),
            indices.len(),
            files.len()
        );
        let full = run_thumbs(
            &files,
            &indices,
            &full_cache,
            chosen_workers,
            THUMB_SPEC,
            true,
        );
        eprintln!(
            "  {:.2} img/s, {:.1} MB/s, completed={}, failed={}, cache={:.1} MB, elapsed={:.1}s, peakWS={:.0} MB",
            full.images_per_s,
            full.source_mb_per_s,
            full.completed,
            full.failed,
            full.cache_mb,
            full.elapsed_s,
            full.peak_ws_mb
        );
        let preview_indices = evenly_spaced(&indices, preview_n.min(indices.len()));
        let preview_cache = out_dir.join("preview-cache");
        eprintln!("preview benchmark: images={} ...", preview_indices.len());
        let preview = run_thumbs(
            &files,
            &preview_indices,
            &preview_cache,
            chosen_workers,
            PREVIEW_SPEC,
            false,
        );
        eprintln!(
            "  {:.2} img/s, failed={}, cache={:.1} MB, elapsed={:.1}s",
            preview.images_per_s, preview.failed, preview.cache_mb, preview.elapsed_s
        );
        thumb_report = json!({
            "sampleRequested": sample,
            "sampleSize": indices.len(),
            "sweepSampleSize": sweep_indices.len(),
            "sweep": sweep,
            "chosenWorkers": chosen_workers,
            "full": full.to_json(),
            "fullCacheKept": full_cache.to_string_lossy(),
            "preview": preview.to_json(),
            "previewEdge": PREVIEW_EDGE,
            "thumbEdge": THUMB_EDGE,
            "memoryAfterThumbnails": mem_json(),
        });
    }

    let report = json!({
        "phase": "phase-0",
        "generatedAtUnix": started_wall,
        "generatedAtMs": now_ms(),
        "label": label,
        "root": root,
        "parserVersion": PARSER_VERSION,
        "scanIoWorkers": scan_workers,
        "generatorCoverage": generator_coverage,
        "sqliteVersion": sqlite_version(),
        "machine": {
            "logicalCpus": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0),
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
        },
        "files": {
            "supportedImages": files.len(),
            "sourceGb": round2(mb(total_source_bytes) / 1024.0),
        },
        "metadata": {
            "filesSeen": outcome.files_seen,
            "indexed": outcome.indexed,
            "unchanged": outcome.unchanged,
            "errors": outcome.errors,
            "missingMarked": outcome.missing_marked,
            "scanSeconds": round2(scan_elapsed),
            "msPerFile": round2(scan_elapsed * 1000.0 / outcome.files_seen.max(1) as f64),
            "catalogBytes": real_db_bytes,
            "catalogMb": round1(mb(real_db_bytes)),
            "totalRows": total_rows,
            "coverage": coverage,
            "memoryAfter": mem_after_meta,
        },
        "search": search_report,
        "thumbnails": thumb_report,
        "finalMemory": mem_json(),
    });
    let results_path = out_dir.join("results.json");
    fs::write(
        &results_path,
        serde_json::to_string_pretty(&report).unwrap(),
    )
    .expect("write results");
    eprintln!("wrote {}", results_path.display());
    eprintln!("final memory: {}", mem_json());
}
