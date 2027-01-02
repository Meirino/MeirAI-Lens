# Benchmark history

`benchmarks/history.csv` is the tracked ledger of performance benchmark runs for MeirAI Lens. It complements the narrative reports:

- `docs/phase-0-report.md` — Phase 0 benchmarks and decisions
- `docs/phase-1-baseline.md` — Phase 1 baseline, M1-02 before/after, and reproduction commands
- `benchmarks/history.csv` — one row per benchmark run/command for easy comparison over time

Raw `results.json` and log files are **not committed**; they live under the ignored `bench-out/` directory and are referenced by the `raw_results` column. On a fresh clone, regenerate them with the commands below.

## Benchmarks are real-data only

All runs use local image folders opened read-only; no synthetic catalogs or generated benchmark images are used.

| Library | Path | Disk | Notes |
| --- | --- | --- | --- |
| `fast_ssd` | `C:\Users\JJMei\ComfyUI\output` | SSD | Live AI output folder; grew from 1,325 → 1,334 → 1,339 images during Phase 0/1. Always record `image_count` when comparing runs. |
| `cold_hdd` | `J:\Imagenes\AI Slop` | SATA HDD | ~22.5k images / 42.34 GB; HDD thumbnail benchmarks use a deterministic 1,200-image sample. |

## CSV columns

Every row has the same columns. Leave a field blank when that metric was not measured for that run; do not use `0` to mean "not measured".

| Column | Unit / meaning |
| --- | --- |
| `run_id` | Unique row identifier, e.g. `phase1-after-m1-02-fast-2026-12-30` |
| `date_utc` | ISO-8601 UTC timestamp (`YYYY-MM-DDTHH:MM:SSZ`) or date when only the day is known |
| `commit` | Git commit whose code/results the run represents |
| `tag` | Release tag if applicable (e.g. `v0.2.6`) |
| `app_version` | `Cargo.toml` / package version used for the run |
| `parser_version` | `PARSER_VERSION` in `crates/engine/src/metadata.rs` |
| `label` | Benchmark `--label` or descriptive run label |
| `kind` | `all`, `seed-app`, `scan-sweep`, `queue-build`, `cache-prune`, `schema-migration`, `hide-folder`, `folder-tree`, `search-bench`, or `tti` (`scan-sweep` is a fresh `seed-app --no-thumbs --scan-workers N` metadata scan used for worker-count comparison; `cache-prune` is `meirai-lens-bench prune-cache`; `schema-migration` is `meirai-lens-bench migrate-catalog`; `hide-folder` is `meirai-lens-bench hide-folder`/`--unhide`; `folder-tree` is `meirai-lens-bench folder-tree`; `search-bench` is `meirai-lens-bench search-bench --plans`) |
| `library` | `fast_ssd` or `cold_hdd` |
| `disk` | `ssd` or `hdd` |
| `image_count` | Supported images seen by the run |
| `size_gb` | Source image bytes in GB |
| `scan_seconds` | Fresh metadata scan wall time (`all` or fresh `seed-app`) or warm scan time for warm rows |
| `scan_ms_per_file` | Metadata scan milliseconds per file |
| `warm_unchanged_ms` | Warm unchanged scan (`0 indexed`, all rows unchanged) in ms |
| `queue_build_fresh_ms` | `queue-build` startup queue rebuild with a fresh/empty cache in ms |
| `queue_build_cached_ms` | `queue-build` startup queue rebuild with all cache files present in ms |
| `catalog_mb` | Catalog size in MB |
| `thumb_workers` | Thumbnail worker count |
| `thumb_img_per_s` | Thumbnail throughput in images/s (`all` full/sample run) |
| `thumb_elapsed_s` | Thumbnail run wall time in seconds |
| `thumb_cache_mb` | Thumbnail cache size in MB |
| `preview_img_per_s` | Preview throughput in images/s (48-image preview sample) |
| `search_browse_p50_ms` | `browse_newest` search p50 in ms |
| `search_text_p50_ms` | `text_broad_masterpiece` (broad text search) p50 in ms |
| `search_text_p95_ms` | `text_broad_masterpiece` p95 in ms |
| `tti_s` | Time-to-interactive: first gallery cards rendered in the release app over CDP, in seconds (median where multiple probes exist; range in `notes`) |
| `prune_ms` | Cache prune pass wall time in ms (`cache-prune` rows; see `notes` for scanned/removed counts and budget) |
| `migrate_ms` | Catalog schema v3→v4 migration wall time in ms (`schema-migration` rows; see `notes` for catalog size change) |
| `hide_ms` | Time to hide a subfolder subtree in ms (`hide-folder` rows; see `notes` for image count) |
| `unhide_ms` | Time to unhide that same subfolder subtree in ms (`hide-folder` rows) |
| `folder_tree_ms` | Settings → Folders tree query time in ms (`folder-tree` rows; covers grouped visible/hidden counts and rules) |
| `notes` | Run-specific caveats and measurement details |
| `raw_results` | Local path to `results.json` or log under `bench-out/` |

`all` runs also include worker sweeps, 17 search cases with query plans, metadata coverage, and memory metrics in `results.json`; the CSV keeps a compact comparable summary. Use `scripts/bench_summary.py <results.json>` to print the full summary.

## Seeded history rows

The initial ledger records the existing real-data baselines:

