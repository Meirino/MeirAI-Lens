# Changelog

All notable changes to MeirAI Lens are documented here. Releases follow the
`0.<GitHub milestone number>.<completed issues on that milestone>` scheme.

## Unreleased

### Added

- **Settings menu shell and typed preferences (M5-01):** open Settings from the
  sidebar gear button or `Ctrl+,`. The dialog has Appearance (theme preference
  and card density), Folders (Add/Rescan/Remove plus root list), and About
  (version, indexed/favorite counts, catalog/cache paths), with focus trapping,
  Escape/backdrop close, and immediate auto-save.
- Typed `AppSettings` preferences now include `theme` with validated theme IDs
  and are saved atomically through `save_settings_cmd`; arbitrary key/value
  writes from the UI were replaced with the typed API.
- Preferences are mirrored in a versioned local-storage snapshot read before
  first paint; legacy `meirai-lens.density` and `meirai-lens.sidebarExpanded`
  keys migrate automatically to the typed store and catalog `settings` table.

### Verification

- `cargo test --workspace`: 69 tests passed (new typed-settings validation and
  round-trip test).
- `npm.cmd run build`: passed.
- `scripts/ui_smoke.py`: 41 checks passed against the release executable,
  including Settings open/close, auto-save, Folders root actions, About, and
  `Ctrl+,` persistence; legacy localStorage migration verified with a CDP probe.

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
