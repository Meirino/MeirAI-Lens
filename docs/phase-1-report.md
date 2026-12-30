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
