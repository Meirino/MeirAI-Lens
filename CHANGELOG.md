# Changelog

All notable changes to MeirAI Lens are documented here. Releases follow the
`0.<GitHub milestone number>.<completed issues on that milestone>` scheme.

## v0.7.4 — 2027-01-02

**Milestone 6 Phase 1 — immediate performance wins** (GitHub milestone #7,
4 of 8 issues completed: M6-01, M6-02, M6-04, M6-06). Remaining issues:
M6-03 single-pass search, M6-05 incremental masonry, M6-07 optional JPEG
decode experiment, M6-08 final verification/release.

### Added

- **Storage-aware scan tuning (M6-01):** typed `scanProfile` preference
  (`auto` / `ssd` / `hdd`, default `auto`) in `AppSettings` and
  Settings → Appearance. Windows probes each root volume with
  `StorageDeviceSeekPenaltyProperty`: HDD uses **1** metadata-scan worker to
  avoid seek thrash, SSD/unknown keeps **2**. `MEIRAI_LENS_SCAN_WORKERS` still
  overrides for benchmarks/debugging. New `probe-storage` benchmark command.
- **Cached library status + pooled SQLite readers (M6-02):** `AppState` now
  owns a bounded 4-connection query-only `ReadPool` reused by search, detail,
  thumbnail/preview, filters, folder tree, root readback, watcher sync and
  other read commands. `library_status` caches roots/visible counts/favorite
  count keyed by a catalog `library_version`, recomputing only after writes or
  scan completion while layering live `ScanStatus` on top. Frontend polling is
  adaptive: 700 ms while scanning, 1500 ms idle.
- **Idle watcher efficiency (M6-04):** watcher blocks until the next 2 s root
  sync or debounce deadline instead of waking at 10 Hz, and reuses the reader
  pool for root sync / online checks.
- **Conditional cache prune + throttled mtime touches (M6-06):**
  `CacheMaintenance` tracks the last full prune; scans that change nothing skip
  a full prune inside the 300 s window, while startup/resume, root removal,
  changed-fingerprint scans and manual prune still force validation. Visible
  cache hits younger than 60 s skip the write-open `set_modified` call.
- **Performance infographic & diagnostics:** `read_pool_stats_cmd` exposes
  pool opened/checkout counts and status-cache recomputes for local probes;
  `docs/assets/performance-v0.7.4.png` visualizes real-library comparisons
  (`scripts/make_performance_graphic.py`).

### Verification

- `cargo test --workspace`: **78 tests passed** (new tests: scan-profile
  resolver, read-pool reuse, cache-maintenance interval, watcher wait timeout,
  mtime-touch throttling).
- `npm.cmd run build`: passed. `cargo fmt --all -- --check`: clean.
- `scripts/ui_smoke.py`: **46 checks passed** against the v0.7.4 release
  executable (including Auto/SSD/HDD scan profile UI + auto-save).
- `scripts/ui_folders_spoilers_smoke.py`: **15 checks passed**.
- Local idle probe (10 s): read-pool `opened` stayed **3**, status-cache
  recomputes stayed **1** (0 new status DB work while UI polled every 1500 ms);
  only watcher root-sync checkouts increased (5 in 10 s).

### Real-library benchmarks (vs v0.6.7)

| Metric | v0.6.7 | v0.7.4 | Result |
|---|---:|---:|---|
| Storage probe | n/a | C: SSD→2 workers; J: HDD→1 worker | auto detection works |
| Cold HDD fresh scan (1 worker vs 2) | 642.96 s / 28.59 ms/file (22,491 files) | **411.38 s / 17.14 ms/file** (23,999 files) | **-36% wall, -40% ms/file** despite +6.7% files |
| Cold HDD workers (auto) | 2 (default) | **1** for HDD | avoids seek thrash |
| Idle status DB work per 10 s | 700 ms poll → ~14 reader opens + aggregate passes | **0 new connections, 0 status recomputes** | cached + pooled |
| Idle watcher wakeups | ~10/s | **0.5/s** | 20× fewer |
| Fast search p50 (browse / broad text) | 0.22 / 1.25–1.29 ms | 0.22 / 1.24–1.29 ms | unchanged (algorithm untouched; noise) |
| Cold search p50 (browse / broad text) | 1.02–1.07 / 7.45–7.59 ms | 1.01–1.11 / 7.08–7.92 ms | unchanged (algorithm untouched; noise) |
| Prune pass (fast 1,341-file copy) | 16.47 ms | 18.18 ms | same (noise; conditional skip/mtime throttle unit-tested) |
| Folder tree (fast / cold) | 0.32 / 2.91 ms | 0.89 / 6.22 ms | same ms-scale (cold run noise) |