- **Phase 0** (`798b64f`, app `0.1.0`, parser `1`): `fast_ssd` and `cold_hdd` `all` runs.
- **Phase 1 baseline** (`3fb9ba4`, app `0.2.0`, parser `1`): `fast_ssd` and `cold_hdd` `all` runs before M1-02.
- **After M1-02** (`3fb9ba4`): `fast_ssd` and `cold_hdd` `all` runs after container metadata readers.
- **Phase 1 seed/warm/queue/TTI**: fresh and warm `seed-app` scans (fast/cold), `queue-build` fresh/cached (fast) and fresh (cold), and release-app TTI probes (fast/cold).
- **M1-07/M1-09 scan pipeline** (`b708f5b`, app `0.2.8`, parser `3`): `scan-sweep` worker sweep on fast SSD (1/2/4/6/8 workers) and cold HDD (2/4 sweep, final 2-worker chunked pass), unchanged-start scan rows for both libraries, and a new fast `all` run at the default 2 scan workers. The cold HDD rows are intentionally marked mixed/seek-thrash in `notes`; see `docs/phase-1-report.md` for the full comparison.
- **M1-13/M1-14 Phase 1 final** (`979068a`, tag `v0.2.14`, app `0.2.14`, parser `3`): final fast/cold `all` runs (generator coverage, search, thumbnails), unchanged-start rows, queue-build fresh/cached, and `cache-prune` timings under budget (16.47 ms) and an over-budget 1 MiB copy (179.95 ms). `docs/phase-1-report.md` has the full comparison and the HDD/search regression notes.
- **Milestone 5 final** (`v0.6.7`, app `0.6.7`, parser `3`): real-catalog copy runs for schema v3→v4 migration (fast 13.83 ms / cold 104.37 ms), recursive hide/unhide (fast `Persona` 265 images 7.88/8.21 ms; cold `stable diffusion local` 9,351 images 245.18/253.19 ms; cold `ComfyUI/Persona` 2,915 images 82.63/80.72 ms), Settings folder-tree fetch (fast 0.32 ms / cold 2.91 ms with the covering `(root_id, missing, folder, hidden)` index), search-before/after comparisons, and spoiled-card scroll frame timing in `CHANGELOG.md`. No FTS or user-file I/O during hide/unhide.
- **Milestone 6 Phase 1** (`v0.7.4`, app `0.7.4`, parser `3`): HDD auto-profile scan (1 worker) on real `J:\Imagenes\AI Slop`: **411.38 s / 17.14 ms/file** for 23,999 files vs v0.6.7 2-worker 642.96 s / 28.59 ms/file for 22,491 files (-36% wall / -40% per file despite +6.7% files). Storage probe: C: SSD→2 workers, J: HDD→1. Search-bench four-run ranges unchanged (fast browse 0.22 / broad text 1.24–1.29 ms; cold browse 1.01–1.11 / broad text 7.08–7.92 ms); prune pass 18.18 ms (16.47 ms M1-14). Idle 10 s probe: 0 new reader connections / 0 status cache recomputes (pool opened=3 constant). Graphic: `docs/assets/performance-v0.7.4.png`.

## Adding a new run

1. Build the benchmark binary:

   ```powershell
   cargo build --release -p meirai-lens-engine --bin meirai-lens-bench
   ```

2. Run the fast and/or cold benchmark from the repository root (writes under `bench-out/`):

   ```powershell
   .\target\release\meirai-lens-bench.exe all --root "C:\Users\JJMei\ComfyUI\output" `
     --out bench-out\phase1-baseline\fast --label phase1-baseline-fast --thumb-sample all --sweep-n 240 --preview-n 48

   .\target\release\meirai-lens-bench.exe all --root "J:\Imagenes\AI Slop" `
     --out bench-out\phase1-baseline\cold-hdd --label phase1-baseline-cold-hdd --thumb-sample 1200 --sweep-n 0 --preview-n 48 --workers 12
   ```

   Optionally measure warm unchanged scans, queue rebuild, and TTI using the commands in `docs/phase-1-baseline.md`.

3. Add one new row per run/command to `benchmarks/history.csv` (append only; do not edit prior rows). Use a new `run_id` such as `<phase>-<label>-<YYYY-MM-DD>`. Copy numbers from `results.json` / logs; use the same failure/warm-cache caveats in `notes`. Keep `raw_results` relative to the repo root.

4. For a release comparison, also update the narrative under `docs/` and link the relevant rows.

## Comparison caveats

- **Page cache matters.** The fast SSD `all` run after M1-02 took 1.47 s vs 4.65 s baseline because the second pass was page-cache warm; that is not a pure code speedup. Note whether a run is cold or warm.
- **HDD repeat passes** can also benefit from OS page cache; the cold library is 42.34 GB vs 31.9 GB RAM, but a run repeated minutes later is not pristine cold. Treat deltas as no-regression evidence unless cache state is controlled.
- **Library growth changes counts.** Use `image_count` and per-file/throughput metrics; do not compare raw total scan time across different image counts without noting the growth.
- **Thumbnail sample size differs** between fast (full corpus) and cold (1,200-image sample); use `thumb_img_per_s` and `notes`.
- **TTI is manual:** release executable over CDP measuring first rendered cards; background thumbnail building continues after cards appear. The measurement is not yet scripted in the repository.
- **No CI gate yet:** benchmarks are local-only and there is no automatic threshold failure. The final Milestone 1 before/after benchmark/report is tracked in issue #23 (M1-14); `generator:` search timing is not yet a dedicated `meirai-lens-bench` case.
