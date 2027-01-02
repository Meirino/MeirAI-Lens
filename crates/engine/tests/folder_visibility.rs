//! Schema v4 hidden-folder rules, visibility filtering and spoiler persistence.

use meirai_lens_engine::db::{
    add_root, favorite_count, hide_folder, image_ids_for_folder, list_folder_tree,
    list_hidden_folders, list_roots, list_saved_filters, load_settings, normalize_relative_folder,
    open_catalog, remove_root, save_filter, set_favorite, set_spoiler, store_setting, total_images,
    unhide_all_folders, unhide_folder, SCHEMA_VERSION,
};
use meirai_lens_engine::index::{
    enqueue_background_thumbs, get_card, get_image_detail, image_source, scan_root,
};
use meirai_lens_engine::model::{SearchRequest, SortKey};
use meirai_lens_engine::search::search_images;
use meirai_lens_engine::thumbs::ThumbService;
use rusqlite::params;
use std::fs;
use std::path::Path;

fn tiny_png(path: &Path, prompt: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let file = fs::File::create(path).unwrap();
    let w = std::io::BufWriter::new(file);
    let mut enc = png::Encoder::new(w, 4, 4);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    writer.write_image_data(&[90u8; 4 * 4 * 3]).unwrap();
    let params = format!(
        "{prompt}\nNegative prompt: blurry\nSteps: 20, Sampler: Euler a, CFG scale: 7, Seed: 1, Size: 4x4"
    );
    let payload = [b"parameters".as_slice(), b"\0", params.as_bytes()].concat();
    writer
        .write_chunk(png::chunk::ChunkType(*b"tEXt"), &payload)
        .unwrap();
    writer.finish().unwrap();
}

fn image_id(conn: &rusqlite::Connection, root_id: i64, rel_path: &str) -> i64 {
    conn.query_row(
        "SELECT id FROM images WHERE root_id=?1 AND rel_path=?2",
        params![root_id, rel_path],
        |r| r.get(0),
    )
    .unwrap()
}

fn search_total(conn: &rusqlite::Connection, query: &str) -> u64 {
    search_images(
        conn,
        &SearchRequest {
            query: query.into(),
            sort: SortKey::Newest,
            cursor: None,
            limit: Some(50),
        },
    )
    .unwrap()
    .total
}

