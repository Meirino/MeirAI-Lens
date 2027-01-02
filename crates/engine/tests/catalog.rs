//! Catalog persistence guarantees for user-created state (favorites, saved
//! filters, settings) across rescans and temporarily missing files.

use meirai_lens_engine::db::{
    add_root, favorite_count, list_saved_filters, load_settings, open_catalog, save_filter,
    set_favorite, store_setting, store_settings, total_images, DEFAULT_THEME,
};
use meirai_lens_engine::index::{get_image_detail, scan_root};
use meirai_lens_engine::model::{AppSettings, SortKey};
use std::fs;
use std::path::Path;

fn tiny_png(path: &Path) {
    let file = fs::File::create(path).unwrap();
    let w = std::io::BufWriter::new(file);
    let mut enc = png::Encoder::new(w, 4, 4);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    writer.write_image_data(&[80u8; 4 * 4 * 3]).unwrap();
    let payload = [b"parameters".as_slice(), b"\0", b"a red fox\nNegative prompt: blurry\nSteps: 20, Sampler: Euler a, CFG scale: 7, Seed: 1, Size: 4x4"].concat();
    writer
        .write_chunk(png::chunk::ChunkType(*b"tEXt"), &payload)
        .unwrap();
    writer.finish().unwrap();
}

#[test]
fn favorites_filters_and_settings_survive_offline_and_restore() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("images");
    fs::create_dir_all(&root).unwrap();
    let png = root.join("fox.png");
    tiny_png(&png);
    let db = dir.path().join("catalog.sqlite");
    let mut conn = open_catalog(&db).unwrap();
    let root_id = add_root(&conn, &root.to_string_lossy()).unwrap();
    scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();
    let id: i64 = conn
        .query_row("SELECT id FROM images WHERE filename='fox.png'", [], |r| {
            r.get(0)
        })
        .unwrap();

    assert!(set_favorite(&conn, id, true).unwrap());
    assert_eq!(favorite_count(&conn).unwrap(), 1);
    let filter_id = save_filter(&conn, "Foxes", "red fox", SortKey::Newest).unwrap();
    store_setting(&conn, "sidebar_expanded", "false").unwrap();
    store_setting(&conn, "card_density", "large").unwrap();
    store_setting(&conn, "card_captions", "prompt,model").unwrap();

    // File disappears (unplugged drive / moved folder): row becomes missing,
    // but the favorite link, metadata, saved filters and settings remain.
    fs::remove_file(&png).unwrap();
    let out = scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();
    assert_eq!(out.missing_marked, 1);
    assert_eq!(total_images(&conn).unwrap(), 0);
    assert_eq!(favorite_count(&conn).unwrap(), 0);
    let detail = get_image_detail(&conn, id).unwrap().unwrap();
    assert!(detail.missing);
    assert!(detail.favorite);
    assert_eq!(detail.prompt.as_deref(), Some("a red fox"));
    assert_eq!(list_saved_filters(&conn).unwrap().len(), 1);
    assert_eq!(list_saved_filters(&conn).unwrap()[0].id, filter_id);
    let settings = load_settings(&conn);
    assert!(!settings.sidebar_expanded);
    assert_eq!(settings.card_density, "large");
    assert_eq!(
        settings.card_captions,
        vec!["prompt".to_string(), "model".to_string()]
    );

    // File returns: same catalog id, metadata, and favorite state become
    // visible again without recreating user data.
    tiny_png(&png);
    scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();
    assert_eq!(total_images(&conn).unwrap(), 1);
    assert_eq!(favorite_count(&conn).unwrap(), 1);
    let detail = get_image_detail(&conn, id).unwrap().unwrap();
    assert!(!detail.missing);
    assert!(detail.favorite);
    assert!(detail.prompt.unwrap().contains("red fox"));
}

