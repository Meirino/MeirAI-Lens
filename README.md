# MeirAI Lens

A fast, local-first, **read-only** desktop browser for AI-generated images. It recursively indexes multiple folders, reads generation metadata straight from each file, and lets you search prompts and structured fields without uploading anything or modifying your images.

This repository contains **MeirAI Lens v0.7.4** (Milestone 6 Phase 1 — performance wins): Milestone 5 complete plus HDD-aware scanning, cached library status with pooled SQLite readers, idle watcher efficiency and conditional prune/mtime throttling. Phase 0, Phase 1, live folder removal, Settings, 14 explicit themes, hidden-subfolder management, spoiler blur and schema v4 filtering are all included in a packaged Windows desktop app with a Rust engine and a Tauri 2 + React UI.

![v0.7.4 performance infographic](docs/assets/performance-v0.7.4.png)

- **Benchmarks** run read-only against real local libraries: `C:\Users\JJMei\ComfyUI\output` (1,325 supported images, 2.07 GB, fast SSD) and `J:\Imagenes\AI Slop` (22,491 supported images, 42.34 GB, cold HDD). No synthetic catalogs are used for benchmark measurements.
- **Committed screenshots and UI smoke tests** use a safe synthetic demo library (`demo/images/`, 21 procedural illustrations with realistic metadata). No real collection images or screenshots are published in this repository.

The measured results and Phase 0 decisions live in [docs/phase-0-report.md](docs/phase-0-report.md). Phase 1 baseline metrics and generator-metadata container support are recorded in [docs/phase-1-baseline.md](docs/phase-1-baseline.md), the real-library generator-origin audit is in [docs/phase-1-report.md](docs/phase-1-report.md), the generator-origin classifier precedence rules are in [docs/generator-origin.md](docs/generator-origin.md), and thumbnail error backoff/startup resume behavior is documented in [docs/thumbnail-queue.md](docs/thumbnail-queue.md). Release notes live in [CHANGELOG.md](CHANGELOG.md), and the tracked benchmark history is in [benchmarks/history.csv](benchmarks/history.csv) with notes in [benchmarks/README.md](benchmarks/README.md).

![Gallery](docs/assets/ui-gallery.png)

| Detail overlay | Quick look |
| --- | --- |
| ![Detail](docs/assets/ui-detail.png) | ![Quick look](docs/assets/ui-quicklook.png) |

More screenshots: [collapsed navigation rail](docs/assets/ui-gallery-rail.png) · [search with chips](docs/assets/ui-search.png) · [raw metadata viewer](docs/assets/ui-raw.png) · [welcome screen](docs/assets/ui-welcome.png).

## What works now