#[test]
fn hidden_folder_filtering_recursion_nested_rules_and_scan_inheritance() {
    let dir = tempfile::tempdir().unwrap();
    let root_a = dir.path().join("root-a");
    let root_b = dir.path().join("root-b");
    fs::create_dir_all(&root_a).unwrap();
    fs::create_dir_all(&root_b).unwrap();
    tiny_png(&root_a.join("root.png"), "root alpha");
    tiny_png(&root_a.join("keep").join("a.png"), "keep alpha");
    tiny_png(&root_a.join("hide").join("b.png"), "hidden beta");
    tiny_png(
        &root_a.join("hide").join("deep").join("c.png"),
        "hidden gamma",
    );
    tiny_png(&root_a.join("hide2").join("d.png"), "sibling delta");
    tiny_png(&root_b.join("hide").join("e.png"), "other root epsilon");

    assert_eq!(
        normalize_relative_folder(" hide\\deep/ "),
        Some("hide/deep".into())
    );
    assert_eq!(normalize_relative_folder("../escape"), None);
    assert_eq!(normalize_relative_folder("  "), None);

    let db = dir.path().join("catalog.sqlite");
    let mut conn = open_catalog(&db).unwrap();
    let a_id = add_root(&conn, &root_a.to_string_lossy()).unwrap();
    let b_id = add_root(&conn, &root_b.to_string_lossy()).unwrap();
    scan_root(&mut conn, a_id, &root_a.to_string_lossy(), |_| {}).unwrap();
    scan_root(&mut conn, b_id, &root_b.to_string_lossy(), |_| {}).unwrap();
    assert_eq!(total_images(&conn).unwrap(), 6);

    let b_img = image_id(&conn, a_id, "hide/b.png");
    let c_img = image_id(&conn, a_id, "hide/deep/c.png");
    let d_img = image_id(&conn, a_id, "hide2/d.png");
    let e_img = image_id(&conn, b_id, "hide/e.png");
    assert!(set_favorite(&conn, b_img, true).unwrap());
    assert!(set_favorite(&conn, d_img, true).unwrap());
    assert_eq!(favorite_count(&conn).unwrap(), 2);

    // Hide parent (with a backslash) -> recursive rows hidden, prefix sibling
    // "hide2" and the other root's "hide" stay visible.
    let hidden = hide_folder(&conn, a_id, "hide\\").unwrap();
    assert_eq!(hidden.rel_path, "hide");
    assert!(hidden.hidden);
    assert_eq!(hidden.changed_images, 2);
    assert_eq!(list_hidden_folders(&conn, a_id).unwrap(), vec!["hide"]);
    let hidden_rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM images WHERE hidden=1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(hidden_rows, 2);
    assert_eq!(total_images(&conn).unwrap(), 4);
    assert_eq!(favorite_count(&conn).unwrap(), 1);
    let roots = list_roots(&conn).unwrap();
    assert_eq!(roots.iter().find(|r| r.id == a_id).unwrap().image_count, 3);
    assert_eq!(roots.iter().find(|r| r.id == b_id).unwrap().image_count, 1);

    // Hidden images disappear from search, card/detail lookups and sources.
    assert_eq!(search_total(&conn, "hidden beta"), 0);
    assert_eq!(search_total(&conn, "keep alpha"), 1);
    assert_eq!(search_total(&conn, ""), 4);
    assert!(get_image_detail(&conn, b_img).unwrap().is_none());
    assert!(get_card(&conn, b_img).unwrap().is_none());
    assert!(image_source(&conn, b_img).unwrap().is_none());
    assert!(get_image_detail(&conn, d_img).unwrap().is_some());
    assert!(get_image_detail(&conn, e_img).unwrap().is_some());
    // Favorites of hidden rows are preserved (not deleted) for instant unhide.
    let fav_rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM favorites", [], |r| r.get(0))
        .unwrap();
    assert_eq!(fav_rows, 2);

    // Background thumbnail queue skips hidden rows but keeps existing caches.
    let cache = dir.path().join("cache");
    let thumbs = ThumbService::new(cache.clone(), 2);
    let roots_tuples = vec![(a_id, root_a.to_string_lossy().to_string())];
    let queued = enqueue_background_thumbs(&conn, &roots_tuples, &cache, &[true], &thumbs).unwrap();
    assert_eq!(queued, 3, "only visible root-a rows are queued");
    assert!(thumbs.wait_idle(std::time::Duration::from_secs(20)));

    // New files scanned into a hidden folder inherit hidden=1.
    tiny_png(&root_a.join("hide").join("new.png"), "new hidden direct");
    tiny_png(
        &root_a.join("hide").join("deep").join("new2.png"),
        "new hidden deep",
    );
    tiny_png(&root_a.join("keep").join("new-visible.png"), "new visible");
    scan_root(&mut conn, a_id, &root_a.to_string_lossy(), |_| {}).unwrap();
    let new_hidden: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM images WHERE root_id=?1 AND hidden=1",
            params![a_id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(new_hidden, 4);
    assert_eq!(total_images(&conn).unwrap(), 5);
    assert_eq!(search_total(&conn, "new hidden direct"), 0);
    assert_eq!(search_total(&conn, "new visible"), 1);

    // Nested rules: explicitly hide the child while the parent is hidden, then
    // unhide the parent -> the child stays hidden.
    let nested = hide_folder(&conn, a_id, "hide/deep").unwrap();
    assert_eq!(nested.changed_images, 0);
    assert_eq!(
        list_hidden_folders(&conn, a_id).unwrap(),
        vec!["hide", "hide/deep"]
    );
    let parent_unhidden = unhide_folder(&conn, a_id, "hide").unwrap();
    assert_eq!(
        parent_unhidden.changed_images, 2,
        "direct hide files become visible"
    );
    assert_eq!(list_hidden_folders(&conn, a_id).unwrap(), vec!["hide/deep"]);
    assert!(get_image_detail(&conn, c_img).unwrap().is_none());
    assert!(get_image_detail(&conn, b_img).unwrap().is_some());
    assert!(
        get_image_detail(&conn, image_id(&conn, a_id, "hide/new.png"))
            .unwrap()
            .is_some()
    );
    assert!(
        get_image_detail(&conn, image_id(&conn, a_id, "hide/deep/new2.png"))
            .unwrap()
            .is_none()
    );
    let child_unhidden = unhide_folder(&conn, a_id, "hide/deep").unwrap();
    assert_eq!(child_unhidden.changed_images, 2);
    assert_eq!(
        list_hidden_folders(&conn, a_id).unwrap(),
        Vec::<String>::new()
    );
    assert!(get_image_detail(&conn, c_img).unwrap().is_some());
    assert_eq!(total_images(&conn).unwrap(), 9);
    assert_eq!(favorite_count(&conn).unwrap(), 2);
    assert_eq!(search_total(&conn, "hidden gamma"), 1);
    assert_eq!(search_total(&conn, "hidden beta"), 1);

    // Invalid target path and a missing root are rejected safely.
    assert!(hide_folder(&conn, a_id, "../outside").is_err());
    assert!(hide_folder(&conn, 999_999, "hide").is_err());
}

#[test]
fn spoiler_flag_persists_across_rescans_projects_to_cards_and_removes_with_root() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("images");
    fs::create_dir_all(&root).unwrap();
    let file = root.join("fox.png");
    tiny_png(&file, "a red fox");
    let db = dir.path().join("catalog.sqlite");
    let mut conn = open_catalog(&db).unwrap();
    let root_id = add_root(&conn, &root.to_string_lossy()).unwrap();
    scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();
    let id = image_id(&conn, root_id, "fox.png");

    assert!(set_spoiler(&conn, id, true).unwrap());
    assert!(!set_spoiler(&conn, 999_999, true).unwrap());
    let card_resp = search_images(
        &conn,
        &SearchRequest {
            query: "red fox".into(),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(card_resp.items.len(), 1);
    assert!(card_resp.items[0].spoiled);
    assert!(get_card(&conn, id).unwrap().unwrap().spoiled);
    assert!(get_image_detail(&conn, id).unwrap().unwrap().spoiled);

    // A changed file is re-indexed in place; the user's spoiler flag survives.
    tiny_png(&file, "a red fox updated prompt");
    scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();
    assert!(get_image_detail(&conn, id).unwrap().unwrap().spoiled);

    assert!(set_spoiler(&conn, id, false).unwrap());
    assert!(!get_image_detail(&conn, id).unwrap().unwrap().spoiled);

    // Hidden folder rule is cleaned up when the root is removed.
    assert!(set_spoiler(&conn, id, true).unwrap());
    hide_folder(&conn, root_id, "nested").unwrap();
    assert_eq!(list_hidden_folders(&conn, root_id).unwrap(), vec!["nested"]);
    assert!(remove_root(&conn, root_id).unwrap().is_some());
    let hidden_rules: i64 = conn
        .query_row("SELECT COUNT(*) FROM hidden_folders", [], |r| r.get(0))
        .unwrap();
    assert_eq!(hidden_rules, 0);
    assert!(set_spoiler(&conn, id, false).unwrap() == false);
}

#[test]
fn v3_catalog_migrates_to_v4_preserving_user_data_and_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("v3.sqlite");
    {
        let conn = open_catalog(&db).unwrap();
        // Downgrade a fresh catalog to the v3 shape (no hidden/spoiled model).
        conn.execute_batch(
            "DROP INDEX IF EXISTS idx_images_browse_new_visible;
             DROP INDEX IF EXISTS idx_images_browse_old_visible;
             DROP INDEX IF EXISTS idx_images_root_folder;
             DROP INDEX IF EXISTS idx_images_root_folder_visibility;
             DROP TABLE IF EXISTS hidden_folders;
             ALTER TABLE images DROP COLUMN hidden;
             ALTER TABLE images DROP COLUMN spoiled;
             PRAGMA user_version=3;",
        )
        .unwrap();
        let root_id = add_root(&conn, "C:/legacy-v3").unwrap();
        conn.execute(
            "INSERT INTO images(root_id, rel_path, filename, folder, ext, format, size_bytes, mtime_ns,
                width, height, source, metadata_state, parser_version, indexed_at, prompt, model)
             VALUES (?1, 'nested/legacy.png', 'legacy.png', 'nested', 'png', 'png', 10, 0, 512, 512,
                     'automatic1111', 'ok', 3, 0, 'a red fox in the snow', 'legacyModel')",
            params![root_id],
        )
        .unwrap();
        let image_id: i64 = conn
            .query_row(
                "SELECT id FROM images WHERE filename='legacy.png'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(set_favorite(&conn, image_id, true).unwrap());
        save_filter(&conn, "Fox", "red fox", SortKey::Newest).unwrap();
        store_setting(&conn, "theme", "nord-polar-night").unwrap();
    }

    let conn = open_catalog(&db).unwrap();
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, SCHEMA_VERSION);
    assert_eq!(version, 4);
    let flags: (i64, i64) = conn
        .query_row(
            "SELECT hidden, spoiled FROM images WHERE filename='legacy.png'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(flags, (0, 0));
    let has_rules: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='hidden_folders'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(has_rules, 1);
    assert_eq!(total_images(&conn).unwrap(), 1);
    assert_eq!(favorite_count(&conn).unwrap(), 1);
    assert_eq!(list_saved_filters(&conn).unwrap().len(), 1);
    assert_eq!(load_settings(&conn).theme, "nord-polar-night");
    assert_eq!(search_total(&conn, "red fox"), 1);
    conn.execute_batch("INSERT INTO images_fts(images_fts) VALUES('integrity-check');")
        .unwrap();
}

#[test]
fn folder_tree_reports_ancestors_hidden_counts_and_unhide_all_resets() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("images");
    fs::create_dir_all(&root).unwrap();
    tiny_png(&root.join("top.png"), "top visible");
    tiny_png(
        &root.join("ComfyUI").join("Persona").join("a.png"),
        "deep persona a",
    );
    tiny_png(
        &root.join("ComfyUI").join("Persona").join("b.png"),
        "deep persona b",
    );
    tiny_png(
        &root.join("ComfyUI").join("Other").join("c.png"),
        "deep other c",
    );
    tiny_png(&root.join("keep").join("d.png"), "keep d");
    let db = dir.path().join("catalog.sqlite");
    let mut conn = open_catalog(&db).unwrap();
    let root_id = add_root(&conn, &root.to_string_lossy()).unwrap();
    scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();

    let ids = image_ids_for_folder(&conn, root_id, "ComfyUI/Persona", true).unwrap();
    assert_eq!(ids.len(), 2);
    assert_eq!(
        image_ids_for_folder(&conn, root_id, "ComfyUI", false)
            .unwrap()
            .len(),
        0
    );

    hide_folder(&conn, root_id, "ComfyUI/Persona").unwrap();
    let trees = list_folder_tree(&conn).unwrap();
    assert_eq!(trees.len(), 1);
    let tree = &trees[0];
    assert_eq!((tree.visible_images, tree.hidden_images), (3, 2));
    assert_eq!(tree.hidden_rules, vec!["ComfyUI/Persona"]);
    let find = |path: &str| tree.folders.iter().find(|f| f.rel_path == path).unwrap();
    // "ComfyUI" is synthesized as an ancestor even though it has no direct images.
    let comfy = find("ComfyUI");
    assert_eq!((comfy.visible_images, comfy.hidden_images), (0, 0));
    assert!(!comfy.direct_hidden && !comfy.inherited_hidden && !comfy.effective_hidden);
    let persona = find("ComfyUI/Persona");
    assert_eq!((persona.visible_images, persona.hidden_images), (0, 2));
    assert!(persona.direct_hidden && persona.effective_hidden && !persona.inherited_hidden);
    let other = find("ComfyUI/Other");
    assert_eq!((other.visible_images, other.hidden_images), (1, 0));
    assert!(!other.effective_hidden);
    let keep = find("keep");
    assert_eq!((keep.visible_images, keep.hidden_images), (1, 0));
    assert!(!keep.effective_hidden);

    // Nested rule reporting: child marked inherited, parent rule still direct.
    hide_folder(&conn, root_id, "ComfyUI").unwrap();
    let trees = list_folder_tree(&conn).unwrap();
    let tree = &trees[0];
    assert_eq!((tree.visible_images, tree.hidden_images), (2, 3));
    let persona = tree
        .folders
        .iter()
        .find(|f| f.rel_path == "ComfyUI/Persona")
        .unwrap();
    assert!(persona.direct_hidden && persona.inherited_hidden && persona.effective_hidden);
    let other = tree
        .folders
        .iter()
        .find(|f| f.rel_path == "ComfyUI/Other")
        .unwrap();
    assert!(!other.direct_hidden && other.inherited_hidden && other.effective_hidden);

    let restored = unhide_all_folders(&conn).unwrap();
    assert_eq!(restored, 3);
    let tree = list_folder_tree(&conn).unwrap().remove(0);
    assert_eq!((tree.visible_images, tree.hidden_images), (5, 0));
    assert!(tree.hidden_rules.is_empty());
    assert!(tree.folders.iter().all(|f| !f.effective_hidden));
}
