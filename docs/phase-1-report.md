# Phase 1 report

## Generator origin audit on real libraries (M1-06)

Date: 2026-12-30. This audit is read-only and uses the two **real** local
libraries; no synthetic catalogs or synthetic sample images are counted.

| Library | Path | Visible rows | Catalog |
| --- | --- | ---: | --- |
| Fast SSD | `C:\Users\JJMei\ComfyUI\output` | 1,339 | `bench-out/phase1-baseline/fast-data/catalog.sqlite` (schema v3, parser v3) |
| Cold HDD | `J:\Imagenes\AI Slop` | 22,491 | `bench-out/phase1-baseline/cold-data/catalog.sqlite` (schema v3, parser v3) |

Method: built the release benchmark binary with the current classifier,
migrated/backfilled the existing Phase 1 catalogs with
`meirai-lens-bench seed-app --no-thumbs` (read-only header pass over the real
folders), and counted rows with:

```sql
SELECT generator, generator_confidence, COUNT(*)
FROM images WHERE missing = 0
GROUP BY 1, 2
ORDER BY 3 DESC;
```

The fast library grew slightly since the M1-01 baseline (1,334 → 1,339 live
output images); the cold library is unchanged at 22,491.

### Counts by generator and confidence

| Generator | Confidence | Fast SSD | Share | Cold HDD | Share |
| --- | --- | ---: | ---: | ---: | ---: |
| `automatic1111` | `strong` | 1,198 | 89.47% | 11,661 | 51.85% |
| `comfyui` | `strong` | 140 | 10.46% | 7,587 | 33.73% |
| `unknown_ai_claim` | `heuristic` | 0 | 0.00% | 2,864 | 12.73% |
| `unknown` | `none` | 1 | 0.07% | 345 | 1.53% |
| `openai` | `heuristic` | 0 | 0.00% | 34 | 0.15% |
| `google_gemini` | — | 0 | 0.00% | 0 | 0.00% |
| `xai` | — | 0 | 0.00% | 0 | 0.00% |
| `invokeai` / `novelai` / `fooocus` | — | 0 | 0.00% | 0 | 0.00% |
| **Total** | | **1,339** | **100%** | **22,491** | **100%** |

### Confidence totals

| Confidence | Fast SSD | Share | Cold HDD | Share |
| --- | ---: | ---: | ---: | ---: |
| `strong` | 1,338 | 99.93% | 19,248 | 85.58% |
| `heuristic` | 0 | 0.00% | 2,898 | 12.89% |
| `none` | 1 | 0.07% | 345 | 1.53% |

### What the counts mean

- **Fast SSD (1,339):** 100% of classified rows are local tools from direct
  adapter metadata — 1,198 Automatic1111/Forge `parameters` rows and 140
  ComfyUI API prompt graphs. One row has no generation metadata (`unknown` /
  `none`).
- **Cold HDD local tools (19,248 = 85.58%):** 11,661 Automatic1111/Forge rows
  and 7,587 ComfyUI rows, all `strong` from direct parameters/graph adapters.
- **OpenAI (34 = 0.15%, `heuristic`):** all 34 are real `ChatGPT Image ... .png`
  files from March/April 2025 whose PNG `caBX` C2PA manifests name
  `OpenAI API` / `ChatGPT` (with `GPT-4o` softwareAgent and `trainedAlgorithmicMedia`
  action). They are classified through the C2PA preview rule, so confidence is
  `heuristic` (C2PA signatures are not verified). The M1-06 audit caught that
  the original whole-token matcher missed these real manifests because
  printable CBOR length bytes glue onto vendor names (`dnamejOpenAI API`,
  `dnamegChatGPT...`). C2PA vendor matching was relaxed to substring matching
  for this reason, and `PARSER_VERSION` was bumped to 3 so existing catalogs
  reclassify on the next scan.
- **`unknown_ai_claim` (2,864 = 12.73%, `heuristic`):** all are JPEGs with a
  Microsoft C2PA manifest whose action names `Bing Image Creator` and
  description says `AI Generated Image` (claim generator
  `Microsoft Responsible AI/1.0`). Bing Image Creator is a recognized AI claim
  but is not one of the normalized origin names, so it maps to
  `unknown_ai_claim`.