#[test]
fn schema_v1_catalog_migrates_to_fts_prefix_index_without_losing_rows() {
    use meirai_lens_engine::model::SearchRequest;
    use meirai_lens_engine::search::search_images;

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("legacy.sqlite");
    {
        let conn = open_catalog(&db).unwrap();
        let root_id = add_root(&conn, "C:/legacy").unwrap();
        conn.execute(
            "INSERT INTO images(root_id, rel_path, filename, folder, ext, format, size_bytes, mtime_ns,
                width, height, source, metadata_state, parser_version, indexed_at, prompt, model)
             VALUES (?1, 'legacy.png', 'legacy.png', '', 'png', 'png', 10, 0, 512, 512, 'automatic1111',
                'ok', 1, 0, 'a red fox in the snow', 'legacyModel')",
            rusqlite::params![root_id],
        )
        .unwrap();
        // Downgrade the FTS table to the schema-v1 definition (no prefix index).
        conn.execute_batch(
            "DROP TRIGGER IF EXISTS images_ai;
             DROP TRIGGER IF EXISTS images_ad;
             DROP TRIGGER IF EXISTS images_au;
             DROP TABLE IF EXISTS images_fts;
             CREATE VIRTUAL TABLE images_fts USING fts5(
                prompt, negative, model, sampler, scheduler, source, filename, folder, extra,
                content='images', content_rowid='id', tokenize='unicode61 remove_diacritics 2');
             INSERT INTO images_fts(images_fts) VALUES('rebuild');
             PRAGMA user_version=1;",
        )
        .unwrap();
    }

    // Re-opening runs the v1 → v2 migration: FTS is recreated with prefix='2 3'
    // and rebuilt, generator columns/index are added in place; image rows,
    // favorites, filters and settings are untouched.
    let conn = open_catalog(&db).unwrap();
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 4);
    let generator_cols: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('images')
             WHERE name IN ('generator','generator_confidence','generator_evidence')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(generator_cols, 3);
    let fts_sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE name='images_fts'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        fts_sql.contains("prefix='2 3'"),
        "unexpected FTS DDL: {fts_sql}"
    );
    let resp = search_images(
        &conn,
        &SearchRequest {
            query: "red fox".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(resp.total, 1);
    assert_eq!(resp.items[0].filename, "legacy.png");
    let rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM images", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 1);
}

#[test]
fn typed_settings_round_trip_validate_and_persist() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("settings.sqlite");
    {
        let conn = open_catalog(&db).unwrap();
        let defaults = load_settings(&conn);
        assert!(defaults.sidebar_expanded);
        assert_eq!(defaults.card_density, "medium");
        assert!(defaults.card_captions.is_empty());
        assert_eq!(defaults.language, "en");
        assert_eq!(defaults.theme, DEFAULT_THEME);
        assert_eq!(defaults.scan_profile, "auto");

        let wanted = AppSettings {
            sidebar_expanded: false,
            card_density: "large".into(),
            card_captions: vec!["prompt".into(), "model".into()],
            language: "es".into(),
            theme: "nord-polar-night".into(),
            scan_profile: "hdd".into(),
        };
        assert_eq!(store_settings(&conn, &wanted).unwrap(), wanted);
        assert_eq!(load_settings(&conn), wanted);

        // Invalid/unknown typed values are normalized to safe defaults.
        let messy = AppSettings {
            sidebar_expanded: true,
            card_density: "huge".into(),
            card_captions: vec![" prompt ".into(), "".into(), "model".into()],
            language: "".into(),
            theme: "not-a-theme".into(),
            scan_profile: "usb?".into(),
        };
        let stored = store_settings(&conn, &messy).unwrap();
        assert!(stored.sidebar_expanded);
        assert_eq!(stored.card_density, "medium");
        assert_eq!(
            stored.card_captions,
            vec!["prompt".to_string(), "model".to_string()]
        );
        assert_eq!(stored.language, "en");
        assert_eq!(stored.theme, DEFAULT_THEME);
        assert_eq!(stored.scan_profile, "auto");
        assert_eq!(load_settings(&conn), stored);
    }
    // Re-open the catalog: the typed settings persist across restarts.
    let conn = open_catalog(&db).unwrap();
    let loaded = load_settings(&conn);
    assert_eq!(loaded.card_density, "medium");
    assert_eq!(loaded.theme, DEFAULT_THEME);
    assert_eq!(
        loaded.card_captions,
        vec!["prompt".to_string(), "model".to_string()]
    );
}