Full graphic: `docs/assets/performance-v0.7.4.png` · history:
`benchmarks/history.csv` (45 rows).

## v0.6.7 — 2027-01-02

**Milestone 5 complete** — Settings, themes & folder visibility (GitHub
milestone #6; all 7 issues M5-01–M5-07 completed).

### Added

- **Settings menu shell and typed preferences (M5-01):** open Settings from the
  sidebar gear button or `Ctrl+,`. The dialog has Appearance (theme picker and
  card density), Folders (Add/Rescan/Remove plus root list), and About
  (version, indexed/favorite counts, catalog/cache paths), with focus trapping,
  Escape/backdrop close, and immediate auto-save.
- Typed `AppSettings` preferences include `theme` with validated theme IDs and
  are saved atomically through `save_settings_cmd`; arbitrary key/value writes
  from the UI were replaced with the typed API. Preferences are mirrored in a
  versioned local-storage snapshot read before first paint; legacy
  `meirai-lens.density`/`meirai-lens.sidebarExpanded` keys migrate
  automatically.
- **14 explicit CSS themes (M5-02):** Catppuccin Latte/Mocha, Solarized
  Light/Dark, Rosé Pine Dawn/Main, Gruvbox Light/Dark, Tokyo Night Day/Night,
  GitHub Light/Dark and Nord Snow Storm/Polar Night. Settings → Appearance
  shows the grouped family picker with exact chart-colour previews; theme
  switching updates `data-theme`/CSS variables only and persists immediately.
  All hardcoded UI colours were moved to theme tokens.
- **Schema v4 hidden-folder and spoiler model (M5-03):**
  `hidden_folders(root_id, rel_path, created_at)` with root cascade,
  `images.hidden`/`images.spoiled`, hidden-aware browse indexes and covering
  `(root_id, missing, folder, hidden)` visibility index. Hide/unhide support
  recursive root-relative subtrees, nested explicit rules (child stays hidden
  after parent unhide), normalised paths, preserve metadata/favorites/caches,
  and scans inherit hidden state for new files.
- **Hidden-folder filtering (M5-04):** gallery/search/FTS queries, result
  counts, favorite count, root counts, card/detail/source lookups and the
  background thumbnail queue exclude hidden rows while preserving favorites,
  metadata and cached thumbnails for instant unhide.
- **Settings → Folders hidden-subfolder UI (M5-05):** Settings opens a lazily
  fetched root/subfolder tree with direct/rolled-up visible and hidden counts,
  search filter, collapse/expand, nested inherited-hidden state, per-folder
  eye toggles, refresh, and **Show all** reset. Hiding cancels queued
  thumbnail jobs while keeping cached files, updates gallery/search/Favorites/
  counts live, and unhide restores without rescan; root Add/Remove/Rescan stay
  available.
- **Spoiler blur UI (M5-06):** new EyeOff toggle in every card action strip
  persists `spoiled`; spoiled images render blurred in gallery cards, detail
  overlay and quick look with a temporary session reveal (click / Reveal
  spoiler) that never clears the persisted flag. Unspoil restores normal
  rendering; CSS-only blur leaves thumbnails/cache keys untouched.
- **Benchmarks/docs (M5-07):** `migrate-catalog`, `hide-folder`,
  `folder-tree` and `search-bench --plans` benchmark commands;
  `scripts/ui_folders_spoilers_smoke.py` UI coverage; benchmark history now 41
  rows with `migrate_ms`, `hide_ms`, `unhide_ms`, `folder_tree_ms` columns.

### Verification

- `cargo test --workspace`: **73 tests passed** (including 4
  `folder_visibility` tests covering v3→v4 migration, recursive/nested rules,
  scan inheritance, thumbnail-queue filtering, folder tree/ancestors/Show all,
  spoiler persistence and root cleanup).
- `npm.cmd run build`: passed. `cargo fmt --all -- --check`: clean.
- `scripts/ui_smoke.py`: **44 checks passed** (Settings, 14 themes exact chart
  tokens/persistence, density, root actions, About).
- `scripts/ui_folders_spoilers_smoke.py`: **15 checks passed** against the
  release executable (tree expand/collapse, hide/unhide live gallery
  update, search exclusion, inherited child state, nested rule persistence,
  Show all, spoiler card/quick-look/detail blur, temporary reveal, unspoil).

### Real-library final benchmarks (copies of real catalogs)

- **v3→v4 migration:** fast 1,341-image catalog **13.83 ms** (6.2→6.4 MB);
  cold 22,491-image catalog **104.37 ms** (67.0→69.3 MB, including covering
  folder-visibility index).
- **Hide/unhide:** fast `Persona` (265 images) **7.88 / 8.21 ms**; cold
  `stable diffusion local` (9,351 images) **245.18 / 253.19 ms**; cold
  `ComfyUI/Persona` (2,915 images) **82.63 / 80.72 ms**. No FTS or file I/O;
  cached thumbnails retained.
- **Settings folder tree (`list_folder_tree`):** fast **0.32 ms** (1 root, 21
  folders); cold **2.91 ms** (1 root, 64 folders). The covering
  `(root_id, missing, folder, hidden)` index reduced the cold fetch from an
  initial 308 ms scan to ~3 ms.
- **Search vs M1-14 (`search-bench` reruns):**
  - Fast: browse p50 0.22 ms (was 0.19), broad text 1.25–1.29 ms (was 1.03),
    common model 1.27–1.33 ms, rare model 0.63–0.65 ms.
  - Cold: browse p50 1.02–1.07 ms (was 0.89), broad text 7.45–7.59 ms
    (was 6.66–6.81), common model 3.40–3.55 ms (was 3.04–3.05), rare model
    0.85–0.90 ms (was 0.87).
  - Browse/filter plans use `idx_images_browse_old_visible`; text keeps the
    two-phase FTS plan. The `hidden=0` predicate adds ~0.6–0.9 ms cold broad
    text overhead but remains single-digit ms.
- **Spoiled-card scroll (21 demo cards, all spoiled, 1.4 s rAF sample):**
  normal 232 frames avg **6.06 ms**, p95 6.20 ms; all-spoiled 231 frames avg
  **6.09 ms**, p95 6.20 ms (single max 13.90 ms) — CSS blur is effectively
  free at this scale.

## v0.2.15 — 2026-12-30

### Added

- **Live folder removal:** each folder in the sidebar now has a Remove button
  that opens a confirmation dialog showing the full path, indexed image count,
  and a clear warning that original files on disk are never modified while the
  folder's catalog rows, favorites and cached thumbnails are removed.
- Removal is atomic in SQLite: favorites, images (firing the FTS delete trigger
  and keeping the search index consistent), and the root row are deleted in one
  transaction; other roots, saved filters and settings stay untouched.
- Scan coordination: removal is refused while a scan is running, and new or
  watcher-triggered scans cannot start during removal. The UI disables folder
  actions while scanning/removing and shows the backend error in the dialog if
  a watcher scan races a click.
- Thumbnail queue cleanup: queued/backoff jobs for removed images are dropped,
  in-flight renders discard outputs for removed images, and orphaned
  thumbnail/preview cache files are pruned in the background. No restart is
  required.
- UI refresh: overlays close, image URL caches clear, viewport cache protection
  resets, and the gallery/search view and status reload immediately; removing
  the last folder shows the welcome screen.
- Benchmark subcommand `meirai-lens-bench remove-root --db <catalog.sqlite>
  [--root-id N]`. Measured on copies of the real catalogs: **71.19 ms** for
  1,341 images (fast SSD catalog) and **1,102.12 ms** for 22,491 images (cold
  HDD catalog, including FTS cleanup); removal runs off the UI thread.

### Verification

- `cargo test --workspace`: 68 tests passed (new root-removal test verifies
  catalog, favorites, FTS integrity, other-root preservation, untouched files,
  saved filters, and clean re-add; thumbnail unit test verifies queued,
  in-flight, visible and failure cleanup for removed images).
- `npm.cmd run build`: passed.
- `cargo fmt --all -- --check`: clean.

## v0.2.14 — 2026-12-30

**Phase 1 complete** — Milestone 1 (Indexing, cache & generator origin),
GitHub milestone #2, all 14 issues completed (#10–#23).

### Added

- **Bounded parallel metadata scan (M1-07):** ordered walker + bounded `IoPool`
  (default 2 workers, `MEIRAI_LENS_SCAN_WORKERS` / `--scan-workers`), single
  SQLite writer, 200-file batched transactions, unchanged-row header skip,
  worker-count-invariant ordering, and preserved missing-file reconciliation.
- **Low-priority parser backfill (M1-08):** `backfill_stale_metadata` reparses
  stale `parser_version` rows headers-only in small committed batches, resumes
  after interruption, preserves IDs/user data/cache keys, and pauses for scans
  or visible thumbnail/preview I/O.
- **Catalog-first startup (M1-09):** UI renders the existing catalog before
  `startup_ready` starts a background incremental scan after first paint;
  gallery remains interactive while scanning progress is shown non-blocking.
- **Debounced filesystem watcher (M1-10):** recursive `notify` watcher with
  700 ms quiet-window burst coalescing (`MEIRAI_LENS_WATCH_DEBOUNCE_MS`),
  temp/partial/non-image filtering, silent offline-root handling, overflow →
  incremental rescan, and low-priority watcher scans paused during visible
  preview/thumbnail I/O. New/changed files appear without pressing Rescan.
- **Configurable LRU cache budget (M1-13):** thumbnail/preview cache budget
  (default 2 GiB, `MEIRAI_LENS_CACHE_BUDGET_MB`), mtime-based usage tracking,
  prune to 90% target with hysteresis, protection for in-flight and current
  viewport IDs, orphan cache cleanup, and `prune-cache` benchmark command.
  Fast real-cache prune timing: 16.47 ms under budget (1,341 files / 55.33 MB);
  179.95 ms for a 1 MiB over-budget copy removing 1,322 LRU files down to
  919,249 bytes.
- **Milestone 1 benchmark report (M1-14):** `docs/phase-1-report.md` updated
  with Phase 0 comparisons, worker sweep, unchanged-start timings, generator
  coverage, queue build, prune timing, and search regression results.

### Changed / Fixed

- `PARSER_VERSION` stays at 3; stale rows are now handled by the background
  backfill rather than synchronously during the startup scan.
- Thumbnail cache pruning uses file mtime as persistent LRU recency; visible
  requests touch cache hits while background enqueues do not.
- Frontend gallery reports viewport IDs for cache protection and refreshes
  reliably after fast watcher-triggered scans that complete between polls.

### Verification

- `cargo test --workspace`: 66 tests passed.
- `npm.cmd run build`: passed.
- `cargo fmt --all -- --check`: clean.
- Local release executable rebuilt for v0.2.14.

### Earlier releases

## v0.2.8 — 2026-12-30

Milestone 1 progress release (GitHub milestone #2, 8 completed issues:
#10, #11, #12, #13, #14, #15, #20, #21).

### Added

- **`generator:<value>` search filter (M1-05):** exact indexed SQL predicate
  (`i.generator = ?`, `i.generator != ?` for negation) for `openai`,
  `google_gemini`, `xai`, `comfyui`, `automatic1111`, `invokeai`, `novelai`,
  `fooocus`, `unknown_ai_claim`, and `unknown`. Unknown values return a helpful
  search error; generator fields are not added to FTS5 or card captions.
- **Generator inspector row (M1-05):** the detail inspector shows a
  `generated_with` metadata row with human-readable origin and confidence
  (`OpenAI · Heuristic`) and a tooltip containing confidence and evidence.
  The raw metadata viewer is unchanged.
- **Phase 1 real-library audit (M1-06):** `docs/phase-1-report.md` records
  generator/confidence counts for the real fast SSD and cold HDD libraries,
  including uncertainties and fixture-only status for origins without real
  samples.

### Changed / Fixed

- **C2PA vendor matching (M1-06 audit finding):** real ChatGPT PNG manifests
  glue vendor strings to printable CBOR length bytes (`dnamejOpenAI API`,
  `dnamegChatGPT...`), so C2PA cloud matching now uses substring matching while
  rejecting random `^XAI` certificate bytes; Microsoft `Bing Image Creator`
  manifests classify as `unknown_ai_claim`.
- **Parser version 3:** existing catalogs reclassify generator fields on the
  next scan (metadata-only backfill; thumbnails untouched).

### Earlier in this series

- **v0.2.6 — 2026-12-30:** Milestone 1 progress release (6 completed issues).
  Phase 1 baseline metrics (M1-01), generator metadata container readers for
  PNG/JPEG/WebP C2PA/XMP/EXIF (M1-02), lightweight generator-origin classifier
  (M1-03), schema v3 generator fields/index with metadata-only backfill
  (M1-04), thumbnail error-row skipping with retry backoff and startup queue
  resume (M1-11, M1-12), and `windows-sys` 0.101.0 (PR #52).

### Verification

- `cargo test --workspace`: 54 tests passed.
- `npm.cmd run build`: passed.
- `cargo fmt --all -- --check`: clean.