- **xAI false positive fixed during the audit:** one Microsoft Bing JPEG's C2PA
  certificate bytes contained the random printable run `^XAI`, which the old
  token rule misclassified as `xai`. C2PA now accepts only canonical `xAI`,
  `x.ai`, or `grok` and rejects random `^XAI`-style certificate bytes; the file
  is now correctly `unknown_ai_claim` (Bing Image Creator). There are **no real
  xAI/Grok samples** in either library.
- **`unknown` / `none` (345 = 1.53%):** 343 rows with no usable generator
  metadata (340 PNG + 3 JPEG, e.g. plain images and DALL·E-named files whose
  embedded metadata carries no C2PA/XMP/EXIF generator fields) plus the 2
  unreadable 489-byte PNG error rows that remain in the catalog.

### Fixture-tested only / request for real samples

The following detectors have **no real samples** in either local library and
are covered by hand-built fixtures only:

- **Google Gemini / Imagen** (`google_gemini`) — C2PA, XMP CreatorTool/Software,
  and direct-field fixtures only; **real Gemini/Imagen samples requested**.
- **xAI / Grok** (`xai`) — C2PA and XMP fixtures only (the one apparent real hit
  was the `^XAI` certificate-byte false positive above); **real Grok/xAI samples
  requested**.
- **InvokeAI, NovelAI, Fooocus** — adapter/structured-field fixtures only; no
  real samples in these two libraries.
- **Local Automatic1111 and ComfyUI** detectors are backed by real samples
  (1,198 + 140 fast; 11,661 + 7,587 cold) and fixtures.

### Uncertainties

- C2PA signatures are never verified; every C2PA-derived origin is
  `heuristic`. The 34 OpenAI rows are a metadata claim, not a cryptographic
  authenticity guarantee.
- C2PA previews are printable-string scans of CBOR/JUMBF bytes; a vendor token
  inside free-form manifest ingredient text could theoretically cause a
  heuristic match. Direct metadata (adapter source, XMP/EXIF/CreatorTool/
  Software fields) always wins over C2PA.
- Filenames and prompt text are never used for origin classification. For
  example, `DALL·E 2023-...png` files on the cold HDD without embedded C2PA/XMP
  generator fields remain `unknown` rather than being guessed from the name.
- `unknown` includes offline/unreadable files and images whose metadata was
  stripped; absence of evidence is reported as `unknown` / `none`, not as a
  likely vendor.

Reproduction artifacts (not committed; regenerate with the commands in
`docs/phase-1-baseline.md` and the SQL above):
`bench-out/phase1-baseline/audit-fast.log` and
`bench-out/phase1-baseline/audit-cold.log`.

## Milestone 1 scan pipeline (M1-07, M1-08, M1-09)

### M1-07 — Bounded parallel metadata scan

Implemented in `crates/engine/src/index.rs`:

- The ordered directory walker stays on the caller thread. A persistent bounded
  `IoPool` runs one I/O task per file: `stat` the file, compare its
  `(size, mtime)` fingerprint with the existing catalog row, and only for
  new/changed files read the header and extract metadata/generator origin.
  Unchanged rows never open the file; stale parser-version rows are also left
  for M1-08's separate metadata backfill.
- Worker results are stitched back into walker order before writing, so image
  IDs and enumeration order are identical for any worker count. The caller
  thread remains the single SQLite writer, committing one transaction per
  200-file batch; `temp.scan_seen` missing-file reconciliation is unchanged.
- `ScanOptions { io_workers }` / `scan_root_with_options` allow per-scan
  configuration; CLI `--scan-workers N` and Tauri env
  `MEIRAI_LENS_SCAN_WORKERS` expose it. Default: **2** workers.

Fresh catalog scan worker sweep (real libraries, read-only; fast run on
`C:\Users\JJMei\ComfyUI\output`, 1,341 images / 2.08 GB; cold run on
`J:\Imagenes\AI Slop`, 22,491 images / 42.34 GB with 2 unreadable PNG error
rows). All runs were fresh catalogs via
`meirai-lens-bench seed-app --no-thumbs --scan-workers N`:

| Library | Workers | Dispatch | Scan seconds | ms/file | Indexed / errors |
| --- | ---: | --- | ---: | ---: | --- |
| Fast SSD (1,341) | 1 | final chunked pool | 1.516 | 1.13 | 1,341 / 0 |
| Fast SSD (1,341) | 2 | final chunked pool | 1.131 | 0.84 | 1,341 / 0 |
| Fast SSD (1,341) | 4 | final chunked pool | 0.974 | 0.73 | 1,341 / 0 |
| Fast SSD (1,341) | 6 | final chunked pool | 0.855 | 0.64 | 1,341 / 0 |
| Fast SSD (1,341) | 8 | final chunked pool | 0.843 | 0.63 | 1,341 / 0 |
| Cold HDD (22,491) | 2 | per-file pool (sweep) | 589.982 | 26.23 | 22,491 / 2 |
| Cold HDD (22,491) | 4 | per-file pool (sweep) | 703.604 | 31.28 | 22,491 / 2 |
| Cold HDD (22,491) | 2 | final chunked pool | 654.530 | 29.10 | 22,491 / 2 |
| Cold HDD (22,491) | 6 / 8 | not run on HDD | — | — | 4 workers already regressed HDD ~19%; higher concurrency was not pursued |

Fast SSD results (warm filesystem cache, final chunked-dispatch code, fresh
catalogs): 1 worker 1.52 s, **2 workers 1.13 s**, 4 workers 0.97 s, 6 workers
0.86 s, 8 workers 0.84 s (1,341 files). The first post-build 2-worker pass was
slower (2.6 s) due to cold file cache, showing how much cache state matters.

**Chosen worker count: 2.** Two workers give the bulk of the SSD benefit over
the single-reader baseline (1.52 s → 1.13 s, ~25%) while limiting extra random
readers; 4/6/8 workers improve SSD only another ~14–25% but progressively hurt
spinning HDD seek behaviour (cold HDD sweep: 2 workers 590.0 s, 4 workers
703.6 s, and the final chunked 2-worker pass 654.5 s against a 319.7 s
single-reader Phase 0 baseline). The engine keeps the count configurable;
spinning-disk users should set `MEIRAI_LENS_SCAN_WORKERS=1` to disable parallel
file I/O entirely. The cold HDD result is intentionally reported as **mixed**:
parallel queue depth helps SSD but causes seek thrash on one SATA HDD. If a
future pass needs HDD parity, the next mitigation is an adaptive default based
on device seek-penalty (or per-root worker selection).

Compare with previous cold scans: Phase 0 single-reader baseline **319.71 s**;
Phase 1 baseline (1,334/22,491) **222.28 s**; after M1-02 **205.73 s**. The
older cold passes were also subject to OS page-cache variance (see
`docs/phase-1-baseline.md`), so the cold HDD worker sweep below is best read as
a worker-scaling/seek-thrash warning, not a pristine cold-cache benchmark.

A new fast `all` run at the default 2 scan workers (1,341 images / 2.09 GiB,
`bench-out/m1-07/fast-all/results.json`) recorded: metadata scan 2.63 s (fresh
catalog, run right after the release build), catalog 6.2 MB, peak scan memory
16.9 MB; full thumbnail corpus 277.2 img/s in 4.84 s, 55.3 MB cache, 0 failed;
previews 132.5 img/s; search browse p50 0.18 ms and broad text p50/p95
1.02/1.03 ms. Against the Phase 1 baseline (1,334 images): thumbnails 257.5 →
277.2 img/s, previews 123.0 → 132.5 img/s, browse 0.24 → 0.18 ms, broad text
1.44 → 1.02 ms; no search/thumbnail regression. The fast metadata scan number
is page-cache sensitive (baseline 4.65 s cold-ish, 1.47 s warm, then 1.13 s
fresh-catalog worker sweep warm); compare alongside the sweep table rather than
in isolation. The cold HDD full `all` suite was not rerun because its scan
alone takes ~11 minutes with the parallel pool; the cold scan benchmark above
and the unchanged-start timing cover M1-07/M1-09 for that library.

### M1-08 — Low-priority background parser-version backfill

