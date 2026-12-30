//! M1-07 bounded parallel scan and M1-08 low-priority parser backfill.

use meirai_lens_engine::db::{add_root, open_catalog};
use meirai_lens_engine::index::{
    backfill_stale_metadata, scan_root, scan_root_with_options, BackfillAction, BackfillOptions,
    BackfillOutcome, ScanOptions,
};
use meirai_lens_engine::metadata::PARSER_VERSION;
use meirai_lens_engine::model::{PREVIEW_SPEC, THUMB_SPEC};
use meirai_lens_engine::thumbs::cache_abs_path;
use std::fs;
use std::path::Path;

fn write_png(path: &Path, parameters: Option<&str>) {
    let file = fs::File::create(path).unwrap();
    let w = std::io::BufWriter::new(file);
    let mut enc = png::Encoder::new(w, 4, 4);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    writer.write_image_data(&[90u8; 4 * 4 * 3]).unwrap();
    if let Some(text) = parameters {
        let payload = [b"parameters".as_slice(), b"\0", text.as_bytes()].concat();
        writer
            .write_chunk(png::chunk::ChunkType(*b"tEXt"), &payload)
            .unwrap();
    }
    writer.finish().unwrap();
}

type RowSnapshot = (i64, String, i64, i64, String, String, String);

fn rows(conn: &rusqlite::Connection) -> Vec<RowSnapshot> {
    let mut stmt = conn
        .prepare(
            "SELECT id, rel_path, size_bytes, mtime_ns, metadata_state, generator, generator_confidence
             FROM images ORDER BY id",
        )
        .unwrap();
    let mapped = stmt
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .unwrap();
    mapped.map(|r| r.unwrap()).collect()
}

