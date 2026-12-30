//! Removing a folder root deletes only that root's catalog rows, favorites and
//! FTS entries in one transaction; original files stay untouched.

use meirai_lens_engine::db::{
    add_root, favorite_count, list_roots, list_saved_filters, open_catalog, remove_root,
    save_filter, set_favorite, total_images,
};
use meirai_lens_engine::index::{get_image_detail, scan_root};
use meirai_lens_engine::model::{SearchRequest, SortKey};
use meirai_lens_engine::search::search_images;
use std::fs;
use std::path::Path;

fn tiny_png(path: &Path, prompt: &str) {
    let file = fs::File::create(path).unwrap();
    let w = std::io::BufWriter::new(file);
    let mut enc = png::Encoder::new(w, 4, 4);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    writer.write_image_data(&[80u8; 4 * 4 * 3]).unwrap();
    let params = format!(
        "{prompt}\nNegative prompt: blurry\nSteps: 20, Sampler: Euler a, CFG scale: 7, Seed: 1, Size: 4x4"
    );
    let payload = [b"parameters".as_slice(), b"\0", params.as_bytes()].concat();
    writer
        .write_chunk(png::chunk::ChunkType(*b"tEXt"), &payload)
        .unwrap();
    writer.finish().unwrap();
}

fn search_total(conn: &rusqlite::Connection, query: &str) -> u64 {
    let resp = search_images(
        conn,
        &SearchRequest {
            query: query.into(),
            sort: SortKey::Newest,
            cursor: None,
            limit: Some(20),
        },
    )
    .unwrap();
    resp.total
}

#[test]
fn removing_a_root_cleans_catalog_favorites_and_fts_and_preserves_files() {
    let dir = tempfile::tempdir().unwrap();
    let root_a = dir.path().join("root-a");
    let root_b = dir.path().join("root-b");
    fs::create_dir_all(&root_a).unwrap();
    fs::create_dir_all(&root_b).unwrap();
    let file_a = root_a.join("fox.png");
    let file_b = root_b.join("whale.png");
    tiny_png(&file_a, "a red fox in the snow");
    tiny_png(&file_b, "a blue whale under water");

    let db = dir.path().join("catalog.sqlite");
    let mut conn = open_catalog(&db).unwrap();
    let a_id = add_root(&conn, &root_a.to_string_lossy()).unwrap();
    let b_id = add_root(&conn, &root_b.to_string_lossy()).unwrap();
    scan_root(&mut conn, a_id, &root_a.to_string_lossy(), |_| {}).unwrap();
    scan_root(&mut conn, b_id, &root_b.to_string_lossy(), |_| {}).unwrap();
    assert_eq!(total_images(&conn).unwrap(), 2);

    let image_a: i64 = conn
        .query_row("SELECT id FROM images WHERE filename='fox.png'", [], |r| {
            r.get(0)
        })
        .unwrap();
    let image_b: i64 = conn
        .query_row(
            "SELECT id FROM images WHERE filename='whale.png'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(set_favorite(&conn, image_a, true).unwrap());
    assert!(set_favorite(&conn, image_b, true).unwrap());
    let filter_id = save_filter(&conn, "Fox", "red fox", SortKey::Newest).unwrap();
    assert_eq!(favorite_count(&conn).unwrap(), 2);
    assert_eq!(search_total(&conn, "red fox"), 1);
    assert_eq!(search_total(&conn, "blue whale"), 1);

    let removed = remove_root(&conn, a_id).unwrap().unwrap();
    assert_eq!(removed.id, a_id);
    assert_eq!(removed.path, root_a.to_string_lossy());
    assert_eq!(removed.removed_images, 1);
    assert!(remove_root(&conn, a_id).unwrap().is_none());

    let roots = list_roots(&conn).unwrap();
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].id, b_id);
    assert_eq!(roots[0].image_count, 1);
    assert_eq!(total_images(&conn).unwrap(), 1);
    assert_eq!(favorite_count(&conn).unwrap(), 1);
    assert!(get_image_detail(&conn, image_a).unwrap().is_none());
    assert!(get_image_detail(&conn, image_b).unwrap().is_some());
    assert_eq!(search_total(&conn, "red fox"), 0);
    assert_eq!(search_total(&conn, "blue whale"), 1);
    // External-content FTS index stays consistent after the triggered deletes.
    conn.execute_batch("INSERT INTO images_fts(images_fts) VALUES('integrity-check');")
        .unwrap();
    assert_eq!(list_saved_filters(&conn).unwrap().len(), 1);
    assert_eq!(list_saved_filters(&conn).unwrap()[0].id, filter_id);

    // Read-only invariant: removing a root never deletes/modifies user files.
    assert!(file_a.is_file());
    assert!(file_b.is_file());

    // Re-adding the same folder rescans it cleanly.
    let a_again = add_root(&conn, &root_a.to_string_lossy()).unwrap();
    scan_root(&mut conn, a_again, &root_a.to_string_lossy(), |_| {}).unwrap();
    assert_eq!(total_images(&conn).unwrap(), 2);
    assert_eq!(search_total(&conn, "red fox"), 1);
}
