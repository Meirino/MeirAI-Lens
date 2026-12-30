# Phase 0 validation report

Phase 0 is complete. All benchmark measurements below use **real local image folders** opened read-only; no synthetic catalogs are used for benchmarks. Committed screenshots and reproducible repository UI smoke tests use a safe synthetic demo library (21 procedural illustrations); no real collection images are committed.

## Environment and real test data

| | |
| --- | --- |
| OS | Windows 11 Pro (10.0.26100) |
| CPU / RAM | 24 logical CPUs / 31.9 GB |
| Workspace / benchmark disk | C: (SSD) |
| Fast local library | `C:\Users\JJMei\ComfyUI\output` — live AI output folder (1,325 supported images / 2.07 GB at benchmark time; 1,326 when the UI smoke seeded it, 1,327 by the end of testing as new generations arrived) |
| Cold HDD library | `J:\Imagenes\AI Slop` on a 4 TB SATA HDD (ST4000NE001): `anime`, `ComfyUI`, `humans`, `otros`, `robots`, `stable diffusion local` — 22,491 supported images / 42.34 GB |
| SQLite | 3.55.0 (bundled through `rusqlite`) |

Benchmark artifacts live under `bench-out/phase0/`:
`bench-out/phase0/fast/results.json` and `bench-out/phase0/cold-hdd/results.json`. The image folders are never written to.

**Scope note:** The original plan targeted 500k rows. No real library of that size exists locally, and synthetic benchmark data is intentionally excluded, so Phase 0 is validated at 1.3k (fast disk) and 22.5k (cold HDD) real images. The architecture keeps the scale-oriented pieces (WAL, FTS5 prefix indexes, keyset pagination, two-phase pages, bounded queues, capped counts), but 500k latency is not claimed as measured.

## 1. Metadata scan and coverage

| Metric | Fast local (SSD) | Cold HDD (`J:\Imagenes\AI Slop`) |
| --- | ---: | ---: |
| Supported images indexed | 1,325 | 22,491 |
| Source size | 2.07 GB | 42.34 GB |
| Scan wall time | 1.53 s | **319.71 s (5 min 20 s)** |
| Per file | 1.16 ms | 14.22 ms |
| Errors | 0 | 2 |
| Catalog size | 6.1 MB | 65.2 MB |
| Peak working set during scan | 15.14 MB | 87.93 MB |

The cold pass is I/O-bound on the HDD: it parses only metadata chunks and never decodes pixels. The two cold errors are unreadable 489-byte PNG files (`ChatGPT Image 31 mar 2025, 19_09_45.png` and `…21_59_16.png`); they stay in the catalog as `error` rows and do not block the scan.

### Adapter coverage

| Detected source | Fast local | Cold HDD |
| --- | ---: | ---: |
| Automatic1111/Forge-style `parameters` | 1,184 | 11,661 |
| ComfyUI API prompt graph | 140 | 7,587 |
| No normalized metadata | 1 | 3,243 |

| Normalized field | Fast local | Cold HDD |
| --- | ---: | ---: |
| prompt | 1,245 (93.96%) | 19,233 (85.51%) |
| negative prompt | 1,212 (91.47%) | 19,085 (84.86%) |
| model | 1,313 (99.10%) | 19,127 (85.04%) |
| sampler | 1,248 (94.19%) | 19,248 (85.58%) |
| steps | 1,324 (99.92%) | 19,248 (85.58%) |
| CFG scale | 1,324 (99.92%) | 19,118 (85.00%) |
| seed | 1,324 (99.92%) | 19,248 (85.58%) |
| dimensions | 1,325 (100.00%) | 22,489 (99.99%) |

Formats in the cold library: 19,412 PNG + 3,079 JPEG. The 3,243 images without normalized metadata are 2,867 JPEG + 374 PNG, mostly outside the ComfyUI/A1111 output folders (e.g. `humans`, `anime`) where no supported text block is embedded. Within `J:\Imagenes\AI Slop\ComfyUI` (the original 9.9k subset measured earlier in the spike), prompt coverage was **9,893 / 9,897 = 99.96%**, with only 3 ComfyUI custom-node graphs unresolved. Raw metadata for every image remains available through **View raw**.

## 2. Thumbnail pipeline

Pure Rust: `image` decoders + `fast_image_resize` + JPEG encoding. Cards are 512px long-edge JPEG (quality 82); previews are 1600px long-edge JPEG (quality 86). Each run uses a fresh cache directory.