- `index::backfill_stale_metadata(conn, roots, options, control)` finds rows
  with `parser_version < PARSER_VERSION` (`missing=0`) in id order and re-reads
  only headers. Rows are updated in place with an explicit `UPDATE` (identity,
  path, size/mtime, favorites, filters, settings, and thumbnail cache keys are
  untouched). Small committed batches (20 rows, 1 I/O worker by default) make
  the pass resumable: rows updated by earlier batches carry the current parser
  version, and processing stops on app exit so the next launch continues with
  the remaining stale rows.
- `control` returns `Continue` / `Pause` / `Stop` before each batch. The Tauri
  `afb-backfill` thread waits for first paint, pauses while a catalog scan is
  running or any visible `ensure_thumbnail` / `ensure_preview` I/O is active
  (`ui_io_busy`), and runs with one worker; resume-on-launch is automatic.
- Files whose fingerprint changed or whose root is offline are skipped and
  left for the normal incremental scan (they remain stale and are retried
  later).
- Tests (`crates/engine/tests/scan_pipeline.rs`): all stale rows reparsed after
  a parser bump, IDs/favorites preserved, 10 thumbnail/preview cache files keep
  identical bytes/count (no regeneration/deletion), a pass interrupted after
  the first batch resumes after reopening the catalog, Pause is honored, and
  changed/missing files are left for the normal scan.

### M1-09 — Catalog-first startup with background incremental scan

- The Tauri setup no longer starts a filesystem scan before the window loads.
  The existing catalog is opened and served immediately via `open_reader`;
  the frontend loads and paints the first gallery/welcome frame, then after
  `requestAnimationFrame` calls `startup_ready`. That command starts the
  background incremental scan (unless `MEIRAI_LENS_NO_AUTOSCAN=1`) and releases
  the backfill thread. There is no blocking modal and no blank first paint.
- `run_scan_cycle` updates the existing `ScanStatus` as before, so scanning
  progress remains visible in the non-blocking header status while the gallery
  stays interactive. Unchanged rows skip header reads (fingerprint check only),
  and parser-version catch-up happens in the M1-08 background pass rather than
  during the startup scan.
- `startup_ready` is idempotent (safe under React StrictMode) and `MEIRAI_LENS_NO_AUTOSCAN=1`
  still suppresses the automatic scan for seeded tests.
- Local CDP probe (debug app, seeded 22,491-row cold catalog): 27 gallery
  cards were already rendered at **1.74 s** while `library_status` reported
  `scan.running=true`, `phase="scanning"`, `message="Scanning folders"` and
  `totalImages=22491`; there was no blank first paint or blocking modal.

Unchanged-start scan timings (existing catalog, parser version current, default
2 scan I/O workers, zero header reads; all 1,341 / 22,491 rows unchanged):

| Library | Unchanged-start scan |
| --- | ---: |
| Fast SSD (1,341 rows) | 56 ms |
| Cold HDD (22,491 rows, warm OS metadata cache) | 635 ms |

These are `seed-app --no-thumbs` warm-start timings; the earlier Phase 1
single-reader baseline was 18 ms fast / 197 ms cold on smaller/older catalogs.
The new path performs explicit path `fs::metadata` + fingerprint DB checks in
the worker pool (the old warm number benefited from `DirEntry` cached metadata
and no worker dispatch), but it still skips every file header/pixel read and
remains sub-second for 22.5k rows. The catalog-first UI does not block on this
scan: it renders the first gallery page from SQLite before `startup_ready`
triggers the background pass, and scanning status/progress is shown
non-blockingly while the user can browse, search, and open images.

### M1-10 — Debounced filesystem watcher

- `crates/engine/src/watcher.rs` uses `notify` (ReadDirectoryChangesW on
  Windows) with recursive `WatchSet` root synchronization. `WatchDebouncer`
  (default quiet window 700 ms, env `MEIRAI_LENS_WATCH_DEBOUNCE_MS`) coalesces
  event bursts into one `WatchTrigger::Changed`; `Flag::Rescan`/overflow
  notices become a sticky `WatchTrigger::Overflow`, which the Tauri watcher
  thread handles with the same incremental rescan path.
- Temp/partial files (`.tmp`, `.temp`, `.part`, `.partial`, `.crdownload`,
  `.download`, `.swp`, `.lock`, leading `.`/`~`/`$`), non-image files,
  ignored directories (`.git`, `node_modules`, `$RECYCLE.BIN`, etc.) and
  `AccessKind` events are filtered out before they reach the debouncer.
