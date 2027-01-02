//! M1-04: schema v3 generator fields, v2 -> v3 in-place migration, and
//! metadata-only backfill via the parser-version bump.

use meirai_lens_engine::db::{
    add_root, favorite_count, list_saved_filters, load_settings, open_catalog, save_filter,
    set_favorite, store_setting, SCHEMA_VERSION,
};
use meirai_lens_engine::index::{
    backfill_stale_metadata, get_image_detail, scan_root, BackfillAction, BackfillOptions,
    BackfillOutcome,
};
use meirai_lens_engine::metadata::PARSER_VERSION;
use meirai_lens_engine::model::{SearchRequest, SortKey, PREVIEW_SPEC, THUMB_SPEC};
use meirai_lens_engine::search::search_images;
use meirai_lens_engine::thumbs::cache_abs_path;
use rusqlite::{params, Connection};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// The exact catalog schema shipped as `user_version=2` (no generator columns,
/// FTS prefix='2 3'). Used to build realistic legacy catalogs for migration
/// tests; fresh catalogs are created by `open_catalog`.
const LEGACY_V2_SCHEMA: &str = r#"
CREATE TABLE roots (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    enabled INTEGER NOT NULL DEFAULT 1,
    online INTEGER NOT NULL DEFAULT 1,
    last_scan_at INTEGER,
    last_scan_ok INTEGER
);

CREATE TABLE images (
    id INTEGER PRIMARY KEY,
    root_id INTEGER NOT NULL REFERENCES roots(id) ON DELETE CASCADE,
    rel_path TEXT NOT NULL,
    filename TEXT NOT NULL,
    folder TEXT NOT NULL,
    ext TEXT NOT NULL,
    format TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    mtime_ns INTEGER NOT NULL,
    created_ns INTEGER,
    width INTEGER,
    height INTEGER,
    source TEXT,
    metadata_state TEXT NOT NULL,
    parser_version INTEGER NOT NULL,
    indexed_at INTEGER NOT NULL,
    missing INTEGER NOT NULL DEFAULT 0,
    raw_blocks TEXT,
    prompt TEXT,
    negative TEXT,
    model TEXT,
    model_hash TEXT,
    vae TEXT,
    sampler TEXT,
    scheduler TEXT,
    steps INTEGER,
    cfg_scale REAL,
    seed_text TEXT,
    seed_num INTEGER,
    clip_skip INTEGER,
    extra TEXT,
    extra_json TEXT,
    UNIQUE(root_id, rel_path)
);

CREATE INDEX idx_images_browse_new ON images(missing, mtime_ns DESC, id DESC);
CREATE INDEX idx_images_browse_old ON images(missing, mtime_ns ASC, id ASC);
CREATE INDEX idx_images_root ON images(root_id);
CREATE INDEX idx_images_steps ON images(steps) WHERE missing = 0;
CREATE INDEX idx_images_seed ON images(seed_num) WHERE missing = 0;
CREATE INDEX idx_images_width ON images(width) WHERE missing = 0;
CREATE INDEX idx_images_height ON images(height) WHERE missing = 0;

CREATE VIRTUAL TABLE images_fts USING fts5(
    prompt,
    negative,
    model,
    sampler,
    scheduler,
    source,
    filename,
    folder,
    extra,
    content='images',
    content_rowid='id',
    tokenize='unicode61 remove_diacritics 2',
    prefix='2 3'
);

CREATE TRIGGER images_ai AFTER INSERT ON images BEGIN
    INSERT INTO images_fts(rowid, prompt, negative, model, sampler, scheduler, source, filename, folder, extra)
    VALUES (new.id, coalesce(new.prompt,''), coalesce(new.negative,''), coalesce(new.model,''), coalesce(new.sampler,''), coalesce(new.scheduler,''), coalesce(new.source,''), new.filename, new.folder, coalesce(new.extra,''));
END;

CREATE TRIGGER images_ad AFTER DELETE ON images BEGIN
    INSERT INTO images_fts(images_fts, rowid, prompt, negative, model, sampler, scheduler, source, filename, folder, extra)
    VALUES ('delete', old.id, coalesce(old.prompt,''), coalesce(old.negative,''), coalesce(old.model,''), coalesce(old.sampler,''), coalesce(old.scheduler,''), coalesce(old.source,''), old.filename, old.folder, coalesce(old.extra,''));
END;

