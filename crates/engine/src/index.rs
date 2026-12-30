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
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const BATCH_SIZE: usize = 200;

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
pub fn scan_root(
    conn: &mut Connection,
    root_id: i64,
    root_path: &str,
    mut progress: impl FnMut(&ScanStatus),
) -> Result<ScanOutcome, SearchError> {
    let started = Instant::now();
    let root = PathBuf::from(root_path);
    let outcome = ScanOutcome::default();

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

    let mut stack: Vec<(PathBuf, String)> = vec![(root.clone(), String::new())];
    let mut batch: Vec<FoundFile> = Vec::with_capacity(BATCH_SIZE);
    let mut traversal_ok = true;
    let mut outcome = outcome;

    while let Some((dir, rel_dir)) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(it) => it,
            Err(_) => {
                traversal_ok = false;
                status.errors += 1;
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(e) => e,
                Err(_) => {
                    traversal_ok = false;
                    status.errors += 1;
                    continue;
                }
            };
            let ft = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => {
                    traversal_ok = false;
                    status.errors += 1;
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
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(_) => {
                    traversal_ok = false;
                    status.errors += 1;
                    continue;
                }
            };
            let mtime_ns = meta.modified().map(system_time_ns).unwrap_or(0);
            let created_ns = meta.created().ok().map(system_time_ns);
            let rel = if rel_dir.is_empty() {
                name_str.clone()
            } else {
                format!("{rel_dir}/{name_str}")
            };
            batch.push(FoundFile {
                abs: entry.path(),
                rel,
                filename: name_str.clone(),
                folder: rel_dir.clone(),
                ext,
                size: meta.len().min(i64::MAX as u64) as i64,
                mtime_ns,
                created_ns,
            });
            status.files_seen += 1;

            if batch.len() >= BATCH_SIZE {
                let stats = process_batch(conn, root_id, &mut batch, &mut status)?;
                outcome.indexed += stats.indexed;
                outcome.unchanged += stats.unchanged;
                outcome.errors += stats.errors;
                progress(&status);
            }
        }
    }

    if !batch.is_empty() {
        let stats = process_batch(conn, root_id, &mut batch, &mut status)?;
        outcome.indexed += stats.indexed;
        outcome.unchanged += stats.unchanged;
        outcome.errors += stats.errors;
    }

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

fn process_batch(
    conn: &mut Connection,
    root_id: i64,
    batch: &mut Vec<FoundFile>,
    status: &mut ScanStatus,
) -> Result<BatchStats, SearchError> {
    let mut stats = BatchStats::default();
    let tx = conn.transaction()?;
    {
        let mut seen_stmt = tx.prepare("INSERT OR IGNORE INTO scan_seen(id) VALUES (?1)")?;
        for file in batch.iter() {
            let existing: Option<(i64, i64, i64, i64, i64)> = tx
                .query_row(
                    "SELECT id, size_bytes, mtime_ns, parser_version, missing
                     FROM images WHERE root_id=?1 AND rel_path=?2",
                    params![root_id, &file.rel],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
                )
                .optional()?;
            if let Some((id, size, mtime, pver, missing)) = existing {
                if size == file.size && mtime == file.mtime_ns && pver == PARSER_VERSION as i64 {
                    if missing != 0 {
                        tx.execute("UPDATE images SET missing=0 WHERE id=?1", params![id])?;
                    }
                    seen_stmt.execute(params![id])?;
                    stats.unchanged += 1;
                    continue;
                }
            }
            let indexed = index_one(&tx, root_id, file)?;
            seen_stmt.execute(params![indexed.0])?;
            stats.indexed += 1;
            if indexed.1 {
                stats.errors += 1;
            }
        }
    }
    tx.commit()?;
    batch.clear();
    status.indexed += stats.indexed;
    status.unchanged += stats.unchanged;
    status.errors += stats.errors;
    Ok(stats)
}

/// Returns (image id, had a container/parse error).
fn index_one(
    conn: &Connection,
    root_id: i64,
    file: &FoundFile,
) -> Result<(i64, bool), SearchError> {
    let inspected = inspect_file(&file.abs);
    let now = now_ms();
    let (format, width, height, blocks, raw_blocks_json, had_error) = match inspected {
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
                false,
            )
        }
        Err(_) => (
            format_from_ext(&file.ext),
            None,
            None,
            Vec::new(),
            "[]".into(),
            true,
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

    let id: i64 = conn.query_row(
        "INSERT INTO images(
            root_id, rel_path, filename, folder, ext, format, size_bytes, mtime_ns, created_ns,
            width, height, source, metadata_state, parser_version, indexed_at, missing, raw_blocks,
            prompt, negative, model, model_hash, vae, sampler, scheduler, steps, cfg_scale,
            seed_text, seed_num, clip_skip, extra, extra_json,
            generator, generator_confidence, generator_evidence)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, 0, ?16,
                 ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33)
         ON CONFLICT(root_id, rel_path) DO UPDATE SET
            filename=excluded.filename, folder=excluded.folder, ext=excluded.ext, format=excluded.format,
            size_bytes=excluded.size_bytes, mtime_ns=excluded.mtime_ns, created_ns=excluded.created_ns,
            width=excluded.width, height=excluded.height, source=excluded.source,
            metadata_state=excluded.metadata_state, parser_version=excluded.parser_version,
            indexed_at=excluded.indexed_at, missing=0, raw_blocks=excluded.raw_blocks,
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
            file.rel,
            file.filename,
            file.folder,
            file.ext,
            format,
            file.size,
            file.mtime_ns,
            file.created_ns,
            width,
            height,
            metadata.source,
            metadata_state,
            PARSER_VERSION as i64,
            now,
            raw_blocks_json,
            metadata.prompt,
            metadata.negative_prompt,
            metadata.model,
            metadata.model_hash,
            metadata.vae,
            metadata.sampler,
            metadata.scheduler,
            metadata.steps,
            metadata.cfg_scale,
            seed_text,
            seed_num,
            metadata.clip_skip,
            extra,
            extra_json,
            classification.generator.as_str(),
            classification.confidence.as_str(),
            classification.evidence,
        ],
        |r| r.get(0),
    )?;
    Ok((id, had_error))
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
         WHERE i.missing=0 AND i.metadata_state!='error'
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
                    i.source, i.size_bytes, i.mtime_ns
             FROM images i LEFT JOIN favorites f ON f.image_id=i.id
             WHERE i.id=?1 AND i.missing=0",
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
             FROM images i JOIN roots r ON r.id=i.root_id WHERE i.id=?1",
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
                    i.generator, i.generator_confidence, i.generator_evidence
             FROM images i
             JOIN roots r ON r.id=i.root_id
             LEFT JOIN favorites f ON f.image_id=i.id
             WHERE i.id=?1",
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