#[test]
fn parallel_scan_preserves_order_fingerprints_and_missing_reconciliation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("images");
    fs::create_dir_all(root.join("nested/deeper")).unwrap();
    // More than one 200-file batch to exercise multi-batch ordered stitching.
    for i in 0..205 {
        let sub = if i % 17 == 0 {
            root.join("nested/deeper")
        } else if i % 5 == 0 {
            root.join("nested")
        } else {
            root.clone()
        };
        write_png(&sub.join(format!("img_{i:03}.png")), None);
    }
    // Corrupt file must still be indexed as an error row, in enumeration order.
    fs::write(root.join("zz_corrupt.png"), b"not a png at all").unwrap();

    let mut baseline_rows: Option<Vec<RowSnapshot>> = None;
    for workers in [1usize, 2, 4, 6, 8] {
        let db = dir.path().join(format!("catalog-{workers}.sqlite"));
        let mut conn = open_catalog(&db).unwrap();
        let root_id = add_root(&conn, &root.to_string_lossy()).unwrap();
        let out = scan_root_with_options(
            &mut conn,
            root_id,
            &root.to_string_lossy(),
            ScanOptions::with_workers(workers),
            |_| {},
        )
        .unwrap();
        assert_eq!(out.files_seen, 206, "workers={workers}");
        assert_eq!(out.indexed, 206, "workers={workers}");
        assert_eq!(out.unchanged, 0, "workers={workers}");
        assert_eq!(out.errors, 1, "workers={workers}");
        assert_eq!(out.missing_marked, 0, "workers={workers}");
        let current = rows(&conn);
        assert_eq!(current.len(), 206);
        assert_eq!(
            current.iter().filter(|r| r.4 == "error").count(),
            1,
            "corrupt file becomes an error row (workers={workers})"
        );
        if let Some(baseline) = &baseline_rows {
            assert_eq!(
                &current, baseline,
                "worker count {workers} changed IDs/order/fingerprints"
            );
        } else {
            baseline_rows = Some(current);
        }

        // Second scan: unchanged fingerprints skip header reads and stay stable.
        let out2 = scan_root_with_options(
            &mut conn,
            root_id,
            &root.to_string_lossy(),
            ScanOptions::with_workers(workers),
            |_| {},
        )
        .unwrap();
        assert_eq!(out2.indexed, 0, "workers={workers}");
        assert_eq!(out2.unchanged, 206, "workers={workers}");
        assert_eq!(out2.errors, 0, "workers={workers}");
    }

    // Missing-file reconciliation across batches: remove one valid file and
    // the corrupt file, rescan, then restore the valid one.
    let db = dir.path().join("catalog-missing.sqlite");
    let mut conn = open_catalog(&db).unwrap();
    let root_id = add_root(&conn, &root.to_string_lossy()).unwrap();
    let out = scan_root_with_options(
        &mut conn,
        root_id,
        &root.to_string_lossy(),
        ScanOptions::with_workers(4),
        |_| {},
    )
    .unwrap();
    assert_eq!(out.indexed, 206);
    let before = rows(&conn);
    let restored_row_id = before
        .iter()
        .find(|r| r.1 == "img_001.png")
        .map(|r| r.0)
        .unwrap();
    let removed = root.join("img_001.png");
    fs::remove_file(&removed).unwrap();
    fs::remove_file(root.join("zz_corrupt.png")).unwrap();
    let out3 = scan_root_with_options(
        &mut conn,
        root_id,
        &root.to_string_lossy(),
        ScanOptions::with_workers(4),
        |_| {},
    )
    .unwrap();
    assert_eq!(out3.indexed, 0);
    assert_eq!(out3.unchanged, 204);
    assert_eq!(out3.missing_marked, 2);
    let missing: i64 = conn
        .query_row("SELECT COUNT(*) FROM images WHERE missing=1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(missing, 2);
    // Restore the file: it becomes visible again with the same row ID.
    write_png(&removed, None);
    let out4 = scan_root_with_options(
        &mut conn,
        root_id,
        &root.to_string_lossy(),
        ScanOptions::with_workers(4),
        |_| {},
    )
    .unwrap();
    assert_eq!(out4.missing_marked, 0);
    let visible: i64 = conn
        .query_row("SELECT COUNT(*) FROM images WHERE missing=0", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(visible, 205);
    let restored_id: i64 = conn
        .query_row(
            "SELECT id FROM images WHERE rel_path='img_001.png'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(restored_id, restored_row_id);
}

#[test]
fn stale_parser_backfill_resumes_and_never_touches_thumbnail_cache() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("images");
    fs::create_dir_all(&root).unwrap();
    for i in 0..5 {
        write_png(
            &root.join(format!("img{i}.png")),
            Some(&format!(
                "prompt {i}\nNegative prompt: blurry\nSteps: 20, Sampler: Euler a, CFG scale: 7, Seed: {i}, Size: 4x4"
            )),
        );
    }
    let db = dir.path().join("catalog.sqlite");
    let roots = vec![(1i64, root.to_string_lossy().to_string())];
    let cache = dir.path().join("cache");
    let mut cache_records: Vec<(std::path::PathBuf, Vec<u8>)> = Vec::new();

    {
        let mut conn = open_catalog(&db).unwrap();
        let root_id = add_root(&conn, &root.to_string_lossy()).unwrap();
        assert_eq!(root_id, 1);
        let out = scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();
        assert_eq!(out.indexed, 5);
        let current = rows(&conn);
        assert_eq!(current.len(), 5);
        assert!(current.iter().all(
            |r| (r.4.as_str(), r.5.as_str(), r.6.as_str()) == ("ok", "automatic1111", "strong")
        ));
        // Favorite + cache files keyed by (id, size, mtime, spec).
        conn.execute(
            "INSERT INTO favorites(image_id, favorited_at) VALUES (2, 12345)",
            [],
        )
        .unwrap();
        for r in &current {
            for spec in [THUMB_SPEC, PREVIEW_SPEC] {
                let path = cache_abs_path(&cache, r.0, r.2, r.3, spec);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                let bytes = format!("cached-{spec}-{}", r.0).into_bytes();
                fs::write(&path, &bytes).unwrap();
                cache_records.push((path, bytes));
            }
        }
        // Simulate an older parser version + stale generator/prompt columns.
        conn.execute(
            "UPDATE images SET parser_version=1, generator='unknown',
                    generator_confidence='none', generator_evidence='', prompt='stale'
             WHERE 1=1",
            [],
        )
        .unwrap();
    }
    assert_eq!(cache_records.len(), 10);

    // M1-08: the fast scan must NOT re-read stale headers; rows stay stale and
    // unchanged in the catalog. Backfill is a separate low-priority pass.
    {
        let mut conn = open_catalog(&db).unwrap();
        let out = scan_root(&mut conn, 1, &root.to_string_lossy(), |_| {}).unwrap();
        assert_eq!(out.indexed, 0);
        assert_eq!(out.unchanged, 5);
        assert_eq!(out.errors, 0);
        let stale: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM images WHERE parser_version=1 AND prompt='stale'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(stale, 5);
        // First pass processes one batch of 2, then simulates interruption.
        let partial = backfill_stale_metadata(
            &mut conn,
            &roots,
            &BackfillOptions {
                batch_size: 2,
                io_workers: 1,
                pause_ms: 1,
            },
            |progress| {
                if progress.updated >= 2 {
                    BackfillAction::Stop
                } else {
                    BackfillAction::Continue
                }
            },
        )
        .unwrap();
        assert_eq!(
            partial,
            BackfillOutcome {
                updated: 2,
                skipped: 0,
                errors: 0
            }
        );
        let remaining: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM images WHERE parser_version=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 3, "interrupted pass leaves remaining rows stale");
    }

    // "Next launch": reopen the catalog and resume. A Pause action is also
    // exercised; all remaining stale rows must be reparsed in place.
    let mut conn = open_catalog(&db).unwrap();
    let mut paused_once = false;
    let resumed = backfill_stale_metadata(
        &mut conn,
        &roots,
        &BackfillOptions {
            batch_size: 2,
            io_workers: 1,
            pause_ms: 1,
        },
        |_| {
            if !paused_once {
                paused_once = true;
                BackfillAction::Pause
            } else {
                BackfillAction::Continue
            }
        },
    )
    .unwrap();
    assert!(paused_once);
    assert_eq!(
        resumed,
        BackfillOutcome {
            updated: 3,
            skipped: 0,
            errors: 0
        }
    );

    let current = rows(&conn);
    assert_eq!(current.len(), 5);
    assert!(current.iter().all(|r| r.0 >= 1
        && r.0 <= 5
        && (r.4.as_str(), r.5.as_str(), r.6.as_str()) == ("ok", "automatic1111", "strong")));
    assert!(current.iter().all(|r| r.1.starts_with("img")));
    let prompts: std::collections::HashMap<String, String> = {
        let mut stmt = conn
            .prepare("SELECT filename, prompt FROM images ORDER BY filename")
            .unwrap();
        let mapped = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)?)))
            .unwrap();
        mapped.map(|r| r.unwrap()).collect()
    };
    // IDs/creation order can differ across filesystems; two-phase backfill must
    // preserve each file's parsed prompt/meta association.
    for i in 0..5 {
        let expected = format!("prompt {i}");
        assert_eq!(
            prompts.get(&format!("img{i}.png")).map(String::as_str),
            Some(expected.as_str())
        );
    }
    let parser_versions: Vec<i64> = {
        let mut stmt = conn
            .prepare("SELECT parser_version FROM images ORDER BY id")
            .unwrap();
        let mapped = stmt.query_map([], |r| r.get(0)).unwrap();
        mapped.map(|r| r.unwrap()).collect()
    };
    assert!(parser_versions.iter().all(|&v| v == PARSER_VERSION as i64));
    let fav: Option<i64> = conn
        .query_row(
            "SELECT favorited_at FROM favorites WHERE image_id=2",
            [],
            |r| r.get(0),
        )
        .ok();
    assert_eq!(fav, Some(12345));

    // No thumbnail/preview cache entry was regenerated, deleted, or changed.
    assert_eq!(cache_records.len(), 10);
    for (path, bytes) in &cache_records {
        assert!(path.is_file(), "cache file missing: {}", path.display());
        assert_eq!(
            &fs::read(path).unwrap(),
            bytes,
            "cache file changed: {}",
            path.display()
        );
    }
    // Second backfill is a no-op.
    let noop = backfill_stale_metadata(
        &mut conn,
        &roots,
        &BackfillOptions {
            batch_size: 4,
            io_workers: 1,
            pause_ms: 1,
        },
        |_| BackfillAction::Continue,
    )
    .unwrap();
    assert_eq!(
        noop,
        BackfillOutcome {
            updated: 0,
            skipped: 0,
            errors: 0
        }
    );
}

