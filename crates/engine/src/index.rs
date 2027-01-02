//! Recursive scan and catalog reconciliation.
//!
//! Phase 0 uses an iterative, symlink-safe walk with batched write
//! transactions. Only new or changed files are parsed; vanished files are
//! flagged missing (never deleted) after a complete successful walk of their
//! root, which keeps favorites and offline roots intact.

use crate::db::now_ms;
use crate::generator::classify_generator;
use crate::metadata::{extract_metadata, inspect_file, ImageFormat, PARSER_VERSION};
use crate::model::{
    ImageCard, ImageDetail, MetaPair, RawBlockInfo, RawMetadataResponse, ScanStatus,
};
use crate::search::SearchError;
use crate::thumbs::{EnqueueOutcome, ThumbService};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BATCH_SIZE: usize = 200;
/// Default bounded I/O worker count for metadata scans. Chosen from the
/// M1-07 2/4/6/8-worker measurements: 2 workers capture most of the SSD gain
/// while limiting HDD seek thrash (4+ readers degraded the cold HDD sweep
/// substantially). Override per scan with `ScanOptions`.
pub const DEFAULT_SCAN_IO_WORKERS: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanOptions {
    /// Bounded scan I/O workers for `stat` and metadata header reads.
    pub io_workers: usize,
}

impl Default for ScanOptions {
    fn default() -> Self {
        ScanOptions {
            io_workers: DEFAULT_SCAN_IO_WORKERS,
        }
    }
}

impl ScanOptions {
    pub fn with_workers(io_workers: usize) -> Self {
        ScanOptions {
            io_workers: io_workers.clamp(1, 32),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ScanOutcome {
    pub files_seen: u64,
    pub indexed: u64,
    pub unchanged: u64,
    pub errors: u64,
    pub missing_marked: u64,
    pub duration_ms: f64,
}

#[derive(Default)]
struct BatchStats {
    indexed: u64,
    unchanged: u64,
    errors: u64,
    /// Errors while stat-ing a file; any such error makes the walk partial so
    /// missing-file reconciliation is skipped for this root.
    traversal_errors: u64,
}

/// A file discovered during ordered directory enumeration, before `stat`.
struct WalkItem {
    abs: PathBuf,
    rel: String,
    filename: String,
    folder: String,
    ext: String,
}

struct FileStat {
    size: i64,
    mtime_ns: i64,
    created_ns: Option<i64>,
}

struct FoundFile {
    abs: PathBuf,
    rel: String,
    filename: String,
    folder: String,
    ext: String,
    size: i64,
    mtime_ns: i64,
    created_ns: Option<i64>,
}

/// Parsed metadata ready for the single SQLite writer thread.
struct PreparedFile {
    format: String,
    width: Option<u32>,
    height: Option<u32>,
    source: Option<String>,
    metadata_state: String,
    raw_blocks_json: String,
    prompt: Option<String>,
    negative: Option<String>,
    model: Option<String>,
    model_hash: Option<String>,
    vae: Option<String>,
    sampler: Option<String>,
    scheduler: Option<String>,
    steps: Option<i64>,
    cfg_scale: Option<f64>,
    seed_text: Option<String>,
    seed_num: Option<i64>,
    clip_skip: Option<i64>,
    extra: String,
    extra_json: String,
    generator: &'static str,
    generator_confidence: &'static str,
    generator_evidence: String,
    had_error: bool,
}

// ---------------------------------------------------------------------------
// Bounded ordered scan I/O pool (M1-07)
// ---------------------------------------------------------------------------

type IoTask = Box<dyn FnOnce() + Send + 'static>;

/// Persistent bounded worker pool used for parallel `stat` and header reads
/// inside a single root scan. Results are reassembled in input order by
/// `map_ordered`, so enumeration/write order and IDs stay deterministic while
/// workers only touch the filesystem; the caller's thread owns SQLite writes.
struct IoPool {
    tx: Option<Sender<IoTask>>,
    handles: Vec<JoinHandle<()>>,
    workers: usize,
}

impl IoPool {
    fn new(workers: usize) -> Self {
        let workers = workers.clamp(1, 32);
        let (tx, rx) = mpsc::channel::<IoTask>();
        let rx = Arc::new(Mutex::new(rx));
        let mut handles = Vec::with_capacity(workers);
        for index in 0..workers {
            let rx = rx.clone();
            let handle = std::thread::Builder::new()
                .name(format!("afb-scan-io-{index}"))
                .spawn(move || loop {
                    // Hold the receiver lock only while waiting for/receiving
                    // the next task; the task itself runs unlocked in parallel.
                    let task = match rx.lock() {
                        Ok(guard) => guard.recv(),
                        Err(_) => break,
                    };
                    match task {
                        Ok(task) => task(),
                        Err(_) => break,
                    }
                })
                .expect("spawn scan I/O worker");
            handles.push(handle);
        }
        IoPool {
            tx: Some(tx),
            handles,
            workers,
        }
    }

    /// Run `f` over `items` with at most `workers` concurrent tasks and return
    /// results in the original input order.
    fn map_ordered<T, R, F>(&self, items: Vec<T>, f: F) -> Vec<R>
    where
        T: Send + 'static,
        R: Send + 'static,
        F: Fn(T) -> R + Send + Sync + 'static,
    {
        let len = items.len();
        if len == 0 {
            return Vec::new();
        }
        if self.workers <= 1 {
            return items.into_iter().map(f).collect();
        }
        // Dispatch small contiguous chunks per worker instead of one channel
        // task per file: this keeps queue overhead negligible on warm unchanged
        // scans and preserves sequential HDD locality within each chunk.
        let chunk_size = (len / (self.workers * 3)).clamp(4, 16);
        let mut chunks: Vec<Vec<(usize, T)>> = Vec::new();
        let mut current: Vec<(usize, T)> = Vec::with_capacity(chunk_size);
        for (index, item) in items.into_iter().enumerate() {
            current.push((index, item));
            if current.len() >= chunk_size {
                chunks.push(std::mem::take(&mut current));
            }
        }
        if !current.is_empty() {
            chunks.push(current);
        }
        let chunk_count = chunks.len();
        let (tx, rx) = mpsc::channel::<Vec<(usize, R)>>();
        let f = Arc::new(f);
        let pool_tx = self.tx.as_ref().expect("scan I/O pool is open");
        for chunk in chunks {
            let tx = tx.clone();
            let f = f.clone();
            pool_tx
                .send(Box::new(move || {
                    let results: Vec<(usize, R)> = chunk
                        .into_iter()
                        .map(|(index, item)| (index, f(item)))
                        .collect();
                    let _ = tx.send(results);
                }))
                .expect("scan I/O pool closed unexpectedly");
        }
        drop(tx);
        let mut slots: Vec<Option<R>> = (0..len).map(|_| None).collect();
        for _ in 0..chunk_count {
            let results = rx.recv().expect("scan I/O worker dropped a result chunk");
            for (index, result) in results {
                slots[index] = Some(result);
            }
        }
        slots
            .into_iter()
            .map(|slot| slot.expect("missing ordered scan result"))
            .collect()
    }
}

impl Drop for IoPool {
    fn drop(&mut self) {
        self.tx.take();
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }
    }
}

fn system_time_ns(t: SystemTime) -> i64 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => (d.as_nanos().min(i64::MAX as u128)) as i64,
        Err(_) => 0,
    }
}