### Worker sweep — fast local library (240-image sample, OS page cache warm after warm-up)

| Workers | Throughput | Source rate | Failed | Cache | Peak working set |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 4 | 146.19 img/s | 229.8 MB/s | 0 | 9.9 MB | 65 MB |
| 6 | 172.40 img/s | 271.0 MB/s | 0 | 9.9 MB | 71 MB |
| 8 | 224.46 img/s | 352.9 MB/s | 0 | 9.9 MB | 90 MB |
| **12** | **293.90 img/s** | **462.0 MB/s** | 0 | 9.9 MB | 110 MB |

### Full fast-local corpus — 12 workers

| Metric | Result |
| --- | --- |
| Images | 1,325 (all supported images, 2.07 GB) |
| Wall time | 4.8 s |
| Throughput | **276.55 images/s · 441.7 MB/s** |
| Completed / failed | 1,325 / 0 |
| Cache | 54.8 MB (≈ 42 KB per thumbnail) |
| Peak working set | 185 MB |
| Previews (48 images, 1600px) | 0.4 s, 128.95 previews/s, 0 failed, 11.4 MB cache |

### Cold HDD sample — 1,200 of 22,491 images, 12 workers

| Metric | Result |
| --- | --- |
| Sampled images | 1,200 (deterministic random sample across the whole `J:\Imagenes\AI Slop` tree) |
| Wall time | 36.1 s |
| Throughput | **33.24 images/s · 67.9 MB/s** |
| Completed / failed | 1,200 / 0 |
| Cache | 52.6 MB (≈ 44 KB per thumbnail) |
| Peak working set (whole cold run) | 324 MB |
| Previews (48 images, 1600px) | 0.4 s, 116.22 previews/s, 0 failed, 9.5 MB cache |

### Interpretation

- **Fast disk:** 12 workers is the throughput and memory sweet spot (294 img/s, 110 MB peak in the sweep; 277 img/s over the full library). Pure Rust is sufficient; `libvips` is not adopted.
- **HDD:** the same code settles at 33 img/s / 68 MB/s — the 4 TB HDD is the bottleneck. Extrapolating the 1,200-image sample, a full 22,491-thumbnail cache would take roughly 11 minutes and about 1 GB. That work is background, resumable (immutable cache files are skipped when present), and visible-first requests jump ahead of the queue.
- **At 500k** the same 42–44 KB thumbnail ratio implies ~21 GB of cache, so a configurable LRU budget is the first Phase 1 scale task. This is an extrapolation, not a measured result.

## 3. Search on real catalogs

Final planner:

- One FTS5 table with `unicode61 remove_diacritics 2` and **`prefix='2 3'`** (schema v2; older catalogs migrate in place by rebuilding FTS only).
- Positive and negative text queries compile into one `(positive) NOT (negative)` FTS expression.
- Ordering by newest/oldest uses keyset cursors. Filter-only/SQL queries drive from the `images` browse indexes; text queries sort only `(id, mtime)` in FTS order and fetch the page's card rows by primary key ("two-phase").
- Filtered/text result counts are lower bounds capped at 1,000 (`totalCapped`, shown as `1,000+` in the UI); plain browse counts are exact. Counting every match was the main avoidable cost found during the spike.
- Relevance sorting remains available in the engine (BM25, offset cursor) but is not exposed in the UI because it must score and sort all matches.

### Cold HDD catalog — 22,491 real rows, DB 65.2 MB

Warm timings inside the benchmark process: 2 warm-ups, 12 iterations per case, page size 120, includes count + page query.