#[test]
fn backfill_skips_changed_and_missing_rows_for_the_normal_scan() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("images");
    fs::create_dir_all(&root).unwrap();
    for name in ["keep.png", "changed.png", "missing.png"] {
        write_png(&root.join(name), None);
    }
    let db = dir.path().join("catalog.sqlite");
    let mut conn = open_catalog(&db).unwrap();
    let root_id = add_root(&conn, &root.to_string_lossy()).unwrap();
    scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();
    conn.execute("UPDATE images SET parser_version=1, prompt='stale'", [])
        .unwrap();
    // Change one file's fingerprint and remove another.
    write_png(
        &root.join("changed.png"),
        Some("changed\nSteps: 20, Sampler: Euler a, CFG scale: 7, Seed: 1, Size: 4x4"),
    );
    fs::remove_file(root.join("missing.png")).unwrap();

    let roots = vec![(root_id, root.to_string_lossy().to_string())];
    let outcome = backfill_stale_metadata(
        &mut conn,
        &roots,
        &BackfillOptions {
            batch_size: 10,
            io_workers: 1,
            pause_ms: 1,
        },
        |_| BackfillAction::Continue,
    )
    .unwrap();
    assert_eq!(
        outcome,
        BackfillOutcome {
            updated: 1,
            skipped: 2,
            errors: 0
        }
    );
    let stale: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT filename FROM images WHERE parser_version=1 ORDER BY filename")
            .unwrap();
        let mapped = stmt.query_map([], |r| r.get(0)).unwrap();
        mapped.map(|r| r.unwrap()).collect()
    };
    assert_eq!(stale, vec!["changed.png", "missing.png"]);

    // The normal scan picks up the changed file and flags the missing one;
    // neither stale row is silently lost or reparsed by backfill with a wrong
    // fingerprint.
    let scan = scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();
    assert_eq!(scan.indexed, 1);
    assert_eq!(scan.missing_marked, 1);
    let versions: Vec<(String, i64, i64)> = {
        let mut stmt = conn
            .prepare("SELECT filename, parser_version, missing FROM images ORDER BY filename")
            .unwrap();
        let mapped = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        mapped.map(|r| r.unwrap()).collect()
    };
    assert_eq!(
        versions,
        vec![
            ("changed.png".to_string(), PARSER_VERSION as i64, 0),
            ("keep.png".to_string(), PARSER_VERSION as i64, 0),
            ("missing.png".to_string(), 1, 1),
        ]
    );
}
