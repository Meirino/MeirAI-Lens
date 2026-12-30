//! M1-13: configurable LRU thumbnail/preview cache budget and orphan cleanup.

use meirai_lens_engine::model::{PREVIEW_SPEC, THUMB_SPEC};
use meirai_lens_engine::thumbs::{
    cache_abs_path, ThumbService, CACHE_PRUNE_TARGET_PERCENT, DEFAULT_CACHE_BUDGET_BYTES,
};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::path::Path;
use std::time::{Duration, SystemTime};

fn write_png(path: &Path, shade: u8) {
    let file = fs::File::create(path).unwrap();
    let wtr = std::io::BufWriter::new(file);
    let mut enc = png::Encoder::new(wtr, 160, 120);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    let data = vec![shade; 160 * 120 * 3];
    writer.write_image_data(&data).unwrap();
    writer.finish().unwrap();
}

fn set_mtime(path: &Path, when: SystemTime) {
    let file = OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(when).unwrap();
}

#[test]
fn default_budget_holds_the_full_22k_cache() {
    // Issue context: the full 22.5k thumbnail cache is ~1 GB (~44 KB/image).
    let estimated_full_cache = 22_500u64 * 44 * 1024;
    assert_eq!(DEFAULT_CACHE_BUDGET_BYTES, 2 * 1024 * 1024 * 1024);
    assert!(
        DEFAULT_CACHE_BUDGET_BYTES > estimated_full_cache * 3 / 2,
        "default {DEFAULT_CACHE_BUDGET_BYTES} should comfortably hold ~{estimated_full_cache}"
    );
    assert_eq!(CACHE_PRUNE_TARGET_PERCENT, 90);
}

#[test]
fn over_budget_prunes_lru_to_target_protects_visible_and_regenerates_on_demand() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("images");
    let cache = dir.path().join("cache");
    fs::create_dir_all(&root).unwrap();
    let mut rows = Vec::new();
    for i in 0..8u8 {
        let path = root.join(format!("img{i}.png"));
        write_png(&path, 40 + i * 20);
        let meta = fs::metadata(&path).unwrap();
        rows.push((
            i as i64 + 1,
            path,
            meta.len() as i64,
            meta.modified()
                .unwrap()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos() as i64,
        ));
    }

    // Large budget while generating all eight thumbnails.
    let svc = ThumbService::with_cache_budget(cache.clone(), 2, u64::MAX);
    for (id, path, size, mtime) in &rows {
        let thumb = svc.ensure_thumbnail(*id, path, *size, *mtime).unwrap();
        assert!(thumb.is_file());
    }
    assert!(svc.wait_idle(Duration::from_secs(20)));
    let paths: Vec<_> = rows
        .iter()
        .map(|(id, _, size, mtime)| cache_abs_path(&cache, *id, *size, *mtime, THUMB_SPEC))
        .collect();
    let total: u64 = paths.iter().map(|p| fs::metadata(p).unwrap().len()).sum();
    assert!(total > 0);

    // Make id 1 oldest ... id 8 newest for deterministic LRU order.
    let now = SystemTime::now();
    for (i, path) in paths.iter().enumerate() {
        set_mtime(path, now - Duration::from_secs((8 - i as u64) * 60));
    }

    // Budget = 60% of current usage -> target = 54%; protect id 2 (oldest
    // after id 1) as a visible viewport image.
    let budget = total * 60 / 100;
    let target = budget * CACHE_PRUNE_TARGET_PERCENT / 100;
    svc.set_cache_budget_bytes(budget);
    svc.set_visible_ids([2]);
    let report = svc.prune_cache(None).unwrap();
    assert_eq!(report.scanned_files, 8);
    assert!(report.lru_files_removed >= 4, "report: {report:?}");
    assert!(
        report.remaining_bytes <= target,
        "remaining {} should be <= target {}",
        report.remaining_bytes,
        target
    );
    assert!(report.protected_files >= 1);
    assert!(paths[1].is_file(), "visible id 2 must not be evicted");
    assert!(
        !paths[0].is_file(),
        "oldest non-protected file should be evicted"
    );
    // Hysteresis: calling prune again while under budget removes nothing.
    let report2 = svc.prune_cache(None).unwrap();
    assert_eq!(report2.lru_files_removed, 0);
    assert_eq!(report2.orphan_files_removed, 0);

    // Evicted thumbnail regenerates on demand from its source image.
    let (id, path, size, mtime) = &rows[0];
    assert!(!paths[0].is_file());
    let regenerated = svc.ensure_thumbnail(*id, path, *size, *mtime).unwrap();
    assert!(regenerated.is_file());
    assert!(svc.wait_idle(Duration::from_secs(20)));

    // Orphan cleanup: stray 999 file and stale fingerprint for id 2.
    let orphan1 = cache_abs_path(&cache, 999, 10, 10, THUMB_SPEC);
    let orphan2 = cache_abs_path(&cache, 3, 1, 1, PREVIEW_SPEC);
    for orphan in [&orphan1, &orphan2] {
        fs::create_dir_all(orphan.parent().unwrap()).unwrap();
        fs::write(orphan, b"orphan-cache-bytes").unwrap();
    }
    // Valid set = current expected fingerprint paths for all rows/thumb+preview.
    let mut valid = HashSet::new();
    for (id, _, size, mtime) in &rows {
        for spec in [THUMB_SPEC, PREVIEW_SPEC] {
            valid.insert(cache_abs_path(&cache, *id, *size, *mtime, spec));
        }
    }
    // Raise budget so only orphan cleanup runs.
    svc.set_cache_budget_bytes(u64::MAX);
    let report3 = svc.prune_cache(Some(&valid)).unwrap();
    assert_eq!(report3.orphan_files_removed, 2, "report: {report3:?}");
    assert!(!orphan1.exists());
    assert!(!orphan2.exists());
    assert_eq!(report3.lru_files_removed, 0);
    // Protected visible id 2 and regenerated id 1 still exist.
    assert!(paths[1].is_file());
    assert!(paths[0].is_file());
}
