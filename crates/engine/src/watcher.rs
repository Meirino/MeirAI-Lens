//! Debounced filesystem watcher primitives (M1-10).
//!
//! `notify` supplies the native recursive watcher (ReadDirectoryChangesW on
//! Windows). This module adds the parts the app needs for stable behaviour:
//! throttling/debouncing event bursts, filtering temp/partial/non-image files,
//! treating overflow/rescan notices as a single incremental-rescan trigger,
//! and silently skipping offline roots.

use crate::metadata::ImageFormat;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

pub const DEFAULT_WATCH_DEBOUNCE_MS: u64 = 700;

const TEMP_SUFFIXES: &[&str] = &[
    ".tmp",
    ".temp",
    ".part",
    ".partial",
    ".crdownload",
    ".download",
    ".swp",
    ".lock",
];

/// Inputs fed into the debouncer from the native watcher thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchInput {
    /// A relevant image file was created/modified/removed.
    Path,
    /// The native watcher lost events and requires a full incremental rescan.
    Overflow,
}

/// A debounced action for the app: run one low-priority incremental scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchTrigger {
    Changed,
    Overflow,
}

/// True for paths the watcher must ignore: temp/partial files, hidden/temp
/// prefixes, and files that are not supported image containers. Folders and
/// non-image sidecars (`.txt`, `.json`, etc.) are ignored too.
pub fn is_ignored_watch_path(path: &Path) -> bool {
    for component in path.components() {
        if let Some(part) = component.as_os_str().to_str() {
            let lower = part.to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "$recycle.bin"
                    | "system volume information"
                    | ".git"
                    | "node_modules"
                    | "__pycache__"
            ) {
                return true;
            }
        }
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return true;
    };
    let lower = name.to_ascii_lowercase();
    if lower.starts_with('.') || lower.starts_with('~') || lower.starts_with('$') {
        return true;
    }
    if TEMP_SUFFIXES.iter().any(|suffix| lower.ends_with(suffix)) {
        return true;
    }
    let Some(ext) = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
    else {
        return true;
    };
    ImageFormat::from_extension(&ext).is_none()
}

/// Coalesces filesystem events into at most one trigger per quiet window.
/// Overflow notices remain sticky until the quiet window elapses and produce
/// `WatchTrigger::Overflow` so the caller can recover with an incremental
/// rescan.
#[derive(Clone, Debug)]
pub struct WatchDebouncer {
    quiet: Duration,
    pending: bool,
    overflow: bool,
    last_event: Option<Instant>,
}

impl WatchDebouncer {
    pub fn new(quiet: Duration) -> Self {
        WatchDebouncer {
            quiet,
            pending: false,
            overflow: false,
            last_event: None,
        }
    }

    pub fn record(&mut self, input: WatchInput, now: Instant) {
        self.pending = true;
        if input == WatchInput::Overflow {
            self.overflow = true;
        }
        self.last_event = Some(now);
    }

    pub fn pending(&self) -> bool {
        self.pending
    }

    /// When the quiet window expires, emit one trigger and reset the state.
    pub fn poll(&mut self, now: Instant) -> Option<WatchTrigger> {
        if !self.pending {
            return None;
        }
        let last = self.last_event?;
        if now.saturating_duration_since(last) < self.quiet {
            return None;
        }
        let trigger = if self.overflow {
            WatchTrigger::Overflow
        } else {
            WatchTrigger::Changed
        };
        self.pending = false;
        self.overflow = false;
        self.last_event = None;
        Some(trigger)
    }

    /// Instant at which the pending quiet window expires.
    pub fn next_deadline(&self) -> Option<Instant> {
        if !self.pending {
            return None;
        }
        self.last_event.map(|t| t + self.quiet)
    }
}

/// Classify one native `notify` event. `Access` events are ignored to avoid
/// event storms from metadata reads; temp/partial and non-image paths are
/// ignored; overflow/rescan notices become `WatchInput::Overflow`.
pub fn classify_notify_event(event: &Event) -> Option<WatchInput> {
    if event.need_rescan() {
        return Some(WatchInput::Overflow);
    }
    if matches!(event.kind, EventKind::Access(_)) {
        return None;
    }
    if event.paths.iter().any(|path| !is_ignored_watch_path(path)) {
        Some(WatchInput::Path)
    } else {
        None
    }
}

/// Owns the native recursive watcher and keeps its watched-root set in sync.
/// Offline/missing roots are skipped; watch/unwatch errors are intentionally
/// swallowed so a disappearing drive never becomes an error storm.
pub struct WatchSet {
    watcher: RecommendedWatcher,
    watched: Vec<PathBuf>,
}