fn skip_dir_name(name: &str) -> bool {
    matches!(
        name,
        "$RECYCLE.BIN" | "System Volume Information" | ".git" | "node_modules"
    )
}

fn path_to_abs(root: &str, rel: &str) -> PathBuf {
    let mut p = PathBuf::from(root);
    for part in rel.split('/') {
        if !part.is_empty() {
            p.push(part);
        }
    }
    p
}

/// Scan one root and reconcile its catalog rows. `progress` is called after
/// every committed batch; it should be cheap (the app throttles UI updates).
/// Uses the default bounded scan I/O worker count (see [`ScanOptions`]).
pub fn scan_root(
    conn: &mut Connection,
    root_id: i64,
    root_path: &str,
    progress: impl FnMut(&ScanStatus),
) -> Result<ScanOutcome, SearchError> {
    scan_root_with_options(conn, root_id, root_path, ScanOptions::default(), progress)
}

/// Scan one root with an explicit bounded I/O configuration (M1-07).
///
/// Directory enumeration stays ordered on the caller thread. A bounded
/// [`IoPool`] parallelizes `stat` and header metadata reads while this thread
/// remains the single SQLite writer, committing one transaction per batch.
/// Existing rows with the same `(size, mtime)` fingerprint are unchanged and
/// skip header reads entirely. Rows with a stale `parser_version` are also
/// counted unchanged here and are left for the low-priority background
/// metadata backfill pass (M1-08), so a parser bump never turns a startup scan
/// into a synchronous header re-read.
pub fn scan_root_with_options(
    conn: &mut Connection,
    root_id: i64,
    root_path: &str,
    options: ScanOptions,
    mut progress: impl FnMut(&ScanStatus),
) -> Result<ScanOutcome, SearchError> {
    let started = Instant::now();
    let root = PathBuf::from(root_path);

    if !root.is_dir() {
        let _ = conn.execute("UPDATE roots SET online=0 WHERE id=?1", params![root_id]);
        return Err(SearchError {
            message: format!("Root is not available: {root_path}"),
        });
    }
    conn.execute("UPDATE roots SET online=1 WHERE id=?1", params![root_id])?;
    conn.execute_batch(
        "DROP TABLE IF EXISTS temp.scan_seen;
         CREATE TEMP TABLE scan_seen(id INTEGER PRIMARY KEY) WITHOUT ROWID;",
    )?;

    let mut status = ScanStatus {
        running: true,
        phase: "scanning".into(),
        roots_total: 1,
        ..Default::default()
    };

    let pool = IoPool::new(options.io_workers.max(1));
    let mut stack: Vec<(PathBuf, String)> = vec![(root.clone(), String::new())];
    let mut batch: Vec<WalkItem> = Vec::with_capacity(BATCH_SIZE);
    let mut traversal_ok = true;
    let mut walk_errors: u64 = 0;
    let mut outcome = ScanOutcome::default();

    while let Some((dir, rel_dir)) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(it) => it,
            Err(_) => {
                traversal_ok = false;
                status.errors += 1;
                walk_errors += 1;
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(e) => e,
                Err(_) => {
                    traversal_ok = false;
                    status.errors += 1;
                    walk_errors += 1;
                    continue;
                }
            };
            let ft = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => {
                    traversal_ok = false;
                    status.errors += 1;
                    walk_errors += 1;
                    continue;
                }
            };
            if ft.is_symlink() {
                continue;
            }
            let name = entry.file_name();
            let name_str = name.to_string_lossy().to_string();
            if ft.is_dir() {
                if !skip_dir_name(&name_str) {
                    let rel = if rel_dir.is_empty() {
                        name_str
                    } else {
                        format!("{rel_dir}/{name_str}")
                    };
                    stack.push((entry.path(), rel));
                }
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let Some(ext) = Path::new(&name_str)
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
            else {
                continue;
            };
            if ImageFormat::from_extension(&ext).is_none() {
                continue;
            }
            let rel = if rel_dir.is_empty() {
                name_str.clone()
            } else {
                format!("{rel_dir}/{name_str}")
            };
            // `stat` + header reads are handled by the bounded pool once the
            // ordered walker fills a batch.
            batch.push(WalkItem {
                abs: entry.path(),
                rel,
                filename: name_str,
                folder: rel_dir.clone(),
                ext,
            });

            if batch.len() >= BATCH_SIZE {
                let stats = process_batch(conn, root_id, &mut batch, &mut status, &pool)?;
                outcome.indexed += stats.indexed;
                outcome.unchanged += stats.unchanged;
                outcome.errors += stats.errors;
                if stats.traversal_errors > 0 {
                    traversal_ok = false;
                }
                progress(&status);
            }
        }
    }

    if !batch.is_empty() {
        let stats = process_batch(conn, root_id, &mut batch, &mut status, &pool)?;
        outcome.indexed += stats.indexed;
        outcome.unchanged += stats.unchanged;
        outcome.errors += stats.errors;
        if stats.traversal_errors > 0 {
            traversal_ok = false;
        }
    }
    drop(pool);

    // Walk errors (unreadable dir/entry/stat failure) are reported in the
    // outcome and make the walk partial so missing-file reconciliation is safe.
    outcome.errors += walk_errors;
    outcome.files_seen = status.files_seen;
    if traversal_ok {
        let missing = conn.execute(
            "UPDATE images SET missing=1
             WHERE root_id=?1 AND missing=0
               AND id NOT IN (SELECT id FROM scan_seen)",
            params![root_id],
        )? as u64;
        outcome.missing_marked = missing;
        conn.execute(
            "UPDATE roots SET last_scan_ok=1 WHERE id=?1",
            params![root_id],
        )?;
    } else {
        // A partial walk must never mark unvisited files as missing.
        conn.execute(
            "UPDATE roots SET last_scan_ok=0 WHERE id=?1",
            params![root_id],
        )?;
    }
    conn.execute(
        "UPDATE roots SET last_scan_at=?1, online=1 WHERE id=?2",
        params![now_ms(), root_id],
    )?;
    let _ = conn.execute_batch("DROP TABLE IF EXISTS temp.scan_seen;");

    status.phase = "done".into();
    status.indexed = outcome.indexed;
    status.unchanged = outcome.unchanged;
    status.errors = outcome.errors;
    status.running = false;
    progress(&status);
    outcome.duration_ms = started.elapsed().as_secs_f64() * 1000.0;
    Ok(outcome)
}