| Case | Query | Matches | p50 | p95 |
| --- | --- | ---: | ---: | ---: |
| browse newest / oldest / page 2 | — | 22,491 exact | 1.00–1.04 ms | 1.08–1.10 ms |
| broad prompt | `masterpiece` | 1,000+ | 5.39 ms | 5.81 ms |
| broad two terms | `masterpiece 1girl` | 1,000+ | 4.21 ms | 4.38 ms |
| prefix typing | `masterp` | 1,000+ | 5.50 ms | 5.73 ms |
| phrase | `"best quality"` | 1,000+ | 5.78 ms | 5.85 ms |
| broad with exclusion | `masterpiece -negative:blurry` | 1,000+ | 3.56 ms | 3.68 ms |
| field + numeric + exclusion | `prompt:"best quality" steps:>=30 -negative:blurry` | 1,000+ | 5.82 ms | 7.04 ms |
| common model | `model:"waiNSFWIllustrious_v140.safetensors"` | 1,000+ | 3.08 ms | 3.22 ms |
| common model + common sampler | `model:"…" sampler:"DPM++ 2M Karras"` | 0 | 2.58 ms | 2.65 ms |
| rare model | `model:"M4RV3LSDUNGEONSNEWV40COMICS_mD40"` | 1 exact | 0.90 ms | 1.12 ms |
| common sampler | `sampler:"DPM++ 2M Karras"` | 1,000+ | 4.96 ms | 5.67 ms |
| numeric | `steps:>=30` | 1,000+ | 0.19 ms | 0.22 ms |
| numeric range | `steps:20..40 cfg:>6.5` | 1,000+ | 5.02 ms | 6.84 ms |
| dimensions | `width:>=1024 height:>=1024` | 1,000+ | 0.57 ms | 0.77 ms |
| favorites (empty fresh catalog) | `is:favorite` | 0 | 4.79 ms | 4.85 ms |

Query plans: browse and dimension/filter queries use `idx_images_browse_new/old` (covering index scan for browse); text queries show `SCAN images_fts … | SEARCH i USING INTEGER PRIMARY KEY | USE TEMP B-TREE FOR ORDER BY` on the ID-only phase. Case folding on the dominant model returned identical 1,000-capped counts for lowercase and uppercase. Every case finishes in **under 8 ms p95** on the full real 22.5k library.

### Fast local catalog — 1,325 real rows, DB 6.1 MB

All 17 cases land between **0.2 ms and 1.9 ms p95**. Representative values: browse 0.27 ms, `masterpiece` 1.18 ms, prefix `masterp` 1.25 ms, `model:"oneObsessionAnima_v30"` (509 exact matches) 1.21 ms, rare model (1 match) 0.59 ms, `steps:>=30` 0.31 ms, dimensions 0.43 ms. Four cases hit the 1,000-result cap (`masterpiece`, `masterp`, `sampler:"Euler a"`, `steps:>=30`), while others report exact counts such as 1,325 browse, 893 phrase matches, 845 two-term matches, 785 dimensions, 509 common model, 456 model+sampler, 35 exclusion matches, 4 numeric-range matches, 2 field-combo matches and 1 rare model.

### What changed after the first spike run

An initial spike run on a temporary synthetic 500k-row catalog exposed real design problems: exact counts, full-row sorts, and prefix queries were far too slow for broad terms. Those synthetic artifacts and the synthetic benchmark code were removed. The fixes kept for the real product are the prefix index, combined positive/negative FTS expression, two-phase ID-only pages, keyset cursors, and capped counts. On real data the resulting latency is 0.2–1.9 ms (fast library) and 0.2–7.0 ms p95 (22.5k cold catalog) — comfortably interactive. Scaling beyond the measured 22.5k is an explicit Phase 1 benchmark task once larger real data exists.

## 4. UI prototype validation

### Navigation decision

**Togglable left sidebar.** Navigation stays in one landmark; the top bar is reserved for search, sort, density, and rescan. Expanded is 248px with labels and lists; collapsed is a 56px icon rail. Below 960px the expanded panel overlays the gallery with a scrim.

### Reference mapping

| Reference / requirement | Implemented |
| --- | --- |
| Reference 2: dark gallery, slim action strip above each card, variable heights | Virtualized masonry on `#101112`; persistent 34px action strip (favorite, reveal, quick look, open externally); no captions by default; flat cards, no heavy chrome. |
| Reference 1: image + inspector, clickable blue values, copy icons, relative dates | Full-screen detail overlay with medium preview, prompt headline, Copy prompt + View raw, copyable metadata rows, click-to-filter links, relative modified/created dates. |
| Raw viewer (“View XML”) | Format-agnostic **View raw** modal, tabs per block, pretty-printed JSON, Copy block, re-read from the original file on demand. |
| Favorites, saved filters | Functional in the prototype; stored in the catalog, separate from image rows. |
| Card customization | S/M/L density implemented; caption fields and the full Display popover remain Phase 1. |

### Automated checks

**Committed library smoke — 33/33 checks passed** (`scripts/ui_smoke.py`, safe synthetic demo library `demo/images/`, 21 procedural PNGs with A1111/ComfyUI metadata):