CREATE TRIGGER images_au AFTER UPDATE OF prompt, negative, model, sampler, scheduler, source, filename, folder, extra ON images BEGIN
    INSERT INTO images_fts(images_fts, rowid, prompt, negative, model, sampler, scheduler, source, filename, folder, extra)
    VALUES ('delete', old.id, coalesce(old.prompt,''), coalesce(old.negative,''), coalesce(old.model,''), coalesce(old.sampler,''), coalesce(old.scheduler,''), coalesce(old.source,''), old.filename, old.folder, coalesce(old.extra,''));
    INSERT INTO images_fts(rowid, prompt, negative, model, sampler, scheduler, source, filename, folder, extra)
    VALUES (new.id, coalesce(new.prompt,''), coalesce(new.negative,''), coalesce(new.model,''), coalesce(new.sampler,''), coalesce(new.scheduler,''), coalesce(new.source,''), new.filename, new.folder, coalesce(new.extra,''));
END;

CREATE TABLE favorites (
    image_id INTEGER PRIMARY KEY REFERENCES images(id) ON DELETE CASCADE,
    favorited_at INTEGER NOT NULL
);

CREATE TABLE saved_filters (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    query TEXT NOT NULL,
    sort TEXT NOT NULL DEFAULT 'newest',
    position INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);

CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
"#;

fn create_v2_catalog(db: &Path) -> Connection {
    let conn = Connection::open(db).unwrap();
    conn.execute_batch(LEGACY_V2_SCHEMA).unwrap();
    conn.pragma_update(None, "user_version", 2).unwrap();
    conn
}

fn image_columns(conn: &Connection) -> Vec<(String, String, i64, Option<String>)> {
    let mut stmt = conn
        .prepare("SELECT name, type, \"notnull\", dflt_value FROM pragma_table_info('images')")
        .unwrap();
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<String>>(3)?,
            ))
        })
        .unwrap();
    rows.map(|r| r.unwrap()).collect()
}

fn column_names(conn: &Connection) -> Vec<String> {
    image_columns(conn)
        .into_iter()
        .map(|(n, _, _, _)| n)
        .collect()
}

fn system_time_ns(t: std::time::SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn write_png_with_chunk(path: &Path, chunk_type: &[u8; 4], payload: &[u8]) {
    let file = fs::File::create(path).unwrap();
    let w = std::io::BufWriter::new(file);
    let mut enc = png::Encoder::new(w, 8, 8);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    writer.write_image_data(&[110u8; 8 * 8 * 3]).unwrap();
    writer
        .write_chunk(png::chunk::ChunkType(*chunk_type), payload)
        .unwrap();
    writer.finish().unwrap();
}

fn write_text_png(path: &Path, key: &str, text: &str) {
    let payload = [key.as_bytes(), b"\0", text.as_bytes()].concat();
    write_png_with_chunk(path, b"tEXt", &payload);
}

fn write_c2pa_png(path: &Path, claim: &str) {
    let mut payload = b"JP\x00\x01\x00\x00\x00\x00jumbc2pa\x00\x00\x00\x00".to_vec();
    payload.extend_from_slice(b"c2pa.claim_generator\x00");
    payload.extend_from_slice(claim.as_bytes());
    payload.extend_from_slice(b"\x00issuer\x00OpenAI");
    write_png_with_chunk(path, b"caBX", &payload);
}

fn count_files_recursive(dir: &Path) -> usize {
    let mut count = 0;
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                count += count_files_recursive(&path);
            } else {
                count += 1;
            }
        }
    }
    count
}

fn assert_fts_healthy(conn: &Connection) {
    conn.execute_batch("INSERT INTO images_fts(images_fts) VALUES('integrity-check');")
        .expect("FTS integrity-check must pass");
}

fn assert_generator_index(conn: &Connection) {
    let index_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master
             WHERE type='index' AND tbl_name='images' AND name='idx_images_generator'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(index_count, 1, "generator index must exist");
    let mut stmt = conn
        .prepare("PRAGMA index_info(idx_images_generator)")
        .unwrap();
    let cols: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(2))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(cols, vec!["generator".to_string()]);
}

fn assert_fts_prefix_and_triggers(conn: &Connection) {
    let fts_sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name='images_fts'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        fts_sql.contains("prefix='2 3'"),
        "FTS prefix index definition lost: {fts_sql}"
    );
    let triggers: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type='trigger' AND tbl_name='images' ORDER BY name")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    assert_eq!(triggers, vec!["images_ad", "images_ai", "images_au"]);
}