- **Read-only recursive scanning** of multiple roots for PNG, JPEG, and WebP with incremental rescans, stable IDs, missing-file reconciliation, and batched SQLite writes.
- **Metadata adapters:** Automatic1111/Forge/SD.Next `parameters`, ComfyUI API prompt graphs (linked text primitives, ControlNet wrappers, Image Saver sliders, Flux `SamplerCustomAdvanced`/`BasicGuider`), InvokeAI JSON, NovelAI JSON, Fooocus-style JSON in EXIF comments, generic JSON fallback. Raw EXIF/XMP/PNG text blocks remain available in the raw viewer; normalized extraction from XMP is not implemented yet.
- **SQLite + FTS5 search** with a safe query parser, Spanish/English accent- and case-folding, prefix-as-you-type accelerated by FTS5 prefix indexes (`prefix='2 3'`), quoted phrases, exclusions, numeric/date ranges, `is:favorite`, clickable field filters, keyset pagination, and two-phase selective pages. Filtered/text result counts are capped at 1,000 (`1,000+` in the UI); plain browse counts stay exact.
- **Bounded thumbnail/preview pipeline:** pure-Rust decode, SIMD resize, JPEG cache keyed by content fingerprint, 12-worker default, low-priority background fill with high-priority visible-first requests, cache-scoped `thumb://` and `preview://` URI schemes.
- **Togglable left navigation** (248px expanded / 56px icon rail) with Gallery, Favorites, saved filters, and folder roots.
- **Live folder removal:** sidebar Remove button with a confirmation dialog; atomically removes that root's catalog rows, favorites, FTS entries and cached thumbnails without touching original files, scanning races, or restarting. Refused while a scan is active.
- **Settings menu (M5-01):** gear button or `Ctrl+,` opens an auto-saving Settings dialog with Appearance (theme picker and card density), Folders (Add, Rescan, Remove plus root list), and About (version, counts, catalog/cache paths). Typed preferences persist in the catalog `settings` table with a local boot mirror; legacy local density/sidebar keys migrate automatically.
- **14 explicit themes (M5-02):** Catppuccin Latte/Mocha, Solarized Light/Dark, Rosé Pine Dawn/Main, Gruvbox Light/Dark, Tokyo Night Day/Night, GitHub Light/Dark, and Nord Snow Storm/Polar Night, defined from the approved reference chart via CSS variables and applied in Settings → Appearance without backend work.
- **Schema v4 visibility model (M5-03/M5-04):** hidden-folder rules (`hidden_folders`, recursive root-relative subfolders, nested-rule safe) and per-image `spoiled` flags; hide/unhide updates image visibility in one transaction without FTS or file I/O, while scans inherit hidden state for new files. Hidden images stay indexed/metadata/favorites/cache preserved but are excluded from gallery/search/Favorites/counts and background thumbnail jobs. A covering `(root_id, missing, folder, hidden)` index makes Settings folder-tree fetch ms-scale.
- **Settings → Folders subfolder management (M5-05):** lazily fetched root/subfolder tree with visible/hidden counts, filter, expand/collapse, inherited-hidden state, eye toggles, refresh, and **Show all** reset. Hiding cancels queued thumbnail jobs (cached files stay), updates gallery/search/Favorites/counts live, and unhide restores without rescan; root Add/Remove/Rescan are in the same section.
- **Spoiler blur (M5-06):** EyeOff button on each card toggles persisted `spoiled`; blurred gallery thumbnails, detail preview and quick look show a temporary session reveal (click or Reveal spoiler) without clearing the flag. CSS-only blur does not change thumbnails or cache keys.
- **Phase 1 performance (M6-01/02/04/06, v0.7.4):** typed Auto/Fast SSD/Spinning HDD scan profile with Windows seek-penalty detection (HDD auto uses 1 reader; real cold HDD scan 642.96 s → 411.38 s with more files scanned); 4-connection reader pool + catalog-version-cached `library_status` (idle 10 s probe: 0 new connections, 0 status recomputes) with 700 ms scanning / 1500 ms idle polling; watcher blocks until sync/debounce (10 → 0.5 wakeups/s); unchanged scans skip full prune inside 300 s and recent cache hits (<60 s) skip write-mtime touches.
- **Reference-style virtualized masonry cards** with a persistent action strip (favorite, spoiler, reveal in Explorer, quick look, open in default app), deterministic card heights, roving keyboard focus, and S/M/L density.
- **Detail overlay** with a computed 1600px preview, prompt headline, Copy prompt, View raw (re-read from the original file), copyable metadata rows, clickable filter values, and prev/next navigation.
- **Quick look** image-only overlay with prefetched neighbours.
- **Favorites** (`is:favorite`) and **saved filter bookmarks** stored locally in the catalog. Images are never written to.
- **Real-data benchmark harness** (`meirai-lens-bench`) for cold/warm metadata scans, metadata coverage, worker sweeps, thumbnail/preview throughput and memory, and per-catalog search latency and query plans.
- **Safe demo fixture generator** (`scripts/make_demo_images.py`) producing 21 synthetic illustrations for screenshots and reproducible UI checks.

### Phase 0 prototype limits

The UI is a validation prototype, not a finished Phase 1 build:

- Full card customization (captions/fields beyond S/M/L density) and the complete Display popover are deferred.
- Spanish **interface** strings are deferred; Spanish/English search folding is implemented and unit-tested.
- Export/import of favorites, saved filters, and settings is deferred.
- Only Windows has been built and tested.
- File management features are intentionally absent: no image delete, rename, tag editing, drag-out, or metadata write-back. Removing a folder only removes it from the MeirAI Lens catalog.