- All 21 virtualized cards mounted with all 21 thumbnails loaded via `thumb://`.
- Sidebar 248px ↔ 56px; density reflow (193px / 233px / 394px at 1480×940).
- Bilingual search: `nina accion` matches `niña … acción`, `NIÑA ACCIÓN` matches too; `red fox snow` matches the ComfyUI fox prompt; `faro` and prefix `faro atard` match the lighthouse prompt; chips render correctly.
- Saved filter save → clear → apply → delete; favorites toggle and Favorites view (`is:favorite`); unfavorite removes the card immediately.
- Detail overlay on a ComfyUI demo image: 20 metadata rows, preview via `preview://`, complete 109-character prompt copied, raw viewer shows 1,417 characters of embedded graph, Esc closes raw then detail, focus returns to the originating card.
- Keyboard: ArrowRight roving focus, `F` favorite/unfavorite, Space quick look, clicking the quick-look image opens detail, ArrowRight advances quick look (`2 / 21 → 3 / 21`), Esc restores focus.
- Clicking a `model` value applies chip `model:"dreamshaperXL_lightningDPMSDE"`; Gallery nav clears the filter.

**Committed first-run smoke — 8/8 checks passed** (`scripts/ui_first_run_smoke.py`, empty data dir → welcome → `add_root` → scan + thumbnail fill → gallery):

- Welcome screen; no cards before adding.
- Synthetic demo root registered; 21 images indexed; 21 cards mounted; footer `21 images`; sidebar count `21`.
- Scrolled virtualized cards load thumbnails through `thumb://`; source folder still has exactly the same 21 PNGs and no catalog/cache/temp files.

**Real-data UI validation during development:** The same WebView flows were exercised locally against the real libraries before screenshots were switched to safe synthetic fixtures:

- Real fast library (1,326 seeded images at smoke time): 33/33 checks, including 24 mounted cards, exact 509-image model query, 989-character prompt copy, 1,928-character raw metadata, quick look `2 / 509 → 3 / 509`.
- First-run flow on the real fast folder: 8/8 checks; source folder unchanged after scan.
- Cold 22.5k library: initial `22,491 images · 120 loaded` with 27 mounted cards and all thumbnails loaded; scrolling loaded the second keyset page (`240 loaded`, 37 mounted cards); broad and model filters returned `1,000+ images`; no error state.

Screenshots in `docs/assets/` are regenerated from the safe synthetic demo library (`ui-gallery.png`, `ui-gallery-rail.png`, `ui-detail.png`, `ui-raw.png`, `ui-quicklook.png`, `ui-search.png`, `ui-welcome.png`). Real-collection screenshots are intentionally not committed.

## 5. Decisions locked for Phase 1

1. **Stack:** Rust engine crate + SQLite/FTS5 + Tauri 2 + React/TypeScript. No external search server.
2. **Thumbnails:** pure Rust, default 12 workers, 512px/quality-82 cards and 1600px/quality-86 previews. `libvips` remains a measured option only if a future workload becomes CPU-bound on thumbnails.
3. **Search:** FTS5 with `remove_diacritics 2` and `prefix='2 3'`; plain terms cover prompt/model/filename/folder/extras and exclude the negative prompt; final unquoted term is a prefix; no stemming or translation. Two-phase pages for text queries; keyset for newest/oldest; capped lower-bound counts for filtered/text queries; relevance stays engine-only.
4. **Metadata:** header-only parsing, raw on demand, parser version per row. The 3 unresolved ComfyUI graph shapes and sidecar `.txt`/`.json` support are Phase 1 work.
5. **UI:** left sidebar, dark neutral tokens, flat reference cards, overlay inspector and quick look. Keep the two real-data smoke scripts as regression baselines.
6. **Read-only boundary:** only catalog DB, thumbnail/preview cache, logs, and future exports are writable. Favorites, saved filters, and settings survive rescans, offline files, and schema migration.
7. **Schema migration:** v1 catalogs upgrade in place to v2 (FTS prefix index rebuild); covered by an integration test that checks rows and search after migration.

## 6. Limits and follow-ups