enum FileIoOutcome {
    Unchanged {
        id: i64,
        was_missing: bool,
    },
    Indexed {
        file: FoundFile,
        prepared: Box<PreparedFile>,
    },
    StatError,
}

type ExistingRow = (i64, i64, i64, i64);

/// Resolve the existing catalog row on the writer thread, then run one bounded
/// I/O task per file in parallel: `stat` the file, compare its fingerprint with
/// the expected row, and only for new/changed files read the header and extract
/// metadata (stat + header read stay adjacent for HDD locality; unchanged rows
/// never open the file). Results are stitched back in ordered-walker order;
/// the final inserts/updates commit in one transaction on the single writer.
fn process_batch(
    conn: &mut Connection,
    root_id: i64,
    batch: &mut Vec<WalkItem>,
    status: &mut ScanStatus,
    pool: &IoPool,
) -> Result<BatchStats, SearchError> {
    let mut stats = BatchStats::default();
    let items = std::mem::take(batch);

    // Batch catalog lookups in one read transaction before dispatching I/O.
    let with_existing: Vec<(WalkItem, Option<ExistingRow>)> = {
        let read_tx = conn.transaction()?;
        let mut stmt = read_tx.prepare_cached(
            "SELECT id, size_bytes, mtime_ns, missing
             FROM images WHERE root_id=?1 AND rel_path=?2",
        )?;
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            let existing: Option<ExistingRow> = stmt
                .query_row(params![root_id, &item.rel], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })
                .optional()?;
            out.push((item, existing));
        }
        drop(stmt);
        read_tx.commit()?;
        out
    };

    let outcomes = pool.map_ordered(with_existing, |(item, existing)| {
        let meta = match fs::metadata(&item.abs) {
            Ok(meta) => meta,
            Err(_) => return FileIoOutcome::StatError,
        };
        let stat = FileStat {
            size: meta.len().min(i64::MAX as u64) as i64,
            mtime_ns: meta.modified().map(system_time_ns).unwrap_or(0),
            created_ns: meta.created().ok().map(system_time_ns),
        };
        if let Some((id, size, mtime, missing)) = existing {
            if size == stat.size && mtime == stat.mtime_ns {
                // Unchanged fingerprint (including rows with a stale parser
                // version, which the M1-08 backfill handles separately).
                return FileIoOutcome::Unchanged {
                    id,
                    was_missing: missing != 0,
                };
            }
        }
        let file = FoundFile {
            abs: item.abs,
            rel: item.rel,
            filename: item.filename,
            folder: item.folder,
            ext: item.ext,
            size: stat.size,
            mtime_ns: stat.mtime_ns,
            created_ns: stat.created_ns,
        };
        let prepared = Box::new(prepare_file(&file));
        FileIoOutcome::Indexed { file, prepared }
    });

    let mut unchanged: Vec<(i64, bool)> = Vec::new();
    let mut to_write: Vec<(FoundFile, PreparedFile)> = Vec::new();
    for outcome in outcomes {
        match outcome {
            FileIoOutcome::Unchanged { id, was_missing } => {
                status.files_seen += 1;
                unchanged.push((id, was_missing));
            }
            FileIoOutcome::Indexed { file, prepared } => {
                status.files_seen += 1;
                to_write.push((file, *prepared));
            }
            FileIoOutcome::StatError => {
                stats.errors += 1;
                stats.traversal_errors += 1;
            }
        }
    }
    if unchanged.is_empty() && to_write.is_empty() {
        status.errors += stats.errors;
        return Ok(stats);
    }

    let tx = conn.transaction()?;
    {
        let mut seen_stmt = tx.prepare_cached("INSERT OR IGNORE INTO scan_seen(id) VALUES (?1)")?;
        for (id, was_missing) in &unchanged {
            if *was_missing {
                tx.execute("UPDATE images SET missing=0 WHERE id=?1", params![id])?;
            }
            seen_stmt.execute(params![id])?;
            stats.unchanged += 1;
        }
        for (file, prepared) in &to_write {
            let (id, had_error) = write_prepared_row(&tx, root_id, file, prepared)?;
            seen_stmt.execute(params![id])?;
            stats.indexed += 1;
            if had_error {
                stats.errors += 1;
            }
        }
    }
    tx.commit()?;
    status.indexed += stats.indexed;
    status.unchanged += stats.unchanged;
    status.errors += stats.errors;
    Ok(stats)
}