impl WatchSet {
    /// Create a recursive watcher whose relevant events are sent as
    /// `WatchInput` values on `tx`. Native watcher errors (for example a root
    /// disappearing) are ignored; the next `sync_roots` call reconciles them.
    pub fn new(tx: Sender<WatchInput>) -> Result<Self, String> {
        let watcher = notify::recommended_watcher(move |result: notify::Result<Event>| {
            if let Ok(event) = result {
                if let Some(input) = classify_notify_event(&event) {
                    let _ = tx.send(input);
                }
            }
            // Err from the native watcher usually means a watched root went
            // offline or the event buffer overflowed. Rescan notices arrive as
            // Ok(Event) with Flag::Rescan; other errors are ignored and the
            // root set is reconciled by sync_roots on the next tick.
        })
        .map_err(|e| format!("create filesystem watcher: {e}"))?;
        Ok(WatchSet {
            watcher,
            watched: Vec::new(),
        })
    }

    /// Reconcile watched directories with `roots`: unwatch removed/offline
    /// roots and start watching new online roots recursively. Returns the
    /// resulting number of watched roots.
    pub fn sync_roots(&mut self, roots: &[PathBuf]) -> usize {
        let desired: Vec<PathBuf> = roots.iter().filter(|path| path.is_dir()).cloned().collect();
        let old = self.watched.clone();
        for path in old {
            if !desired.iter().any(|wanted| wanted == &path) {
                let _ = self.watcher.unwatch(&path);
                self.watched.retain(|watched| watched != &path);
            }
        }
        for path in desired {
            if self.watched.iter().any(|watched| watched == &path) {
                continue;
            }
            // If a root disappears between is_dir() and watch(), skip it
            // silently; the next sync will pick it up when it is back online.
            if self.watcher.watch(&path, RecursiveMode::Recursive).is_ok() {
                self.watched.push(path);
            }
        }
        self.watched.len()
    }

    pub fn watched_roots(&self) -> &[PathBuf] {
        &self.watched
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::Flag;

    #[test]
    fn debouncer_coalesces_bursts_and_ignores_quiet_until_deadline() {
        let start = Instant::now();
        let mut debouncer = WatchDebouncer::new(Duration::from_millis(200));
        assert_eq!(debouncer.poll(start), None);
        for i in 0..100 {
            debouncer.record(WatchInput::Path, start + Duration::from_millis(i * 10));
        }
        // Last event at 990 ms; quiet window ends at 1190 ms.
        let last = start + Duration::from_millis(990);
        assert_eq!(debouncer.poll(last + Duration::from_millis(150)), None);
        assert_eq!(
            debouncer.poll(last + Duration::from_millis(200)),
            Some(WatchTrigger::Changed)
        );
        assert!(!debouncer.pending());
        assert_eq!(debouncer.poll(last + Duration::from_secs(1)), None);
    }

    #[test]
    fn overflow_is_sticky_and_wins_over_path_bursts() {
        let start = Instant::now();
        let mut debouncer = WatchDebouncer::new(Duration::from_millis(100));
        debouncer.record(WatchInput::Overflow, start);
        debouncer.record(WatchInput::Path, start + Duration::from_millis(50));
        assert_eq!(debouncer.poll(start + Duration::from_millis(120)), None);
        assert_eq!(
            debouncer.poll(start + Duration::from_millis(150)),
            Some(WatchTrigger::Overflow)
        );
        // Subsequent normal event is a Changed trigger again.
        debouncer.record(WatchInput::Path, start + Duration::from_millis(300));
        assert_eq!(
            debouncer.poll(start + Duration::from_millis(400)),
            Some(WatchTrigger::Changed)
        );
    }

    #[test]
    fn ignored_temp_partial_dirs_and_non_images() {
        for ignored in [
            "img.png.tmp",
            "img.jpg.part",
            "img.webp.partial",
            "~$img.png",
            ".hidden.png",
            "$RECYCLE.BIN/foo.png",
            "notes.txt",
            "sidecar.json",
            "folder_without_ext",
            "img.png.crdownload",
            "img.png.swp",
        ] {
            assert!(
                is_ignored_watch_path(Path::new(ignored)),
                "should ignore {ignored}"
            );
        }
        for kept in ["a.png", "B.JPG", "c.jpeg", "d.webp", "sub/e.PNG"] {
            assert!(
                !is_ignored_watch_path(Path::new(kept)),
                "should watch {kept}"
            );
        }
    }

    #[test]
    fn notify_event_classification_handles_overflow_access_and_temp_files() {
        let overflow = Event::new(EventKind::Other).set_flag(Flag::Rescan);
        assert_eq!(classify_notify_event(&overflow), Some(WatchInput::Overflow));
        let access = Event::new(EventKind::Access(notify::event::AccessKind::Read))
            .add_path(PathBuf::from("a.png"));
        assert_eq!(classify_notify_event(&access), None);
        let temp = Event::new(EventKind::Create(notify::event::CreateKind::File))
            .add_path(PathBuf::from("a.png.tmp"));
        assert_eq!(classify_notify_event(&temp), None);
        let create = Event::new(EventKind::Create(notify::event::CreateKind::File))
            .add_path(PathBuf::from("a.png"));
        assert_eq!(classify_notify_event(&create), Some(WatchInput::Path));
    }
}
