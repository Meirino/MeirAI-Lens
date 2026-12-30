//! M1-10 real filesystem watcher integration: recursive events, temp/partial
//! filtering, offline root skipping, and debounced coalescing.

use meirai_lens_engine::watcher::{WatchDebouncer, WatchInput, WatchSet, WatchTrigger};
use std::fs;
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[test]
fn watcher_skips_offline_roots_watches_recursively_and_ignores_temp_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("images");
    let nested = root.join("nested");
    fs::create_dir_all(&nested).unwrap();
    let offline = dir.path().join("offline-root");
    assert!(!offline.exists());

    let (tx, rx) = mpsc::channel::<WatchInput>();
    let mut watch_set = WatchSet::new(tx).unwrap();
    // Offline root is skipped silently; online root is watched recursively.
    assert_eq!(watch_set.sync_roots(&[root.clone(), offline.clone()]), 1);
    assert_eq!(watch_set.watched_roots(), std::slice::from_ref(&root));

    // Give the native watcher a moment to install its directory handle.
    std::thread::sleep(Duration::from_millis(250));

    // Temp/partial and non-image files are ignored: no events should surface.
    fs::write(root.join("incoming.png.tmp"), b"partial").unwrap();
    fs::write(root.join("incoming.png.part"), b"partial").unwrap();
    fs::write(root.join("notes.txt"), b"text").unwrap();
    std::thread::sleep(Duration::from_millis(350));
    assert!(
        rx.try_recv().is_err(),
        "temp/partial/non-image writes must not produce watcher inputs"
    );

    // New and changed image files produce a path input.
    fs::write(nested.join("new.png"), b"png").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut got_path = false;
    while Instant::now() < deadline {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(WatchInput::Path) => {
                got_path = true;
                break;
            }
            Ok(WatchInput::Overflow) => continue,
            Err(_) => continue,
        }
    }
    assert!(got_path, "new nested image should produce a watcher event");

    // Burst of writes coalesces into one debounced Changed trigger.
    while rx.try_recv().is_ok() {}
    let mut debouncer = WatchDebouncer::new(Duration::from_millis(120));
    for i in 0..20 {
        fs::write(nested.join(format!("burst_{i}.png")), b"png").unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    // Drain native callbacks into the debouncer for a short window; then wait
    // for the quiet window and expect at most one trigger.
    let drain_until = Instant::now() + Duration::from_millis(350);
    while Instant::now() < drain_until {
        while let Ok(input) = rx.try_recv() {
            debouncer.record(input, Instant::now());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut triggers = 0;
    let quiet_until = Instant::now() + Duration::from_millis(400);
    while Instant::now() < quiet_until {
        while let Ok(input) = rx.try_recv() {
            debouncer.record(input, Instant::now());
        }
        if debouncer.poll(Instant::now()).is_some() {
            triggers += 1;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        triggers <= 1,
        "burst must coalesce, got {triggers} triggers"
    );

    // Root going offline: removing the watched directory must not panic or
    // report errors; syncing drops it silently, and later re-creating it can
    // be watched again.
    fs::remove_dir_all(&root).unwrap();
    std::thread::sleep(Duration::from_millis(150));
    while rx.try_recv().is_ok() {}
    assert_eq!(watch_set.sync_roots(std::slice::from_ref(&root)), 0);
    assert!(watch_set.watched_roots().is_empty());

    fs::create_dir_all(&root).unwrap();
    assert_eq!(watch_set.sync_roots(std::slice::from_ref(&root)), 1);
    assert_eq!(watch_set.watched_roots(), &[root]);
}

#[test]
fn overflow_debounces_to_overflow_trigger() {
    let t0 = Instant::now();
    let mut debouncer = WatchDebouncer::new(Duration::from_millis(80));
    debouncer.record(WatchInput::Overflow, t0);
    for i in 1..=10 {
        debouncer.record(WatchInput::Path, t0 + Duration::from_millis(i * 5));
    }
    assert_eq!(debouncer.poll(t0 + Duration::from_millis(120)), None);
    assert_eq!(
        debouncer.poll(t0 + Duration::from_millis(135)),
        Some(WatchTrigger::Overflow)
    );
}