/// Read headers and extract normalized metadata/generator origin for one file
/// (never pixels). This is pure file-I/O + CPU work, safe on pool workers.
fn prepare_file(file: &FoundFile) -> PreparedFile {
    let inspected = inspect_file(&file.abs);
    let had_error = inspected.is_err();
    let (format, width, height, blocks, raw_blocks_json) = match inspected {
        Ok(info) => {
            let blocks = info.blocks;
            let info_list: Vec<RawBlockInfo> = blocks
                .iter()
                .map(|b| RawBlockInfo {
                    key: b.key.clone(),
                    format: b.format.clone(),
                    size_bytes: b.text.len(),
                })
                .collect();
            let raw_blocks = serde_json::to_string(&info_list).unwrap_or_else(|_| "[]".into());
            (
                info.format.as_str().to_string(),
                info.width,
                info.height,
                blocks,
                raw_blocks,
            )
        }
        Err(_) => (
            format_from_ext(&file.ext),
            None,
            None,
            Vec::new(),
            "[]".into(),
        ),
    };
    let metadata = if had_error {
        Default::default()
    } else {
        extract_metadata(&blocks)
    };
    let metadata_state = if had_error {
        "error"
    } else if metadata.has_any_field() {
        "ok"
    } else {
        "none"
    };
    let mut width = width;
    let mut height = height;
    if width.is_none() || height.is_none() {
        // Some parsers (e.g. raw EXIF-less JPEG fallbacks) put dimensions in extras.
        if let Some(pair) = metadata.extras.iter().find(|p| p.key == "width") {
            width = pair.value.parse().ok();
        }
        if let Some(pair) = metadata.extras.iter().find(|p| p.key == "height") {
            height = pair.value.parse().ok();
        }
    }
    let seed_text = metadata.seed.clone();
    let seed_num = seed_text
        .as_deref()
        .and_then(|s| s.trim().parse::<i64>().ok());
    let extra = metadata.searchable_extra_text();
    let extra_json = serde_json::to_string(&metadata.extras).unwrap_or_else(|_| "[]".into());
    let classification = classify_generator(&metadata, &blocks);
    PreparedFile {
        format,
        width,
        height,
        source: metadata.source,
        metadata_state: metadata_state.to_string(),
        raw_blocks_json,
        prompt: metadata.prompt,
        negative: metadata.negative_prompt,
        model: metadata.model,
        model_hash: metadata.model_hash,
        vae: metadata.vae,
        sampler: metadata.sampler,
        scheduler: metadata.scheduler,
        steps: metadata.steps,
        cfg_scale: metadata.cfg_scale,
        seed_text,
        seed_num,
        clip_skip: metadata.clip_skip,
        extra,
        extra_json,
        generator: classification.generator.as_str(),
        generator_confidence: classification.confidence.as_str(),
        generator_evidence: classification.evidence,
        had_error,
    }
}