fn insert_legacy_image(
    conn: &Connection,
    id: i64,
    root_id: i64,
    filename: &str,
    size_bytes: i64,
    mtime_ns: i64,
    prompt: &str,
) {
    conn.execute(
        "INSERT INTO images(id, root_id, rel_path, filename, folder, ext, format, size_bytes, mtime_ns,
            width, height, source, metadata_state, parser_version, indexed_at, missing, prompt, model)
         VALUES (?1, ?2, ?3, ?3, '', 'png', 'png', ?4, ?5, 8, 8, 'legacy-source', 'ok', 1, 0, 0, ?6, 'legacy-model')",
        params![id, root_id, filename, size_bytes, mtime_ns, prompt],
    )
    .unwrap();
}

// ---------------------------------------------------------------------------
// v2 -> v3 in-place migration
// ---------------------------------------------------------------------------

#[test]
fn v2_catalog_migrates_to_v3_with_generator_columns_index_and_intact_fts() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("legacy-v2.sqlite");
    let root_id;
    {
        let conn = create_v2_catalog(&db);
        conn.execute("INSERT INTO roots(path) VALUES ('C:/legacy')", [])
            .unwrap();
        root_id = conn.last_insert_rowid();
        insert_legacy_image(
            &conn,
            41,
            root_id,
            "legacy.png",
            123,
            456,
            "a red fox in snow",
        );
        conn.execute("UPDATE images SET model='legacyModel' WHERE id=41", [])
            .unwrap();
        conn.execute(
            "INSERT INTO favorites(image_id, favorited_at) VALUES (41, 1001)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO saved_filters(id, name, query, sort, position, created_at)
             VALUES (7, 'Foxes', 'red fox', 'oldest', 2, 1002)",
            [],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO settings(key, value) VALUES ('sidebar_expanded', 'false');
             INSERT INTO settings(key, value) VALUES ('card_density', 'large');
             INSERT INTO settings(key, value) VALUES ('language', 'es');",
        )
        .unwrap();

        // Sanity: legacy catalog has no generator columns yet, and its FTS
        // prefix search works before migration.
        let cols = column_names(&conn);
        assert!(!cols.iter().any(|c| c == "generator"));
        let hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM images_fts WHERE images_fts MATCH 'leg*'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hits, 1, "legacy prefix query should match legacyModel");
    }

    // Re-open with current code: in-place v2 -> v3 migration.
    let conn = open_catalog(&db).unwrap();
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    assert_eq!(version, 4);

    let columns = image_columns(&conn);
    for name in ["generator", "generator_confidence", "generator_evidence"] {
        let (_, ty, notnull, default) = columns
            .iter()
            .find(|(n, _, _, _)| n == name)
            .unwrap_or_else(|| panic!("missing migrated column {name}"));
        assert_eq!(ty, "TEXT", "{name}");
        assert_eq!(*notnull, 1, "{name} must be NOT NULL");
        assert!(
            default.is_some(),
            "{name} must have a default for existing rows"
        );
    }
    assert_generator_index(&conn);
    assert_fts_prefix_and_triggers(&conn);
    assert_fts_healthy(&conn);

    // Existing row got safe defaults; ID and user data survived in place.
    let (id, generator, confidence, evidence, parser_version): (i64, String, String, String, i64) =
        conn.query_row(
            "SELECT id, generator, generator_confidence, generator_evidence, parser_version
             FROM images WHERE rel_path='legacy.png'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .unwrap();
    assert_eq!(id, 41);
    assert_eq!(generator, "unknown");
    assert_eq!(confidence, "none");
    assert_eq!(evidence, "");
    assert_eq!(
        parser_version, 1,
        "backfill is driven by the parser version bump"
    );

    assert_eq!(favorite_count(&conn).unwrap(), 1);
    let filters = list_saved_filters(&conn).unwrap();
    assert_eq!(filters.len(), 1);
    assert_eq!(filters[0].id, 7);
    assert_eq!(filters[0].name, "Foxes");
    assert_eq!(filters[0].query, "red fox");
    assert_eq!(filters[0].sort, SortKey::Oldest);
    assert_eq!(filters[0].position, 2);
    let settings = load_settings(&conn);
    assert!(!settings.sidebar_expanded);
    assert_eq!(settings.card_density, "large");
    assert_eq!(settings.language, "es");

    // FTS search and prefix search still work on the migrated schema.
    let fox = search_images(
        &conn,
        &SearchRequest {
            query: "red fox".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(fox.total, 1);
    assert_eq!(fox.items[0].filename, "legacy.png");
    let prefix = search_images(
        &conn,
        &SearchRequest {
            query: "leg".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(prefix.total, 1);
    assert_eq!(prefix.items[0].id, 41);

    // New writes through the FTS trigger still work after ALTER TABLE.
    conn.execute(
        "UPDATE images SET prompt='a blue whale', filename='whale.png' WHERE id=41",
        [],
    )
    .unwrap();
    assert_fts_healthy(&conn);
    let whale = search_images(
        &conn,
        &SearchRequest {
            query: "whale".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(whale.total, 1);
    assert_eq!(whale.items[0].id, 41);
    drop(conn);

    // Opening an already-migrated catalog is idempotent.
    let conn = open_catalog(&db).unwrap();
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    assert_generator_index(&conn);
    assert_fts_healthy(&conn);
    let favorites: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM favorites WHERE image_id=41",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(favorites, 1);
}

// ---------------------------------------------------------------------------
// Parser-version backfill: metadata only, never thumbnails
// ---------------------------------------------------------------------------

#[test]
fn parser_version_backfill_updates_generator_preserves_user_data_and_thumbnail_keys() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("images");
    fs::create_dir_all(&root).unwrap();

    // 1. Local tool via A1111 parameters.
    let fox = root.join("fox.png");
    write_text_png(
        &fox,
        "parameters",
        "a red fox in the snow\nNegative prompt: blurry\nSteps: 20, Sampler: Euler a, CFG scale: 7, Seed: 1, Size: 8x8",
    );
    // 2. OpenAI via C2PA only (heuristic).
    let openai = root.join("openai.png");
    write_c2pa_png(&openai, "OpenAI GPT-4o");
    // 3. Prompt text naming every vendor must not match.
    let plain = root.join("plain.png");
    write_text_png(
        &plain,
        "Description",
        "OpenAI Gemini xAI Grok Firefly Midjourney",
    );

    let fixtures = [
        (11i64, "fox.png", &fox, "a red fox in the snow"),
        (22i64, "openai.png", &openai, "old prompt for openai"),
        (33i64, "plain.png", &plain, "old prompt for plain"),
    ];

    let cache_dir = dir.path().join("cache");
    let mut cache_records: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    let db = dir.path().join("legacy-v2.sqlite");
    {
        let conn = create_v2_catalog(&db);
        conn.execute(
            "INSERT INTO roots(id, path) VALUES (1, ?1)",
            params![root.to_string_lossy()],
        )
        .unwrap();
        for (id, name, path, old_prompt) in fixtures {
            let meta = fs::metadata(path).unwrap();
            let size = meta.len() as i64;
            let mtime = system_time_ns(meta.modified().unwrap());
            insert_legacy_image(&conn, id, 1, name, size, mtime, old_prompt);
            // Favorites, a saved filter and settings that must survive backfill.
            conn.execute(
                "INSERT INTO favorites(image_id, favorited_at) VALUES (?1, ?2)",
                params![id, 2000 + id],
            )
            .unwrap();
            // Existing thumbnail + preview cache files keyed by (id,size,mtime).
            for spec in [THUMB_SPEC, PREVIEW_SPEC] {
                let key_path = cache_abs_path(&cache_dir, id, size, mtime, spec);
                fs::create_dir_all(key_path.parent().unwrap()).unwrap();
                let bytes = format!("cached-{spec}-{id}").into_bytes();
                fs::write(&key_path, &bytes).unwrap();
                cache_records.push((key_path, bytes));
            }
        }
        conn.execute(
            "INSERT INTO saved_filters(id, name, query, sort, position, created_at)
             VALUES (3, 'Foxy', 'red fox', 'newest', 0, 3000)",
            [],
        )
        .unwrap();
        conn.execute_batch(
            "INSERT INTO settings(key, value) VALUES ('sidebar_expanded', 'false');
             INSERT INTO settings(key, value) VALUES ('card_density', 'small');
             INSERT INTO settings(key, value) VALUES ('card_captions', 'prompt,model');
             INSERT INTO settings(key, value) VALUES ('language', 'es');",
        )
        .unwrap();
    }
    assert_eq!(
        cache_records.len(),
        6,
        "3 images x thumb+preview cache files"
    );

    let mut conn = open_catalog(&db).unwrap();
    assert_eq!(
        conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        4
    );
    // Migration alone only sets defaults; generator values are backfilled by
    // the parser-version-triggered scan (no catalog wipe/recreate).
    let before: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM images WHERE generator='unknown' AND generator_confidence='none'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(before, 3);
    let before_ids: Vec<i64> = {
        let mut stmt = conn.prepare("SELECT id FROM images ORDER BY id").unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    assert_eq!(before_ids, vec![11, 22, 33]);

    // M1-08: the normal scan skips stale rows with unchanged fingerprints
    // (no header reads); the low-priority metadata-only backfill pass reparses
    // them in place.
    assert_eq!(PARSER_VERSION, 3);
    let out = scan_root(&mut conn, 1, &root.to_string_lossy(), |_| {}).unwrap();
    assert_eq!(out.files_seen, 3);
    assert_eq!(out.indexed, 0, "scan leaves stale parser rows for backfill");
    assert_eq!(out.unchanged, 3);
    assert_eq!(out.errors, 0);
    let stale: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM images WHERE parser_version=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(stale, 3, "stale rows are untouched by the fast scan");

    let roots = vec![(1i64, root.to_string_lossy().to_string())];
    let backfill = backfill_stale_metadata(
        &mut conn,
        &roots,
        &BackfillOptions {
            batch_size: 2,
            io_workers: 1,
            pause_ms: 1,
        },
        |_| BackfillAction::Continue,
    )
    .unwrap();
    assert_eq!(
        backfill,
        BackfillOutcome {
            updated: 3,
            skipped: 0,
            errors: 0
        }
    );

    let rows: Vec<(i64, String, String, String, i64)> = {
        let mut stmt = conn
            .prepare(
                "SELECT id, generator, generator_confidence, generator_evidence, parser_version
                 FROM images ORDER BY id",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    assert_eq!(rows.len(), 3);
    // IDs preserved.
    assert_eq!(
        rows.iter().map(|r| r.0).collect::<Vec<_>>(),
        vec![11, 22, 33]
    );
    // A1111 direct metadata -> strong local origin.
    assert_eq!(
        (rows[0].1.as_str(), rows[0].2.as_str(), rows[0].3.as_str()),
        ("automatic1111", "strong", "source=automatic1111")
    );
    // OpenAI C2PA only -> heuristic claim.
    assert_eq!(
        (rows[1].1.as_str(), rows[1].2.as_str(), rows[1].3.as_str()),
        ("openai", "heuristic", "c2pa: OpenAI GPT-4o")
    );
    // Prompt text vendor names do not match -> unknown/none.
    assert_eq!(
        (rows[2].1.as_str(), rows[2].2.as_str(), rows[2].3.as_str()),
        ("unknown", "none", "no generator metadata")
    );
    assert!(rows.iter().all(|r| r.4 == PARSER_VERSION as i64));

    // The inspector detail payload exposes generator/confidence/evidence.
    let fox_detail = get_image_detail(&conn, 11).unwrap().unwrap();
    assert_eq!(fox_detail.generator, "automatic1111");
    assert_eq!(fox_detail.generator_confidence, "strong");
    assert_eq!(fox_detail.generator_evidence, "source=automatic1111");
    let openai_detail = get_image_detail(&conn, 22).unwrap().unwrap();
    assert_eq!(openai_detail.generator, "openai");
    assert_eq!(openai_detail.generator_confidence, "heuristic");
    assert_eq!(openai_detail.generator_evidence, "c2pa: OpenAI GPT-4o");
    let plain_detail = get_image_detail(&conn, 33).unwrap().unwrap();
    assert_eq!(plain_detail.generator, "unknown");
    assert_eq!(plain_detail.generator_confidence, "none");
    assert_eq!(plain_detail.generator_evidence, "no generator metadata");

    // IDs, favorites, saved filters and settings all survived the backfill.
    assert_eq!(favorite_count(&conn).unwrap(), 3);
    for id in [11i64, 22, 33] {
        let fav: Option<i64> = conn
            .query_row(
                "SELECT favorited_at FROM favorites WHERE image_id=?1",
                params![id],
                |r| r.get(0),
            )
            .ok();
        assert_eq!(fav, Some(2000 + id));
    }
    let filters = list_saved_filters(&conn).unwrap();
    assert_eq!(filters.len(), 1);
    assert_eq!(filters[0].id, 3);
    assert_eq!(filters[0].name, "Foxy");
    assert_eq!(filters[0].query, "red fox");
    let settings = load_settings(&conn);
    assert!(!settings.sidebar_expanded);
    assert_eq!(settings.card_density, "small");
    assert_eq!(
        settings.card_captions,
        vec!["prompt".to_string(), "model".to_string()]
    );
    assert_eq!(settings.language, "es");

    // Generator index query works and FTS stayed consistent through updates.
    let found: Vec<i64> = {
        let mut stmt = conn
            .prepare("SELECT id FROM images WHERE generator='openai' ORDER BY id")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(|r| r.unwrap()).collect()
    };
    assert_eq!(found, vec![22]);
    assert_fts_healthy(&conn);
    let fox_hits = search_images(
        &conn,
        &SearchRequest {
            query: "red fox".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(fox_hits.total, 1);
    assert_eq!(fox_hits.items[0].id, 11);
    let openai_hits = search_images(
        &conn,
        &SearchRequest {
            query: "generator:openai".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(openai_hits.total, 1);
    assert_eq!(openai_hits.items[0].id, 22);
    let local_hits = search_images(
        &conn,
        &SearchRequest {
            query: "generator:automatic1111".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(local_hits.total, 1);
    assert_eq!(local_hits.items[0].id, 11);
    let unknown_hits = search_images(
        &conn,
        &SearchRequest {
            query: "generator:unknown".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(unknown_hits.total, 1);
    assert_eq!(unknown_hits.items[0].id, 33);

    // Thumbnail cache keys (id, size, mtime, spec) and file contents are
    // untouched; the backfill reads/writes metadata only.
    for (id, _name, path, _prompt) in fixtures {
        let meta = fs::metadata(path).unwrap();
        let size = meta.len() as i64;
        let mtime = system_time_ns(meta.modified().unwrap());
        for spec in [THUMB_SPEC, PREVIEW_SPEC] {
            let key_path = cache_abs_path(&cache_dir, id, size, mtime, spec);
            assert!(
                cache_records.iter().any(|(p, _)| p == &key_path),
                "cache key changed for id {id} spec {spec}: {}",
                key_path.display()
            );
        }
    }
    for (path, bytes) in &cache_records {
        assert!(path.is_file(), "cache file missing: {}", path.display());
        assert_eq!(
            &fs::read(path).unwrap(),
            bytes,
            "cache file rewritten: {}",
            path.display()
        );
    }
    assert_eq!(
        count_files_recursive(&cache_dir),
        6,
        "backfill must not add/remove thumbnail cache files"
    );

    // A second scan is a no-op (rows unchanged, parser_version=3).
    let out2 = scan_root(&mut conn, 1, &root.to_string_lossy(), |_| {}).unwrap();
    assert_eq!(out2.indexed, 0);
    assert_eq!(out2.unchanged, 3);
    assert_eq!(out2.errors, 0);
    for (path, bytes) in &cache_records {
        assert_eq!(&fs::read(path).unwrap(), bytes);
    }
}

// Keep `add_root`, `save_filter`, `set_favorite`, `store_setting` covered via a
// fresh v3 catalog round-trip: generator columns must be usable immediately.
#[test]
fn fresh_v3_catalog_has_generator_columns_and_works_with_db_helpers() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("fresh.sqlite");
    let mut conn = open_catalog(&db).unwrap();
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    assert_generator_index(&conn);
    assert_fts_prefix_and_triggers(&conn);
    assert_fts_healthy(&conn);

    let root = dir.path().join("images");
    fs::create_dir_all(&root).unwrap();
    write_text_png(&root.join("a.png"), "Description", "plain");
    let root_id = add_root(&conn, &root.to_string_lossy()).unwrap();
    scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();
    let id: i64 = conn
        .query_row("SELECT id FROM images WHERE filename='a.png'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let (gen, conf): (String, String) = conn
        .query_row(
            "SELECT generator, generator_confidence FROM images WHERE id=?1",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((gen.as_str(), conf.as_str()), ("unknown", "none"));
    assert!(set_favorite(&conn, id, true).unwrap());
    let fid = save_filter(&conn, "Plain", "plain", SortKey::Newest).unwrap();
    store_setting(&conn, "language", "fr").unwrap();
    assert_eq!(favorite_count(&conn).unwrap(), 1);
    assert_eq!(list_saved_filters(&conn).unwrap()[0].id, fid);
    assert_eq!(load_settings(&conn).language, "fr");
}