## Stack

| Layer | Choice |
| --- | --- |
| Engine | Rust (`crates/engine`, no Tauri dependency) |
| Catalog/search | SQLite (bundled via `rusqlite`) in WAL mode + FTS5 |
| Thumbnails | `image` decoders + `fast_image_resize` + JPEG encoding, bounded priority worker pool |
| Shell | Tauri 2 + `tauri-plugin-dialog` |
| UI | React 19 + TypeScript + Vite 8, plain CSS, custom virtualized masonry |

## Getting started

Requirements: Rust 1.92+, Node 22+, WebView2 on Windows. On PowerShell use `npm.cmd` / `npx.cmd`.

```powershell
npm.cmd install
npm.cmd run tauri dev
```

On first launch, choose **Add image folder** and pick a directory of AI images. The folder picker accepts PNG/JPEG/WebP files at any depth. The release executable is produced by `npx.cmd tauri build --no-bundle` (see Commands).

Useful environment variables for development and testing:

| Variable | Purpose |
| --- | --- |
| `MEIRAI_LENS_DATA_DIR` | Override the catalog/cache directory (defaults to the app's local data directory). |
| `MEIRAI_LENS_INITIAL_ROOT` | Add a root automatically when the catalog is empty. |
| `MEIRAI_LENS_NO_AUTOSCAN=1` | Skip the automatic startup rescan (useful for seeded test data). |
| `MEIRAI_LENS_THUMB_WORKERS` | Override the thumbnail worker count (default 12, chosen by the Phase 0 sweep). |
| `MEIRAI_LENS_SCAN_WORKERS` | Override the bounded metadata-scan I/O worker count (default 2; see benchmarks/history.csv for the 2/4/6/8-worker sweep). |
| `MEIRAI_LENS_CACHE_BUDGET_MB` | Thumbnail/preview cache budget in MiB (default 2048 = 2 GiB; LRU prune aims for 90% after an over-budget pass). |
| `MEIRAI_LENS_WATCH_DEBOUNCE_MS` | Filesystem watcher quiet window in ms (default 700; 50–60000 accepted). |
| `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9222` | Enable CDP for the automated UI smoke tests. |

The catalog and thumbnail cache are stored outside image folders. Nothing inside a selected root is ever opened for writing.

### MeirAI Lens rebrand (v0.2.0)

- Product name, window title, sidebar/welcome branding, icon set, documentation, and synthetic screenshots are **MeirAI Lens**.
- Rust crates/packages and binaries are renamed: npm `meirai-lens`, app crate/binary `meirai-lens` (library `meirai_lens_app_lib`), engine `meirai-lens-engine` (library `meirai_lens_engine`), benchmark binary `meirai-lens-bench`.
- The Tauri bundle identifier changed from `com.aifolderbrowser.app` to `com.meirino.meirailens`. On first launch with the new default data directory, MeirAI Lens copies an existing legacy `catalog.sqlite` and `cache/` from `%LOCALAPPDATA%\com.aifolderbrowser.app` when the new catalog does not exist. The legacy directory is left untouched as a backup; WebView state (`EBWebView`) is not copied.
- Environment variables use the `MEIRAI_LENS_*` prefix (old `AFB_*` names are no longer read).
- Because the installer identity changed, uninstall any pre-rebrand 0.1.0 dev build before installing 0.2.0.

### Built executable

`npx.cmd tauri build` produces (v0.7.4):

- `target\release\meirai-lens.exe` — release executable
- `target\release\bundle\msi\MeirAI Lens_0.7.4_x64_en-US.msi` — MSI installer
- `target\release\bundle\nsis\MeirAI Lens_0.7.4_x64-setup.exe` — NSIS installer

See [docs/phase-0-report.md](docs/phase-0-report.md) for the verified launch evidence and measured benchmark results.

## Commands

| Command | What it does |
| --- | --- |
| `npm.cmd run build` | Type-check the frontend and build the production bundle. |
| `npm.cmd run tauri dev` | Run the desktop prototype with Vite. |
| `npx.cmd tauri build --no-bundle` | Build the release executable at `target\release\meirai-lens.exe`. |
| `npx.cmd tauri build` | Build the release executable and Windows installers (NSIS/MSI). |
| `npx.cmd tauri build --debug --no-bundle` | Build the debug executable at `target\debug\meirai-lens.exe`. |
| `cargo test --workspace` | 78 tests: 28 engine unit (including scan-profile resolver), 5 Tauri app tests (legacy migration, reader-pool reuse, cache-maintenance interval, watcher timeout), 2 adapter-fixture, 3 catalog/FTS-migration/typed-settings tests, 4 folder-visibility/folder-tree/spoiler/v3→v4-migration tests, 7 generator-metadata container fixtures, 11 generator-origin classifier tests, 3 schema-migration/backfill tests, 3 parallel-scan/parser-backfill tests, 7 thumbnail-queue/backoff/startup-resume tests (incl. mtime throttle), 2 cache-budget/orphan-cleanup tests, 2 real-filesystem watcher tests, 1 root-removal/FTS-cleanup test; plus app compile checks. |
| `cargo run --release -p meirai-lens-engine --bin meirai-lens-bench -- seed-app --root <dir> --data-dir <dir> --workers 12` | Read-only scan of a real folder into a catalog + thumbnail cache. |
| `cargo run --release -p meirai-lens-engine --bin meirai-lens-bench -- queue-build --db <catalog.sqlite> --cache <dir> --workers 1` | Measure startup thumbnail-queue rebuild time for an existing catalog (fresh vs cached). |
| `cargo run --release -p meirai-lens-engine --bin meirai-lens-bench -- probe-storage --path <dir>` | Probe Windows seek-penalty (HDD vs SSD) and resolved scan worker counts. |

### Phase 0 real-data benchmarks

```powershell
# 1. Fast local library (SSD): full suite
cargo run --release -p meirai-lens-engine --bin meirai-lens-bench -- all `
  --root "C:\Users\JJMei\ComfyUI\output" --out bench-out\phase0\fast `
  --label fast-local --thumb-sample all --sweep-n 240 --preview-n 48

# 2. Cold HDD library: full metadata scan + 1,200-image thumbnail sample + search
cargo run --release -p meirai-lens-engine --bin meirai-lens-bench -- all `
  --root "J:\Imagenes\AI Slop" --out bench-out\phase0\cold-hdd `
  --label cold-hdd --thumb-sample 1200 --sweep-n 0 --preview-n 48 --workers 12

# Human-readable summary
python scripts\bench_summary.py bench-out\phase0\fast\results.json
python scripts\bench_summary.py bench-out\phase0\cold-hdd\results.json
```

The benchmark opens the source folders read-only and writes everything under `bench-out/`. Worker sweeps run on the fast library; the HDD run uses the chosen 12 workers so OS page-cache effects from a sweep do not distort the cold measurement.

### UI smoke tests (safe synthetic demo data)

Prerequisites: `python -m pip install -r requirements-dev.txt` (Pillow for the demo generator, websocket-client for `scripts/cdp.py`).

```powershell
cargo build --release -p meirai-lens-engine --bin meirai-lens-bench
python scripts\make_demo_images.py
npx.cmd tauri build --debug --no-bundle

# --- Library smoke (46 checks, screenshots written to docs\assets) ---
Remove-Item -Recurse -Force bench-out\demo-smoke-data -ErrorAction SilentlyContinue
.\target\release\meirai-lens-bench.exe seed-app --root "$PWD\demo\images" --data-dir bench-out\demo-smoke-data --workers 6
$env:MEIRAI_LENS_DATA_DIR = "$PWD\bench-out\demo-smoke-data"
$env:MEIRAI_LENS_NO_AUTOSCAN = "1"
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=9222"
Start-Process .\target\debug\meirai-lens.exe
Start-Sleep -Seconds 4
python scripts\ui_smoke.py
Stop-Process -Name meirai-lens -ErrorAction SilentlyContinue

# --- First-run smoke (welcome -> add_root -> scan -> gallery) ---
Remove-Item -Recurse -Force bench-out\ui-first-run-data -ErrorAction SilentlyContinue
$env:MEIRAI_LENS_DATA_DIR = "$PWD\bench-out\ui-first-run-data"
$env:MEIRAI_LENS_NO_AUTOSCAN = "1"
Start-Process .\target\debug\meirai-lens.exe
Start-Sleep -Seconds 4
python scripts\ui_first_run_smoke.py
Stop-Process -Name meirai-lens -ErrorAction SilentlyContinue

# --- Hidden-folder + spoiler UI smoke (15 checks; 5-image subfolder fixture) ---
# Copy 5 demo PNGs into <root>\root.png, keep\a.png, hide\b.png, hide\deep\c.png, hide2\d.png,
# seed-app <root> into bench-out\folder-smoke-data, launch the release/debug app with that
# data dir + MEIRAI_LENS_NO_AUTOSCAN=1 + CDP port 9222, then run:
python scripts\ui_folders_spoilers_smoke.py
Stop-Process -Name meirai-lens -ErrorAction SilentlyContinue
```

`demo/images/` is regenerated deterministically by `scripts/make_demo_images.py`. During Phase 0 development the same UI flows were also exercised locally against the real fast library (1,326 images) and the cold 22.5k library; those real screenshots are intentionally not committed. `scripts/cdp.py` is a small Chrome DevTools Protocol helper for ad-hoc UI checks.

## Project layout

```text
crates/engine/              Rust engine (no UI dependencies)
  src/metadata.rs           Container readers + metadata adapters
  src/db.rs                 SQLite schema, FTS5 triggers, migrations, roots/favorites/settings
  src/index.rs              Recursive scan/reconciliation, raw metadata on demand
  src/search.rs             Safe query parser + FTS5/SQL compiler and planner
  src/thumbs.rs             Resize/encode cache + priority worker service
  src/bin/meirai_lens_bench.rs   Real-data benchmark harness
  tests/adapters.rs         Synthetic fixture coverage + read-only invariant
  tests/catalog.rs          Offline/restore persistence + v1→v2 FTS migration tests
src-tauri/                  Thin Tauri 2 shell: commands, scan lifecycle, URI protocols
src/                        React UI: masonry gallery, cards, overlays, sidebar, top bar
scripts/                    Demo generator, CDP helper, bench summary, UI smoke tests
demo/images/                Safe synthetic demo fixtures for screenshots and UI checks
docs/                       Phase 0 report and synthetic-demo screenshots
```

The tiny PNG fixtures inside `crates/engine/tests` are hand-crafted metadata-parser test inputs; they are not used as benchmark or UI data.

## Search syntax

| Example | Meaning |
| --- | --- |
| `prompt:"red fox" snow` | Phrase restricted to prompt, plus a free term. |
| `nina accion` / `niña acción` | Accent- and case-insensitive matching (FTS `remove_diacritics 2`). |
| `model:sdxl sampler:euler steps:>=30` | Field text tokens + numeric filter. |
| `cfg:>6.5 width:>=1024 height:>=1024` | Numeric comparisons; ranges use `20..40`. |
| `seed:123456789` | Exact numeric or text seed match. |
| `is:favorite` | Only favorites; combine with any other terms. |
| `-negative:blurry` | Exclude rows whose negative prompt matches. |
| `after:2025-01-01 before:2025-06-30` | File-modified date range (UTC). |
| `folder:personajes/2025 file:dragon` | Folder/filename token filters. |

Plain terms search prompt, model, filename, folder, and selected searchable extras (prompt weighted highest). Negative prompts are searched explicitly with `negative:`. The final unquoted term is treated as a prefix while typing. Unknown fields and malformed values produce an inline error instead of being passed raw to SQLite.

Filtered/text result counts are lower bounds capped at 1,000 (shown as `1,000+`); the library total remains exact. Plain browse counts are exact.

## License

This project is licensed under the GNU General Public License v3.0 only (GPL-3.0-only). See [LICENSE](LICENSE).