/// Returns (image id, had a container/parse error). Only called by the single
/// SQLite writer thread.
fn write_prepared_row(
    conn: &Connection,
    root_id: i64,
    file: &FoundFile,
    prepared: &PreparedFile,
) -> Result<(i64, bool), SearchError> {
    let now = now_ms();
    let id: i64 = conn.query_row(
        "INSERT INTO images(
            root_id, rel_path, filename, folder, ext, format, size_bytes, mtime_ns, created_ns,
            width, height, source, metadata_state, parser_version, indexed_at, missing, hidden,
            spoiled, raw_blocks,
            prompt, negative, model, model_hash, vae, sampler, scheduler, steps, cfg_scale,
            seed_text, seed_num, clip_skip, extra, extra_json,
            generator, generator_confidence, generator_evidence)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, 0,
                 CASE WHEN EXISTS (
                    SELECT 1 FROM hidden_folders hf
                    WHERE hf.root_id=?1
                      AND (hf.rel_path=?4
                           OR substr(?4, 1, length(hf.rel_path) + 1) = hf.rel_path || '/')
                 ) THEN 1 ELSE 0 END,
                 0, ?16,
                 ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33)
         ON CONFLICT(root_id, rel_path) DO UPDATE SET
            filename=excluded.filename, folder=excluded.folder, ext=excluded.ext, format=excluded.format,
            size_bytes=excluded.size_bytes, mtime_ns=excluded.mtime_ns, created_ns=excluded.created_ns,
            width=excluded.width, height=excluded.height, source=excluded.source,
            metadata_state=excluded.metadata_state, parser_version=excluded.parser_version,
            indexed_at=excluded.indexed_at, missing=0, hidden=excluded.hidden,
            raw_blocks=excluded.raw_blocks,
            prompt=excluded.prompt, negative=excluded.negative, model=excluded.model,
            model_hash=excluded.model_hash, vae=excluded.vae, sampler=excluded.sampler,
            scheduler=excluded.scheduler, steps=excluded.steps, cfg_scale=excluded.cfg_scale,
            seed_text=excluded.seed_text, seed_num=excluded.seed_num, clip_skip=excluded.clip_skip,
            extra=excluded.extra, extra_json=excluded.extra_json,
            generator=excluded.generator, generator_confidence=excluded.generator_confidence,
            generator_evidence=excluded.generator_evidence
         RETURNING id",
        params![
            root_id,
            &file.rel,
            &file.filename,
            &file.folder,
            &file.ext,
            &prepared.format,
            file.size,
            file.mtime_ns,
            file.created_ns,
            prepared.width,
            prepared.height,
            prepared.source.as_deref(),
            &prepared.metadata_state,
            PARSER_VERSION as i64,
            now,
            &prepared.raw_blocks_json,
            prepared.prompt.as_deref(),
            prepared.negative.as_deref(),
            prepared.model.as_deref(),
            prepared.model_hash.as_deref(),
            prepared.vae.as_deref(),
            prepared.sampler.as_deref(),
            prepared.scheduler.as_deref(),
            prepared.steps,
            prepared.cfg_scale,
            prepared.seed_text.as_deref(),
            prepared.seed_num,
            prepared.clip_skip,
            &prepared.extra,
            &prepared.extra_json,
            prepared.generator,
            prepared.generator_confidence,
            &prepared.generator_evidence,
        ],
        |r| r.get(0),
    )?;
    Ok((id, prepared.had_error))
}