- Offline roots are skipped silently by `sync_roots` (checked with
  `is_dir()`); watch/unwatch failures and native watcher errors are swallowed
  so a root going offline causes neither an event storm nor an error. Root
  sets are re-synced every 2 s, so newly added/removed/restored roots are
  handled.
- The watcher thread starts after first paint, and before triggering a scan it
  waits until no visible thumbnail/preview I/O (`ui_io_busy`) or other scan is
  active; it discards/coalesces events during the wait. The triggered scan is
  the existing background incremental scan (`scan_root` skips unchanged row
  headers via the worker pool).
- The UI status polling treats a completed scan as dirty even if it started
  and finished between 700 ms polls (by comparing idle indexed/error totals),
  clears thumbnail URL caches and reloads the gallery, so both new and changed
  files become visible without pressing Rescan.
- Tests: `watcher.rs` unit tests cover debounce/coalescing, sticky overflow,
  ignored temp/partial/non-image paths, and event classification;
  `crates/engine/tests/watcher_fs.rs` verifies real recursive notifications on
  Windows, offline-root skipping, ignored temp files, burst coalescing, and
  restoring a root after it goes offline.

### M1-13 — Configurable LRU thumbnail/preview cache budget

- `ThumbService` now has a byte budget (`DEFAULT_CACHE_BUDGET_BYTES = 2 GiB`,
  env `MEIRAI_LENS_CACHE_BUDGET_MB` default 2048; API
  `with_cache_budget` / `set_cache_budget_bytes`). The default holds the full
  22.5k thumbnail cache (~1 GB) with headroom.
- Usage is tracked persistently by cache-file mtime: new renders create a
  fresh mtime, and visible `ensure_thumbnail`/`ensure_preview` cache hits touch
  mtime; background enqueues do not refresh recency.
- `ThumbService::prune_cache(valid_paths)` first removes orphan `.jpg` cache
  files (stale fingerprint/deleted row when `valid_paths` is supplied), then,
  only when total valid bytes exceed the budget, removes least-recently-used
  files oldest-first until usage drops to `CACHE_PRUNE_TARGET_PERCENT` (90%)
  of the budget (hysteresis — no pruning while under budget).