- **Cold HDD scan is single-threaded I/O.** 22,491 files took 319.7 s on the HDD vs 1.5 s for 1,325 files on the SSD. Parallel header reads and an incremental-startup policy should be evaluated in Phase 1.
- **Thumbnail cache has no LRU eviction yet.** Real cache cost is ~42–44 KB per thumbnail; Phase 1 needs a configurable budget.
- **Scale beyond 22.5k is unmeasured.** No real 500k library exists and synthetic data is excluded; measure again when a larger real collection is available.
- **Unresolved metadata:** 2 corrupt 489-byte PNGs; 3,243 images without normalized metadata (mostly JPEGs outside the generation folders); 3 ComfyUI custom-node graphs in the original 9.9k subset. Raw blocks stay viewable where present.
- **Prototype UI gaps:** caption customization / full Display popover, Spanish UI localization, file watcher, startup auto-scan policy, root removal UI, export/import, full modal focus trap, strict CSP. The WebView CSP is `null` in Phase 0 because Vite dev + custom protocols are in use.
- **Live fast folder:** `C:\Users\JJMei\ComfyUI\output` grew by one or two PNGs while tests ran; smoke scripts derive counts from the seeded catalog at runtime.

## Reproduce

```powershell
# Engine + integration tests (18 unit + 2 adapter + 2 catalog/migration tests)
cargo test --workspace
npm.cmd run build

# Real benchmarks (read-only roots; all artifacts under bench-out\phase0)
cargo run --release -p meirai-lens-engine --bin meirai-lens-bench -- all `
  --root "C:\Users\JJMei\ComfyUI\output" --out bench-out\phase0\fast `
  --label fast-local --thumb-sample all --sweep-n 240 --preview-n 48
cargo run --release -p meirai-lens-engine --bin meirai-lens-bench -- all `
  --root "J:\Imagenes\AI Slop" --out bench-out\phase0\cold-hdd `
  --label cold-hdd --thumb-sample 1200 --sweep-n 0 --preview-n 48 --workers 12
python scripts\bench_summary.py bench-out\phase0\fast\results.json
python scripts\bench_summary.py bench-out\phase0\cold-hdd\results.json

# UI smokes + synthetic safe screenshots: see README "UI smoke tests (safe synthetic demo data)"
```

## Rebrand to MeirAI Lens (v0.2.0)

The Phase 0 app was rebranded and released as **MeirAI Lens v0.2.0**:

- Product name, window title, sidebar/welcome branding, icon set, docs, commands, env vars, and synthetic screenshots updated.
- Crates/binaries renamed: npm `meirai-lens`, app crate/binary `meirai-lens` (library `meirai_lens_app_lib`), engine `meirai-lens-engine` (library `meirai_lens_engine`), benchmark `meirai-lens-bench` (`crates/engine/src/bin/meirai_lens_bench.rs`), and env vars `MEIRAI_LENS_*`.
- Bundle identifier changed to `com.meirino.meirailens` with a new lens/M icon set.
- **Legacy data migration:** when the new default data directory has no catalog yet, startup copies `catalog.sqlite` (+ WAL/SHM if present) and `cache/` from `%LOCALAPPDATA%\com.aifolderbrowser.app`, leaving the legacy directory untouched and skipping WebView state (`EBWebView`). Verified on this machine: 34,959,360-byte legacy catalog + 6,130 cache files migrated; the migrated catalog opened with 11,225 images and the two legacy roots (`output` 1,328 and `ComfyUI` 9,897). Unit tests cover one-time migration, no-overwrite, and no-legacy-catalog behavior.
- **Tests:** 24 passing (`18` engine unit + `2` adapter fixtures + `2` catalog/FTS migration + `2` legacy app-data migration).
- **UI smokes after rebrand** (safe synthetic demo): library smoke **33/33** and first-run smoke **8/8**, with screenshots refreshed in `docs/assets/`.

## Release executable

Built with `npx.cmd tauri build` (release profile, frontend production bundle embedded; log in `bench-out/rebrand-release-build.log`):

| Artifact | Size |
| --- | ---: |
| `target\release\meirai-lens.exe` | 13,228,544 bytes (12.6 MiB) |
| `target\release\bundle\msi\MeirAI Lens_0.2.0_x64_en-US.msi` | 4,927,488 bytes (4.70 MiB) |
| `target\release\bundle\nsis\MeirAI Lens_0.2.0_x64-setup.exe` | 3,488,530 bytes (3.33 MiB) |

The release executable reports ProductName/FileDescription `MeirAI Lens`, FileVersion/ProductVersion `0.2.0`, CompanyName `Meirino`. It was launched against the seeded safe synthetic demo library and verified over CDP: document title and sidebar brand `MeirAI Lens`, footer `21 images`, 21 mounted cards with all 21 thumbnails loaded through `thumb://`.
