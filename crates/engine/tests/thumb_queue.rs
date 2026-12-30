//! M1-11/M1-12: error-row skipping, transient failure backoff, manual/fingerprint
//! retry, and startup background queue resume.

use meirai_lens_engine::db::{add_root, open_catalog, total_images};
use meirai_lens_engine::index::{enqueue_background_thumbs, image_source_with_state, scan_root};
use meirai_lens_engine::model::{SearchRequest, THUMB_SPEC};
use meirai_lens_engine::search::search_images;
use meirai_lens_engine::thumbs::{cache_abs_path, EnqueueOutcome, ThumbRetryPolicy, ThumbService};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

fn write_png(path: &Path, w: u32, h: u32, shade: u8) {
    let file = fs::File::create(path).unwrap();
    let wtr = std::io::BufWriter::new(file);
    let mut enc = png::Encoder::new(wtr, w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    let data = vec![shade; (w * h * 3) as usize];
    writer.write_image_data(&data).unwrap();
    writer.finish().unwrap();
}

fn write_png_with_parameters(path: &Path, w: u32, h: u32, text: &str) {
    let file = fs::File::create(path).unwrap();
    let wtr = std::io::BufWriter::new(file);
    let mut enc = png::Encoder::new(wtr, w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    let data = vec![120u8; (w * h * 3) as usize];
    writer.write_image_data(&data).unwrap();
    let payload = [b"parameters".as_slice(), b"\0", text.as_bytes()].concat();
    writer
        .write_chunk(png::chunk::ChunkType(*b"tEXt"), &payload)
        .unwrap();
    writer.finish().unwrap();
}

/// Valid PNG container metadata (IHDR + IEND) accepted by the header reader,
/// but with no IDAT chunk, so container metadata parsing succeeds while the
/// pixel decoder fails. Used to exercise transient thumbnail failures.
fn write_header_only_png(path: &Path, w: u32, h: u32) {
    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut c = (data.len() as u32).to_be_bytes().to_vec();
        c.extend_from_slice(kind);
        c.extend_from_slice(data);
        c.extend_from_slice(&[0u8; 4]);
        c
    }
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.extend(chunk(b"IHDR", &ihdr));
    bytes.extend(chunk(b"IEND", &[]));
    fs::write(path, bytes).unwrap();
}

fn wait_until(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    cond()
}

fn thumb_path(cache: &Path, id: i64, size: i64, mtime: i64) -> std::path::PathBuf {
    cache_abs_path(cache, id, size, mtime, THUMB_SPEC)
}

#[derive(Clone)]
struct RowInfo {
    id: i64,
    abs: std::path::PathBuf,
    size: i64,
    mtime: i64,
}

fn rows_for_root(conn: &rusqlite::Connection, root: &Path) -> Vec<RowInfo> {
    let mut stmt = conn
        .prepare(
            "SELECT i.id, i.rel_path, i.size_bytes, i.mtime_ns
             FROM images i ORDER BY i.id",
        )
        .unwrap();
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })
        .unwrap();
    rows.map(|r| {
        let (id, rel, size, mtime) = r.unwrap();
        RowInfo {
            id,
            abs: root.join(rel),
            size,
            mtime,
        }
    })
    .collect()
}

fn counted_cache_files(cache: &Path, rows: &[RowInfo]) -> usize {
    rows.iter()
        .filter(|r| thumb_path(cache, r.id, r.size, r.mtime).is_file())
        .count()
}

// ---------------------------------------------------------------------------
// M1-11: error rows
// ---------------------------------------------------------------------------