- Protection: queued/in-flight job destinations from the service state and all
  files whose image ID is in the current viewport (`set_visible_ids`, fed by
  the frontend's debounced `onVisibleChange` -> Tauri `set_visible_images`) are
  never evicted. Tauri runs `prune_cache_with_catalog` after queue resume/scan
  drain, using current catalog fingerprints as the valid path set.
- Tests: `crates/engine/tests/cache_budget.rs` covers default budget sizing,
  over-budget pruning to target, protected visible file, regeneration on
  demand, hysteresis/no-op second pass, and orphan cleanup; a `thumbs.rs`
  unit test verifies in-flight + visible protection even while over budget.
- **Prune timing** (fast real cache, 1,341 images, seed-app cache 55.33 MB /
  1,341 files):
  - Under 2 GiB budget (scan only, no evictions): **16.47 ms**.
  - 1 MiB budget on a copy: **179.95 ms**, removed 1,322 LRU files
    (57,094,806 bytes), remaining 19 files / 919,249 bytes (target 0.9 MiB).
  Reproduce with `meirai-lens-bench prune-cache --db <catalog> --cache <dir>
  [--budget-mb N]`.

### M1-14 — Milestone 1 benchmark comparison

Final Phase 1 runs on the real libraries with the v0.2.14 build (parser v3,
schema v3, default 2 scan I/O workers, default 2 GiB cache budget). Commands
and raw artifacts live under `bench-out/m1-14/` and are summarized in
`benchmarks/history.csv`.

| Metric | Phase 0 baseline | Phase 1 final (v0.2.14) | Verdict |
| --- | ---: | ---: | --- |
| Fast SSD rows / size | 1,325 / 2.07 GiB | 1,341 / 2.09 GiB | live folder grew |
| Cold HDD rows / size | 22,491 / 42.34 GiB | 22,491 / 42.34 GiB | unchanged |
| Fast fresh metadata scan (`all`, 2 workers) | 1.53 s (1,325) / 4.65 s (Phase 1 baseline) | 2.80 s (1,341) | mixed/page-cache sensitive (fresh run after build; worker sweep warm 2w = 1.13 s) |
| Cold HDD fresh metadata scan (`all`, 2 workers) | 319.71 s | 642.96 s (28.59 ms/file) | **worsened** vs single-reader baseline; HDD seek thrash with 2 workers (M1-07 note) |
| Fast warm unchanged scan | n/a (Phase 0; 18 ms M1-01) | 37–60 ms | slower than old cached-`DirEntry` path, still skips all header reads |
| Cold HDD warm unchanged scan | n/a (Phase 0; 197 ms M1-01) | 388 ms | slower than old cached-`DirEntry` path, still skips all header reads |
| Fast full thumbnail corpus | 276.5 img/s, 4.79 s, 54.8 MB | 280.9 img/s, 4.77 s, 55.3 MB | **same / slightly improved** |
| Cold HDD 1,200-image thumbnail sample | 33.2 img/s, 36.1 s, 52.6 MB | 33.1 img/s, 36.24 s, 52.6 MB | **same** |
| Fast preview sample (48) | 128.9 img/s | 131.0 img/s | **same / slightly improved** |
| Cold preview sample (48) | 116.2 img/s | 117.9 img/s | **same** (M1-07 run was 134.8; noise) |
| Fast search browse p50 | 0.20 ms | 0.19 ms | **same / slightly improved** |
| Fast broad text p50 / p95 | 1.06 / 1.18 ms | 1.03 / 1.07 ms | **slightly improved** |
| Cold search browse p50 | 1.03 ms | 0.89 ms (0.85–0.89 across reruns) | **improved** |
| Cold broad text p50 / p95 | 5.39 / 5.81 ms | 6.66–6.81 / 6.77–7.19 ms (two reruns; 9.46/9.66 first `all` pass) | **worsened ~1.3–1.4 ms p50** vs Phase 0; catalog grew 65.2 → 67.1 MB |
| Queue build fresh / cached (fast, 1 worker) | not measured (M1-01 55.47 / 42.46 ms) | 50.06 / 43.97 ms | **same / slightly improved** |
| Prune scan under 2 GiB budget | n/a | 16.47 ms | 1,341 files / 55.33 MB, 0 removed |
| Prune over budget (1 MiB copy) | n/a | 179.95 ms | 1,322 LRU files removed; 19 files / 919,249 B remain |
| Fast generator coverage (`all` catalog) | n/a | 1,200 automatic1111, 140 comfyui, 1 unknown | strong 1,340 / none 1 |
| Cold generator coverage (`all` catalog) | n/a | 11,661 automatic1111, 7,587 comfyui, 2,864 unknown_ai_claim, 345 unknown, 34 openai | strong 19,248 / heuristic 2,898 / none 345 |

**M1-14 takeaways:** thumbnail cache/resume, queue-build, prune timing, fast
search, fast previews, fast scans and generator coverage are healthy; the
1,341-image fast library grew slightly (+0.07 GiB) while cold rows stayed
22,491. The clear regressions are on the **spinning HDD metadata scan**
(642.96 s vs 319.71 s Phase 0 / 205.73 s after M1-02) because the parallel
2-worker scan causes seek thrash, and on **cold broad-text search** p50/p95
(+~1.3–1.4 ms; 65.2 → 67.1 MB catalog, no search code change in M1-10/M1-13).
Warm unchanged scans are sub-second on both libraries and avoid all header
reads, though explicit path-stat workers are slower than the old cached-dir
18/197 ms path; cold HDD users can set `MEIRAI_LENS_SCAN_WORKERS=1` to avoid
parallel seek thrash. Catalog size increased from 65.2 → 67.1 MB due to
Phase 1 generator columns/index and schema metadata. No numeric regression
thresholds were recorded in Phase 0/1 issues; these deltas are reported
explicitly for M1-14 follow-up.

Benchmark artifacts: `bench-out/m1-14/fast-all/results.json`,
`bench-out/m1-14/cold-all/results.json`, `bench-out/m1-14/fast-search.log`,
`cold-search-{1,2}.log`, `queue-*.log`, `prune-{under,over}.log`,
`warm-{fast,cold}.log`; history rows appended in `benchmarks/history.csv`.