/// Update metadata columns of an existing row in place (M1-08 backfill).
/// Identity, path, fingerprint, favorites, saved filters, settings and
/// thumbnail cache keys are intentionally untouched.
fn update_prepared_row(
    conn: &Connection,
    id: i64,
    prepared: &PreparedFile,
) -> Result<(), SearchError> {
    conn.execute(
        "UPDATE images SET
            format=?1, width=?2, height=?3, source=?4, metadata_state=?5, parser_version=?6,
            indexed_at=?7, raw_blocks=?8, prompt=?9, negative=?10, model=?11, model_hash=?12,
            vae=?13, sampler=?14, scheduler=?15, steps=?16, cfg_scale=?17, seed_text=?18,
            seed_num=?19, clip_skip=?20, extra=?21, extra_json=?22, generator=?23,
            generator_confidence=?24, generator_evidence=?25, missing=0
         WHERE id=?26",
        params![
            &prepared.format,
            prepared.width,
            prepared.height,
            prepared.source.as_deref(),
            &prepared.metadata_state,
            PARSER_VERSION as i64,
            now_ms(),
            &prepared.raw_blocks_json,
            prepared.prompt.as_deref(),
            prepared.negative.as_deref(),
            prepared.model.as_deref(),
            prepared.model_hash.as_deref(),
            prepared.vae.as_deref(),
            prepared.sampler.as_deref(),
            prepared.scheduler.as_deref(),
            prepared.steps,
            prepared.cfg_scale,
            prepared.seed_text.as_deref(),
            prepared.seed_num,
            prepared.clip_skip,
            &prepared.extra,
            &prepared.extra_json,
            prepared.generator,
            prepared.generator_confidence,
            &prepared.generator_evidence,
            id,
        ],
    )?;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackfillAction {
    Continue,
    Pause,
    Stop,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackfillProgress {
    pub updated: u64,
    pub skipped: u64,
    pub errors: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct BackfillOptions {
    /// Small transactions keep the background pass interruptible and low
    /// impact on the UI/other readers.
    pub batch_size: usize,
    /// Bounded header-read workers for the low-priority pass (default 1).
    pub io_workers: usize,
    /// Sleep before re-checking a paused pass.
    pub pause_ms: u64,
}

impl Default for BackfillOptions {
    fn default() -> Self {
        BackfillOptions {
            batch_size: 20,
            io_workers: 1,
            pause_ms: 100,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackfillOutcome {
    pub updated: u64,
    pub skipped: u64,
    pub errors: u64,
}

struct StaleRow {
    id: i64,
    root_id: i64,
    rel_path: String,
    filename: String,
    folder: String,
    ext: String,
    size_bytes: i64,
    mtime_ns: i64,
    created_ns: Option<i64>,
}

/// Low-priority metadata-only backfill for rows whose `parser_version` is
/// older than the current parser (M1-08). Rows are re-read from headers and
/// updated in place, one small transaction per batch. Files whose size/mtime
/// changed or whose root is offline are skipped for the normal incremental
/// scan; they remain stale and are retried on the next call/launch. Because
/// each committed batch advances `parser_version`, an interrupted pass resumes
/// where it left off. No thumbnail/preview cache entry is touched or deleted.
///
/// `control` is polled before every batch: return `Continue` to process,
/// `Pause` to sleep `options.pause_ms` and re-check, or `Stop` to leave the
/// remaining stale rows for the next launch.
pub fn backfill_stale_metadata(
    conn: &mut Connection,
    roots: &[(i64, String)],
    options: &BackfillOptions,
    mut control: impl FnMut(&BackfillProgress) -> BackfillAction,
) -> Result<BackfillOutcome, SearchError> {
    let batch_size = options.batch_size.clamp(1, 1000) as i64;
    let pause = Duration::from_millis(options.pause_ms);
    let mut root_map: HashMap<i64, String> = HashMap::new();
    for (id, path) in roots {
        if Path::new(path).is_dir() {
            root_map.insert(*id, path.clone());
        }
    }
    let pool = IoPool::new(options.io_workers.max(1));
    let mut outcome = BackfillOutcome::default();
    let mut last_id = 0i64;

    loop {
        let progress = BackfillProgress {
            updated: outcome.updated,
            skipped: outcome.skipped,
            errors: outcome.errors,
        };
        match control(&progress) {
            BackfillAction::Continue => {}
            BackfillAction::Pause => {
                std::thread::sleep(pause);
                continue;
            }
            BackfillAction::Stop => break,
        }

        let rows: Vec<StaleRow> = {
            let mut stmt = conn.prepare(
                "SELECT id, root_id, rel_path, filename, folder, ext, size_bytes, mtime_ns, created_ns
                 FROM images
                 WHERE id > ?1 AND parser_version < ?2 AND missing = 0
                 ORDER BY id LIMIT ?3",
            )?;
            let mapped =
                stmt.query_map(params![last_id, PARSER_VERSION as i64, batch_size], |r| {
                    Ok(StaleRow {
                        id: r.get(0)?,
                        root_id: r.get(1)?,
                        rel_path: r.get(2)?,
                        filename: r.get(3)?,
                        folder: r.get(4)?,
                        ext: r.get(5)?,
                        size_bytes: r.get(6)?,
                        mtime_ns: r.get(7)?,
                        created_ns: r.get(8)?,
                    })
                })?;
            let mut rows = Vec::new();
            for row in mapped {
                rows.push(row?);
            }
            rows
        };
        if rows.is_empty() {
            break;
        }
        if let Some(last) = rows.last() {
            last_id = last.id;
        }

        let mut work: Vec<(StaleRow, FoundFile)> = Vec::new();
        for row in rows {
            let Some(root) = root_map.get(&row.root_id) else {
                outcome.skipped += 1;
                continue;
            };
            let abs = path_to_abs(root, &row.rel_path);
            let meta = match fs::metadata(&abs) {
                Ok(meta) => meta,
                Err(_) => {
                    outcome.skipped += 1;
                    continue;
                }
            };
            let size = meta.len().min(i64::MAX as u64) as i64;
            let mtime = meta.modified().map(system_time_ns).unwrap_or(0);
            if size != row.size_bytes || mtime != row.mtime_ns {
                outcome.skipped += 1;
                continue;
            }
            let file = FoundFile {
                abs,
                rel: row.rel_path.clone(),
                filename: row.filename.clone(),
                folder: row.folder.clone(),
                ext: row.ext.clone(),
                size: row.size_bytes,
                mtime_ns: row.mtime_ns,
                created_ns: row.created_ns,
            };
            work.push((row, file));
        }
        if work.is_empty() {
            continue;
        }

        let prepared = pool.map_ordered(work, |(row, file)| {
            let prepared = prepare_file(&file);
            (row, prepared)
        });
        let tx = conn.transaction()?;
        for (row, prepared) in &prepared {
            update_prepared_row(&tx, row.id, prepared)?;
            outcome.updated += 1;
            if prepared.had_error {
                outcome.errors += 1;
            }
        }
        tx.commit()?;
    }
    Ok(outcome)
}

fn format_from_ext(ext: &str) -> String {
    match ext {
        "jpg" | "jpeg" => "jpeg",
        "webp" => "webp",
        _ => "png",
    }
    .into()
}

/// Rebuild the low-priority background thumbnail queue from online catalog
/// rows that lack a cache file. Used at startup (to resume a fill interrupted
/// by closing the app) and after each scan. Streams rows so memory stays flat
/// at 500k.
///
/// Rows with `metadata_state='error'` are never enqueued (their files already
/// failed container parsing; they stay visible in the catalog/UI). Cache hits
/// are skipped without locking; rows already queued (including high-priority
/// viewport work) are deduplicated by the thumbnail service; rows in
/// transient-failure backoff are skipped until their backoff expires or their
/// file fingerprint changes.
pub fn enqueue_background_thumbs(
    conn: &Connection,
    roots: &[(i64, String)],
    cache_dir: &Path,
    roots_online: &[bool],
    thumbs: &ThumbService,
) -> Result<usize, SearchError> {
    let mut queued = 0usize;
    let mut stmt = conn.prepare(
        "SELECT i.id, i.root_id, i.rel_path, i.size_bytes, i.mtime_ns
         FROM images i
         WHERE i.missing=0 AND i.hidden=0 AND i.metadata_state!='error'
         ORDER BY i.mtime_ns DESC, i.id DESC",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let root_id: i64 = row.get(1)?;
        let rel: String = row.get(2)?;
        let size: i64 = row.get(3)?;
        let mtime: i64 = row.get(4)?;
        let Some(idx) = roots.iter().position(|(rid, _)| *rid == root_id) else {
            continue;
        };
        if roots_online.get(idx).copied() == Some(false) {
            continue;
        }
        let abs = path_to_abs(&roots[idx].1, &rel);
        let dst =
            crate::thumbs::cache_abs_path(cache_dir, id, size, mtime, crate::model::THUMB_SPEC);
        if dst.is_file() {
            continue;
        }
        match thumbs.enqueue_background(id, &abs, size, mtime)? {
            EnqueueOutcome::Queued => queued += 1,
            EnqueueOutcome::AlreadyQueued | EnqueueOutcome::Cached | EnqueueOutcome::Backoff => {}
        }
    }
    Ok(queued)
}

/// Lightweight card row lookup used by tests and the clipping/edit paths.
pub fn get_card(conn: &Connection, id: i64) -> Result<Option<ImageCard>, SearchError> {
    let card = conn
        .query_row(
            "SELECT i.id, i.filename, i.folder, i.width, i.height,
                    CASE WHEN f.image_id IS NULL THEN 0 ELSE 1 END,
                    i.source, i.size_bytes, i.mtime_ns, i.spoiled
             FROM images i LEFT JOIN favorites f ON f.image_id=i.id
             WHERE i.id=?1 AND i.missing=0 AND i.hidden=0",
            params![id],
            |row| {
                Ok(ImageCard {
                    id: row.get(0)?,
                    filename: row.get(1)?,
                    folder: row.get(2)?,
                    width: row.get(3)?,
                    height: row.get(4)?,
                    favorite: row.get::<_, i64>(5)? != 0,
                    source: row.get(6)?,
                    size_bytes: row.get(7)?,
                    mtime_ms: row.get::<_, i64>(8)? / 1_000_000,
                    spoiled: row.get::<_, i64>(9)? != 0,
                })
            },
        )
        .optional()?;
    Ok(card)
}

/// Resolve the on-disk source path, fingerprint and metadata state for an
/// image row. Callers generating thumbnails use this to skip
/// `metadata_state='error'` rows without enqueueing a guaranteed-failing job.
pub fn image_source_with_state(
    conn: &Connection,
    id: i64,
) -> Result<Option<(PathBuf, i64, i64, String)>, SearchError> {
    let row: Option<(String, String, i64, i64, String)> = conn
        .query_row(
            "SELECT r.path, i.rel_path, i.size_bytes, i.mtime_ns, i.metadata_state
             FROM images i JOIN roots r ON r.id=i.root_id WHERE i.id=?1 AND i.hidden=0",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    Ok(row.map(|(root, rel, size, mtime, state)| (path_to_abs(&root, &rel), size, mtime, state)))
}

/// Resolve the on-disk source path and fingerprint for an image row.
pub fn image_source(
    conn: &Connection,
    id: i64,
) -> Result<Option<(PathBuf, i64, i64)>, SearchError> {
    Ok(image_source_with_state(conn, id)?.map(|(path, size, mtime, _state)| (path, size, mtime)))
}

pub fn get_image_detail(conn: &Connection, id: i64) -> Result<Option<ImageDetail>, SearchError> {
    let row = conn
        .query_row(
            "SELECT i.id, i.root_id, r.path, i.rel_path, i.filename, i.folder, i.format,
                    i.size_bytes, i.mtime_ns, i.created_ns, i.indexed_at, i.width, i.height,
                    CASE WHEN f.image_id IS NULL THEN 0 ELSE 1 END, i.missing, i.metadata_state,
                    i.source, i.prompt, i.negative, i.model, i.model_hash, i.vae, i.sampler,
                    i.scheduler, i.steps, i.cfg_scale, i.seed_text, i.clip_skip, i.extra_json,
                    i.generator, i.generator_confidence, i.generator_evidence, i.spoiled
             FROM images i
             JOIN roots r ON r.id=i.root_id
             LEFT JOIN favorites f ON f.image_id=i.id
             WHERE i.id=?1 AND i.hidden=0",
            params![id],
            |r| {
                let root_path: String = r.get(2)?;
                let rel_path: String = r.get(3)?;
                let extra_json: Option<String> = r.get(28)?;
                let extras: Vec<MetaPair> = extra_json
                    .as_deref()
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or_default();
                let abs_path = path_to_abs(&root_path, &rel_path)
                    .to_string_lossy()
                    .to_string();
                let mtime_ns: i64 = r.get(8)?;
                let created_ns: Option<i64> = r.get(9)?;
                Ok(ImageDetail {
                    id: r.get(0)?,
                    root_id: r.get(1)?,
                    root_path,
                    rel_path,
                    abs_path,
                    filename: r.get(4)?,
                    folder: r.get(5)?,
                    format: r.get(6)?,
                    size_bytes: r.get(7)?,
                    mtime_ms: mtime_ns / 1_000_000,
                    created_ms: created_ns.map(|n| n / 1_000_000),
                    indexed_ms: r.get(10)?,
                    width: r.get(11)?,
                    height: r.get(12)?,
                    favorite: r.get::<_, i64>(13)? != 0,
                    spoiled: r.get::<_, i64>(32)? != 0,
                    missing: r.get::<_, i64>(14)? != 0,
                    metadata_state: r.get(15)?,
                    source: r.get(16)?,
                    prompt: r.get(17)?,
                    negative_prompt: r.get(18)?,
                    model: r.get(19)?,
                    model_hash: r.get(20)?,
                    vae: r.get(21)?,
                    sampler: r.get(22)?,
                    scheduler: r.get(23)?,
                    steps: r.get(24)?,
                    cfg_scale: r.get(25)?,
                    seed: r.get(26)?,
                    clip_skip: r.get(27)?,
                    generator: r.get(29)?,
                    generator_confidence: r.get(30)?,
                    generator_evidence: r.get(31)?,
                    extras,
                })
            },
        )
        .optional()?;
    Ok(row)
}

/// Return the raw text metadata blocks listed in the catalog for an image
/// without the expensive text payloads (used by the inspector).
pub fn raw_block_infos(conn: &Connection, id: i64) -> Result<Vec<RawBlockInfo>, SearchError> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT raw_blocks FROM images WHERE id=?1",
            params![id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default())
}

/// Re-read raw metadata from the original file on demand. Never stored in the
/// catalog; the viewer gets the complete embedded text and can copy it.
pub fn read_raw_metadata(conn: &Connection, id: i64) -> Result<RawMetadataResponse, SearchError> {
    let Some((abs, _size, _mtime)) = image_source(conn, id)? else {
        return Ok(RawMetadataResponse {
            blocks: Vec::new(),
            error: Some("Image not found in catalog".into()),
        });
    };
    if !abs.is_file() {
        return Ok(RawMetadataResponse {
            blocks: Vec::new(),
            error: Some("Original file is offline or missing".into()),
        });
    }
    match inspect_file(&abs) {
        Ok(info) => Ok(RawMetadataResponse {
            blocks: info.blocks,
            error: None,
        }),
        Err(e) => Ok(RawMetadataResponse {
            blocks: Vec::new(),
            error: Some(e),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{add_root, open_catalog};
    use crate::model::SearchRequest;
    use crate::search::search_images;

    fn write_png_with_parameters(path: &Path, key: &str, text: &str) {
        let file = fs::File::create(path).unwrap();
        let w = std::io::BufWriter::new(file);
        let mut enc = png::Encoder::new(w, 8, 8);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().unwrap();
        writer.write_image_data(&[128u8; 8 * 8 * 3]).unwrap();
        writer
            .write_chunk(
                png::chunk::ChunkType(*b"tEXt"),
                &[key.as_bytes(), b"\0", text.as_bytes()].concat(),
            )
            .unwrap();
        writer.finish().unwrap();
    }

    #[test]
    fn scan_extracts_metadata_and_reconciles_missing_and_moves() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("images");
        fs::create_dir_all(root.join("nested")).unwrap();
        let p1 = root.join("a.png");
        let p2 = root.join("nested").join("b.png");
        write_png_with_parameters(&p1, "parameters", "a red fox, snow\nNegative prompt: blurry\nSteps: 20, Sampler: Euler a, CFG scale: 7, Seed: 12345, Size: 8x8, Model: testModel");
        write_png_with_parameters(
            &p2,
            "prompt",
            r#"{"1":{"class_type":"CLIPTextEncode","inputs":{"text":"un gato dormido"}},"2":{"class_type":"KSampler","inputs":{"seed":9,"steps":25,"cfg":6,"sampler_name":"euler","scheduler":"normal","positive":["1",0],"negative":["1",0],"denoise":1,"model":["3",0]}},"3":{"class_type":"CheckpointLoaderSimple","inputs":{"ckpt_name":"base.safetensors"}}}"#,
        );
        // Unsupported files are ignored.
        fs::write(root.join("notes.txt"), b"ignore me").unwrap();
        fs::write(root.join("corrupt.png"), b"not a png").unwrap();

        let db = dir.path().join("catalog.sqlite");
        let mut conn = open_catalog(&db).unwrap();
        let root_id = add_root(&conn, &root.to_string_lossy()).unwrap();
        let mut ticks = 0;
        let out = scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| ticks += 1).unwrap();
        assert_eq!(out.files_seen, 3);
        assert_eq!(out.indexed, 3);
        assert_eq!(out.errors, 1);
        assert!(!out.duration_ms.is_nan());

        let total: i64 = conn
            .query_row("SELECT COUNT(*) FROM images WHERE missing=0", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(total, 3);
        let fox = search_images(
            &conn,
            &SearchRequest {
                query: "prompt:\"red fox\" steps:20 model:testmodel".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(fox.total, 1);
        let gato = search_images(
            &conn,
            &SearchRequest {
                query: "gato".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(gato.total, 1);
        let detail = get_image_detail(&conn, gato.items[0].id).unwrap().unwrap();
        assert_eq!(detail.source.as_deref(), Some("comfyui"));
        assert_eq!(detail.width, Some(8));
        assert!(detail.rel_path.contains("nested/b.png"));
        let raw = read_raw_metadata(&conn, gato.items[0].id).unwrap();
        assert!(raw.error.is_none());
        assert!(raw
            .blocks
            .iter()
            .any(|b| b.key == "prompt" && b.text.contains("KSampler")));

        // Second scan: everything unchanged and parsed again only if needed.
        let out2 = scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();
        assert_eq!(out2.indexed, 0);
        assert_eq!(out2.unchanged, 3);

        // Remove one file; rescan marks it missing but keeps its row.
        fs::remove_file(&p1).unwrap();
        let out3 = scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();
        assert_eq!(out3.missing_marked, 1);
        assert_eq!(
            search_images(
                &conn,
                &SearchRequest {
                    query: "red fox".into(),
                    ..Default::default()
                }
            )
            .unwrap()
            .total,
            0
        );
        let missing_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM images WHERE missing=1", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(missing_count, 1);
        // Restore it: row becomes visible again without a new row/id.
        write_png_with_parameters(&p1, "parameters", "a red fox, snow\nNegative prompt: blurry\nSteps: 20, Sampler: Euler a, CFG scale: 7, Seed: 12345, Size: 8x8, Model: testModel");
        scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();
        assert_eq!(
            search_images(
                &conn,
                &SearchRequest {
                    query: "red fox".into(),
                    ..Default::default()
                }
            )
            .unwrap()
            .total,
            1
        );
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM images", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 3);
    }
}