#[test]
fn error_rows_are_not_enqueued_on_restart_and_recover_after_file_change() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("images");
    fs::create_dir_all(&root).unwrap();
    let good = root.join("good.png");
    write_png_with_parameters(
        &good,
        64,
        64,
        "a red fox\nNegative prompt: blurry\nSteps: 20, Sampler: Euler a, CFG scale: 7, Seed: 1, Size: 64x64",
    );
    let bad = root.join("bad.png");
    fs::write(
        &bad,
        b"this is not a valid png container at all, just corrupt bytes",
    )
    .unwrap();

    let db = dir.path().join("catalog.sqlite");
    let mut conn = open_catalog(&db).unwrap();
    let root_id = add_root(&conn, &root.to_string_lossy()).unwrap();
    let out = scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();
    assert_eq!(out.files_seen, 2);
    assert_eq!(out.indexed, 2);
    assert_eq!(out.errors, 1);

    // The error row stays in the catalog and in search results (UI-visible).
    assert_eq!(total_images(&conn).unwrap(), 2);
    let listed = search_images(
        &conn,
        &SearchRequest {
            query: String::new(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(listed.total, 2);
    assert!(listed.items.iter().any(|c| c.filename == "bad.png"));
    assert!(listed.items.iter().any(|c| c.filename == "good.png"));

    let bad_id: i64 = conn
        .query_row("SELECT id FROM images WHERE filename='bad.png'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let state: String = conn
        .query_row(
            "SELECT metadata_state FROM images WHERE id=?1",
            rusqlite::params![bad_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(state, "error");
    let (_, _, _, helper_state) = image_source_with_state(&conn, bad_id)
        .unwrap()
        .expect("row exists");
    assert_eq!(helper_state, "error");
    assert!(
        helper_state == "error",
        "Tauri ensure_thumbnail/ensure_preview skip this state before enqueueing"
    );

    let cache = dir.path().join("cache");
    let tuples = vec![(root_id, root.to_string_lossy().to_string())];
    let rows = rows_for_root(&conn, &root);
    let bad_row = rows.iter().find(|r| r.abs == bad).unwrap();
    let good_row = rows.iter().find(|r| r.abs == good).unwrap();

    let thumbs = ThumbService::new(cache.clone(), 2);
    let queued = enqueue_background_thumbs(&conn, &tuples, &cache, &[true], &thumbs).unwrap();
    assert_eq!(queued, 1, "only the valid image should be queued");
    assert!(thumbs.wait_idle(Duration::from_secs(10)));
    let (pending, completed, failed) = thumbs.stats();
    assert_eq!((pending, completed, failed), (0, 1, 0));
    assert!(thumb_path(&cache, good_row.id, good_row.size, good_row.mtime).is_file());
    assert!(
        !thumb_path(&cache, bad_row.id, bad_row.size, bad_row.mtime).exists(),
        "no thumbnail job/cache file for an error row"
    );
    drop(thumbs);

    // Simulated restart: a fresh service sees the same catalog/cache. The
    // corrupt error row must produce zero repeated failed thumbnail jobs.
    let thumbs = ThumbService::new(cache.clone(), 2);
    let queued = enqueue_background_thumbs(&conn, &tuples, &cache, &[true], &thumbs).unwrap();
    assert_eq!(queued, 0, "cache hit and error row should both be skipped");
    assert!(thumbs.wait_idle(Duration::from_secs(5)));
    let (pending, completed, failed) = thumbs.stats();
    assert_eq!((pending, completed, failed), (0, 0, 0));

    // Fix the corrupt file: the fingerprint changes (and metadata becomes
    // valid), the scan re-indexes the same row, and the thumbnail retries.
    write_png_with_parameters(
        &bad,
        64,
        64,
        "fixed image\nNegative prompt: blurry\nSteps: 20, Sampler: Euler a, CFG scale: 7, Seed: 2, Size: 64x64",
    );
    let out = scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();
    assert_eq!(out.indexed, 1);
    assert_eq!(out.errors, 0);
    let fixed_row = rows_for_root(&conn, &root)
        .into_iter()
        .find(|r| r.id == bad_id)
        .unwrap();
    let fixed_state: String = conn
        .query_row(
            "SELECT metadata_state FROM images WHERE id=?1",
            rusqlite::params![bad_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_ne!(fixed_state, "error");
    assert!(
        fixed_row.size != bad_row.size || fixed_row.mtime != bad_row.mtime,
        "file fingerprint must change"
    );

    let queued = enqueue_background_thumbs(&conn, &tuples, &cache, &[true], &thumbs).unwrap();
    assert_eq!(queued, 1, "the fixed row gets a fresh thumbnail job");
    assert!(thumbs.wait_idle(Duration::from_secs(10)));
    let (pending, completed, failed) = thumbs.stats();
    assert_eq!((pending, completed, failed), (0, 1, 0));
    let fixed_thumb = thumb_path(&cache, fixed_row.id, fixed_row.size, fixed_row.mtime);
    assert!(fixed_thumb.is_file());
    assert_eq!(total_images(&conn).unwrap(), 2);
}

// ---------------------------------------------------------------------------
// M1-11: transient failure backoff, fingerprint change, manual retry
// ---------------------------------------------------------------------------

#[test]
fn transient_failures_back_off_and_retry_on_fingerprint_change_or_manual_retry() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("images");
    fs::create_dir_all(&root).unwrap();
    let src = root.join("header-only.png");
    write_header_only_png(&src, 64, 64);

    let db = dir.path().join("catalog.sqlite");
    let mut conn = open_catalog(&db).unwrap();
    let root_id = add_root(&conn, &root.to_string_lossy()).unwrap();
    let out = scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();
    assert_eq!(out.indexed, 1);
    assert_eq!(
        out.errors, 0,
        "container header parses; pixel decode is what fails"
    );
    let id: i64 = conn
        .query_row(
            "SELECT id FROM images WHERE filename='header-only.png'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let state: String = conn
        .query_row(
            "SELECT metadata_state FROM images WHERE id=?1",
            rusqlite::params![id],
            |r| r.get(0),
        )
        .unwrap();
    assert_ne!(
        state, "error",
        "this is a non-error row with a transient decode failure"
    );

    let cache = dir.path().join("cache");
    let tuples = vec![(root_id, root.to_string_lossy().to_string())];
    let policy = ThumbRetryPolicy {
        base_delay: Duration::from_millis(90),
        max_delay: Duration::from_millis(400),
    };
    let thumbs = ThumbService::with_retry_policy(cache.clone(), 1, policy);
    let queued = enqueue_background_thumbs(&conn, &tuples, &cache, &[true], &thumbs).unwrap();
    assert_eq!(queued, 1);
    assert!(thumbs.wait_idle(Duration::from_secs(10)));
    let (pending, completed, failed) = thumbs.stats();
    assert_eq!((pending, completed, failed), (0, 0, 1));

    // Immediate retry (rescan/startup queue rebuild) is suppressed by backoff.
    let queued = enqueue_background_thumbs(&conn, &tuples, &cache, &[true], &thumbs).unwrap();
    assert_eq!(
        queued, 0,
        "backoff must suppress immediate background retries"
    );
    assert!(thumbs.wait_idle(Duration::from_secs(5)));
    let (pending, completed, failed) = thumbs.stats();
    assert_eq!((pending, completed, failed), (0, 0, 1));

    // Fix the file and rescan: the new fingerprint is enqueued immediately,
    // even though the old fingerprint's backoff window has not expired.
    write_png_with_parameters(
        &src,
        64,
        64,
        "fixed\nNegative prompt: blurry\nSteps: 20, Sampler: Euler a, CFG scale: 7, Seed: 3, Size: 64x64",
    );
    let out = scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();
    assert_eq!(out.indexed, 1);
    let fixed = rows_for_root(&conn, &root).into_iter().next().unwrap();
    let queued = enqueue_background_thumbs(&conn, &tuples, &cache, &[true], &thumbs).unwrap();
    assert_eq!(queued, 1, "fingerprint change bypasses the old backoff");
    assert!(thumbs.wait_idle(Duration::from_secs(10)));
    let (pending, completed, failed) = thumbs.stats();
    assert_eq!((pending, completed, failed), (0, 1, 1));
    assert!(thumb_path(&cache, fixed.id, fixed.size, fixed.mtime).is_file());
    drop(thumbs);
}

#[test]
fn backoff_expires_and_manual_retry_bypasses_it() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");

    // 1. Backoff expiry: a missing source fails, immediate background retry is
    // skipped, then after the short test backoff the job is attempted again.
    let missing = dir.path().join("missing.png");
    let short_policy = ThumbRetryPolicy {
        base_delay: Duration::from_millis(50),
        max_delay: Duration::from_millis(100),
    };
    let svc = ThumbService::with_retry_policy(cache.clone(), 1, short_policy);
    assert_eq!(
        svc.enqueue_background(1, &missing, 10, 100).unwrap(),
        EnqueueOutcome::Queued
    );
    assert!(svc.wait_idle(Duration::from_secs(5)));
    assert_eq!(svc.stats(), (0, 0, 1));
    assert_eq!(
        svc.enqueue_background(1, &missing, 10, 100).unwrap(),
        EnqueueOutcome::Backoff
    );
    std::thread::sleep(Duration::from_millis(70));
    assert_eq!(
        svc.enqueue_background(1, &missing, 10, 100).unwrap(),
        EnqueueOutcome::Queued
    );
    assert!(svc.wait_idle(Duration::from_secs(5)));
    let (pending, completed, failed) = svc.stats();
    assert_eq!((pending, completed, failed), (0, 0, 2));
    // Duplicate enqueue is deduped.
    assert_eq!(
        svc.enqueue_background(1, &missing, 10, 100).unwrap(),
        EnqueueOutcome::Backoff
    );
    drop(svc);

    // 2. Manual retry: a long backoff blocks viewport ensure_thumbnail, but
    // ThumbService::retry_thumbnail clears it and succeeds once the source is
    // readable again (even with the same fingerprint).
    let later = dir.path().join("later.png");
    let long_policy = ThumbRetryPolicy {
        base_delay: Duration::from_secs(60),
        max_delay: Duration::from_secs(60),
    };
    let svc = ThumbService::with_retry_policy(cache.clone(), 1, long_policy);
    assert_eq!(
        svc.enqueue_background(2, &later, 20, 200).unwrap(),
        EnqueueOutcome::Queued
    );
    assert!(svc.wait_idle(Duration::from_secs(5)));
    assert_eq!(svc.stats(), (0, 0, 1));
    write_png(&later, 32, 32, 200);
    let err = svc.ensure_thumbnail(2, &later, 20, 200).unwrap_err();
    assert!(err.contains("backoff"), "unexpected error: {err}");
    assert_eq!(
        svc.stats(),
        (0, 0, 1),
        "viewport hit during backoff enqueues nothing"
    );
    // Explicit manual retries clear the failure/backoff and succeed immediately.
    let preview = svc.retry_preview(2, &later, 20, 200).unwrap();
    assert!(preview.is_file());
    assert_eq!(svc.stats(), (0, 1, 1));
    let thumb = svc.retry_thumbnail(2, &later, 20, 200).unwrap();
    assert!(thumb.is_file());
    assert_eq!(svc.stats(), (0, 2, 1));
    // Backoff is cleared: a normal viewport request is now a cache hit.
    assert_eq!(svc.ensure_thumbnail(2, &later, 20, 200).unwrap(), thumb);
    assert_eq!(svc.stats(), (0, 2, 1));

    // Manual Rescan clears all transient backoff records.
    let rescan_src = dir.path().join("rescan.png");
    assert_eq!(
        svc.enqueue_background(3, &rescan_src, 30, 300).unwrap(),
        EnqueueOutcome::Queued
    );
    assert!(svc.wait_idle(Duration::from_secs(5)));
    assert_eq!(svc.stats(), (0, 2, 2));
    write_png(&rescan_src, 24, 24, 50);
    assert!(svc
        .ensure_thumbnail(3, &rescan_src, 30, 300)
        .unwrap_err()
        .contains("backoff"));
    svc.clear_retry_backoff();
    assert!(svc
        .ensure_thumbnail(3, &rescan_src, 30, 300)
        .unwrap()
        .is_file());
    assert_eq!(svc.stats(), (0, 3, 2));
}

// ---------------------------------------------------------------------------
// M1-12: startup queue resume, cache hits, dedupe, promotion
// ---------------------------------------------------------------------------

#[test]
fn startup_resume_skips_offline_rows_and_cache_hits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("images");
    fs::create_dir_all(&root).unwrap();
    for i in 0..3 {
        write_png(&root.join(format!("img{i}.png")), 320, 240, 40 + i * 30);
    }
    let db = dir.path().join("catalog.sqlite");
    let mut conn = open_catalog(&db).unwrap();
    let root_id = add_root(&conn, &root.to_string_lossy()).unwrap();
    scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();
    let rows = rows_for_root(&conn, &root);
    assert_eq!(rows.len(), 3);

    let cache = dir.path().join("cache");
    // Pre-existing cache file for one row (cache hit must not be re-enqueued).
    let cached = &rows[0];
    let cached_dst = thumb_path(&cache, cached.id, cached.size, cached.mtime);
    fs::create_dir_all(cached_dst.parent().unwrap()).unwrap();
    fs::write(&cached_dst, b"already-cached").unwrap();

    let tuples = vec![(root_id, root.to_string_lossy().to_string())];
    let thumbs = ThumbService::new(cache.clone(), 2);
    let queued = enqueue_background_thumbs(&conn, &tuples, &cache, &[false], &thumbs).unwrap();
    assert_eq!(queued, 0, "offline roots are not queued");
    assert!(thumbs.wait_idle(Duration::from_secs(5)));
    assert_eq!(thumbs.stats(), (0, 0, 0));

    let queued = enqueue_background_thumbs(&conn, &tuples, &cache, &[true], &thumbs).unwrap();
    assert_eq!(queued, 2, "online uncached rows only; cache hit skipped");
    assert!(thumbs.wait_idle(Duration::from_secs(10)));
    assert_eq!(thumbs.stats(), (0, 2, 0));
    assert_eq!(counted_cache_files(&cache, &rows), 3);
    assert_eq!(fs::read(&cached_dst).unwrap(), b"already-cached");
    assert_eq!(
        enqueue_background_thumbs(&conn, &tuples, &cache, &[true], &thumbs).unwrap(),
        0,
        "cache hits are not re-enqueued"
    );
    assert!(thumbs.wait_idle(Duration::from_secs(5)));
    assert_eq!(thumbs.stats(), (0, 2, 0));
}

#[test]
fn startup_resume_after_mid_fill_restart_continues_without_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("images");
    fs::create_dir_all(&root).unwrap();
    const N: usize = 16;
    for i in 0..N {
        // Large enough that a single worker does not finish all 16 before the
        // test observes a partial fill and shuts the first service down.
        write_png(
            &root.join(format!("img{i:02}.png")),
            2000,
            1500,
            30 + (i as u8) * 10,
        );
    }
    let db = dir.path().join("catalog.sqlite");
    let mut conn = open_catalog(&db).unwrap();
    let root_id = add_root(&conn, &root.to_string_lossy()).unwrap();
    scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();
    let rows = rows_for_root(&conn, &root);
    assert_eq!(rows.len(), N);
    let tuples = vec![(root_id, root.to_string_lossy().to_string())];
    let cache = dir.path().join("cache");

    // Session 1: single worker fills part of the cache, then the app closes.
    let svc = ThumbService::new(cache.clone(), 1);
    assert_eq!(
        enqueue_background_thumbs(&conn, &tuples, &cache, &[true], &svc).unwrap(),
        N
    );
    assert!(
        wait_until(Duration::from_secs(20), || {
            (2..N).contains(&counted_cache_files(&cache, &rows))
        }),
        "expected a partial cache fill before shutdown"
    );
    svc.shutdown();
    assert!(
        svc.wait_idle(Duration::from_secs(10)),
        "in-flight job should finish and leave pending=0 after shutdown"
    );
    drop(svc);
    let done_before = counted_cache_files(&cache, &rows);
    assert!(
        (2..N).contains(&done_before),
        "done before resume: {done_before}"
    );

    // Session 2 (reopen): resume from online rows lacking cache files. Only
    // the remaining rows are queued; nothing already cached is re-enqueued.
    let svc2 = ThumbService::new(cache.clone(), 2);
    let queued = enqueue_background_thumbs(&conn, &tuples, &cache, &[true], &svc2).unwrap();
    assert_eq!(queued, N - done_before);
    // A second startup/scan queue rebuild while jobs are queued adds nothing.
    assert_eq!(
        enqueue_background_thumbs(&conn, &tuples, &cache, &[true], &svc2).unwrap(),
        0
    );
    assert!(svc2.wait_idle(Duration::from_secs(30)));
    let (pending, completed, failed) = svc2.stats();
    assert_eq!(
        (pending, completed, failed),
        (0, (N - done_before) as u64, 0)
    );
    assert_eq!(counted_cache_files(&cache, &rows), N);
    // Once full, another rebuild queues zero jobs and keeps stats stable.
    assert_eq!(
        enqueue_background_thumbs(&conn, &tuples, &cache, &[true], &svc2).unwrap(),
        0
    );
    assert!(svc2.wait_idle(Duration::from_secs(5)));
    assert_eq!(svc2.stats(), (0, (N - done_before) as u64, 0));
}

#[test]
fn viewport_ensure_thumbnail_promotes_a_queued_low_priority_job() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let svc = std::sync::Arc::new(ThumbService::new(cache.clone(), 1));

    // First low-priority job is large so the worker is still busy when the
    // visible request arrives; the rest are small queued jobs.
    let slow = dir.path().join("slow.png");
    write_png(&slow, 3200, 2400, 10);
    let mut items = vec![(0i64, slow, 10i64, 100i64)];
    for i in 1..=10 {
        let p = dir.path().join(format!("small{i}.png"));
        write_png(&p, 1500, 1000, 20 + i as u8);
        items.push((i, p, 10, 100));
    }
    for (id, path, size, mtime) in &items {
        assert_eq!(
            svc.enqueue_background(*id, path, *size, *mtime).unwrap(),
            EnqueueOutcome::Queued
        );
    }
    // Viewport asks for the last queued job: it must be promoted, deduplicated
    // (not added as an extra job) and returned as soon as a worker frees up.
    let (last_id, last_path, last_size, last_mtime) = items.last().unwrap().clone();
    let started = Instant::now();
    let promoted = svc
        .ensure_thumbnail(last_id, &last_path, last_size, last_mtime)
        .unwrap();
    assert!(promoted.is_file());
    // Only the initially in-flight low job (or none, if the worker had not yet
    // started) may have been rendered ahead of the promoted request. None of
    // the other queued low-priority jobs (ids 1..=9) should be done yet.
    let lows_done = items[1..10]
        .iter()
        .filter(|(id, _path, size, mtime)| thumb_path(&cache, *id, *size, *mtime).is_file())
        .count();
    assert_eq!(
        lows_done,
        0,
        "visible request should jump ahead of queued low-priority jobs (elapsed {:?})",
        started.elapsed()
    );
    assert!(svc.wait_idle(Duration::from_secs(30)));
    let (pending, completed, failed) = svc.stats();
    assert_eq!((pending, failed), (0, 0));
    assert_eq!(
        completed,
        items.len() as u64,
        "each job completes exactly once"
    );
    for (id, _path, size, mtime) in &items {
        assert!(thumb_path(&cache, *id, *size, *mtime).is_file());
    }
}

#[test]
fn ensure_thumbnail_cache_hit_returns_without_enqueueing() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let src = dir.path().join("img.png");
    write_png(&src, 64, 64, 90);
    let svc = ThumbService::new(cache.clone(), 1);
    let dst = thumb_path(&cache, 7, 10, 100);
    fs::create_dir_all(dst.parent().unwrap()).unwrap();
    fs::write(&dst, b"cached").unwrap();
    assert_eq!(svc.ensure_thumbnail(7, &src, 10, 100).unwrap(), dst);
    assert_eq!(svc.stats(), (0, 0, 0), "cache hit does not enqueue a job");
}
