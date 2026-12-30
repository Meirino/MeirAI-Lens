# Phase 1 baseline (M1-01) and generator-metadata container readers (M1-02)

Baseline captured before Phase 1 indexing work, on the same two **real** local libraries used in Phase 0 (read-only; no synthetic catalogs). All raw benchmark artifacts live under `bench-out/phase1-baseline/` (not committed). The `cargo`/UI measurements below are from the release benchmark binary (`meirai-lens-bench`) and the release app on Windows 11 Pro (24 logical CPUs, 31.9 GB RAM, C: SSD, 4 TB SATA HDD `J:`).

| Library | Path | Images | Size | Disk |
| --- | --- | ---: | ---: | --- |
| Fast local | `C:\Users\JJMei\ComfyUI\output` | 1,334 | 2.08 GB | SSD |
| Cold HDD | `J:\Imagenes\AI Slop` | 22,491 | 42.34 GB | SATA HDD |

## M1-01 baseline metrics

| Metric | Fast SSD | Cold HDD |
| --- | ---: | ---: |
| Full fresh metadata scan (`all`, new catalog) | 4.65 s (3.48 ms/file) | 222.28 s (9.88 ms/file) |
| Full fresh scan, warm OS page cache (`seed-app`, new catalog) | 1.478 s | 204.13 s (separate fresh `seed-app` pass minutes after `all`) |
| Warm unchanged startup scan (`seed-app` on existing catalog) | 18 ms (0 indexed, 1,334 unchanged) | 197 ms (0 indexed, 22,491 unchanged) |
| Time-to-interactive (warm catalog, release app, CDP first cards) | 0.52-1.06 s (3 runs) | 0.53-0.84 s (3 runs; cards render while autoscan/thumb queue runs) |
| Background queue build, fresh cache (1 worker, enqueue only) | 55.47 ms (1,334 queued) | 933.34 ms (22,491 queued) |
| Background queue build, fully cached (1 worker, enqueue only) | 42.46 ms (0 queued, 1,334 skipped) | not run (full 22k thumbnail cache not generated for baseline) |
| Thumbnail cache after full seed | 55.06 MB / 1,334 files (~42 KB each) | 52.6 MB for 1,200-image sample (~44 KB each); full cache not generated (~1 GB extrapolated) |
| Catalog size | 6.5 MB | 65.2 MB (65.3 MB after M1-02) |
| Errors | 0 | 2 (unreadable 489-byte PNGs, kept as error rows) |
| Peak working set during metadata scan | 15.2 MB | 88.2 MB |

Notes:
- TTI was measured by launching `target\release\meirai-lens.exe` against the seeded `fast-data` catalog (`MEIRAI_LENS_DATA_DIR`, autoscan enabled, WebView2 CDP on port 9333) and timing from process start until `.card` elements were rendered in the DOM (26 cards visible; gallery reported `1,334 images · 120 loaded`). Runs: 1.06 s, 0.52 s, 0.56 s.
- The fresh `seed-app` run on the fast library completed in 6.4 s total: 1.478 s metadata scan, then 1,334 background thumbnails with 0 failures.
- `queue-build` measures how long `enqueue_background_thumbs` takes to rebuild the startup queue for an existing catalog; it does not render thumbnails. `--workers 1` is used for a low-noise number.

### Search timings (real catalogs, p50 / p95, page size 120)

| Case | Fast SSD (1,334 rows) | Cold HDD (22,491 rows) |
| --- | ---: | ---: |
| browse newest | 0.24 / 0.26 ms | 0.98 / 1.16 ms |
| broad prompt (`masterpiece`) | 1.44 / 1.51 ms | 7.37 / 8.33 ms |
| broad two terms | 2.02 / 2.51 ms | 5.75 / 6.59 ms |
| prefix as-you-type (`masterp`) | 1.44 / 1.52 ms | 8.83 / 9.17 ms |
| phrase (`"best quality"`) | 2.16 / 2.57 ms | 8.88 / 12.23 ms |
| broad with exclusion | 1.58 / 1.69 ms | 5.09 / 5.37 ms |
| field combo | 1.54 / 1.98 ms | 7.68 / 8.58 ms |
| common model | 1.45 / 1.73 ms | 3.37 / 3.71 ms |
| rare model | 0.83 / 0.98 ms | 0.89 / 1.13 ms |
| numeric range | 0.66 / 0.72 ms | 7.25 / 7.97 ms |
| dimensions | 0.35 / 0.44 ms | 0.70 / 0.72 ms |

### Thumbnail pipeline baseline

| Metric | Fast SSD | Cold HDD sample |
| --- | ---: | ---: |
| Images / workers | 1,334 / 12 | 1,200 / 12 |
| Throughput | 257.5 img/s, 411 MB/s (after-M1-02 run: 310.2 img/s, 495 MB/s) | 32.69 img/s, 66.8 MB/s |
| Wall time | 5.2 s (after run: 4.3 s) | 36.7 s |
| Failures | 0 | 0 |
| Cache | 55.1 MB | 52.6 MB |
| Peak working set | 197 MB | 361 MB |
| Previews (48) | 123 img/s, 0.4 s, 11.6 MB | 134.8 img/s, 0.4 s, 9.5 MB |

## M1-02: generator metadata from PNG / JPEG / WebP containers

Implemented in `crates/engine/src/metadata.rs`:

- **PNG:** reads `caBX` (C2PA manifest store), XMP from `iTXt`/`tEXt` (`XML:com.adobe.xmp`), and EXIF `Software` from `eXIf`. All other chunks (including `IDAT`) are skipped by seeking over their length; pixel data is never read or decoded.
- **JPEG:** reads APP11 JUMBF segments containing C2PA (`JP` signature + `c2pa` label) across multiple segments, APP1 XMP (`http://ns.adobe.com/xap/1.0/`), and APP1 EXIF `Software`. Scanning stops at SOS/EOI; scan data is never read.
- **WebP:** reads `C2PA`, `XMP `, and `EXIF` RIFF chunks; `VP8`/`VP8L`/`ALPH` pixel chunks are skipped.
- **XMP fields:** `CreatorTool`, `Software`, `Credit`, and IPTC `DigitalSourceType` are extracted (element text or attribute form, any namespace prefix, basic XML entities), stored as raw-viewer blocks `xmp_creator_tool`, `xmp_software`, `xmp_credit`, `xmp_digital_source_type` alongside the full `xmp` XML block. Field extraction scans at most the first 256 KiB of the XMP packet.
- **EXIF:** `Software` is exposed as `exif_software`.
- **C2PA handling:** reads at most **128 KiB** of manifest data per image (larger manifests are clipped and marked truncated). The raw viewer gets a `c2pa` block with a bounded (<=32 KiB chars) human-readable preview of printable strings plus a clear note; signatures are **never verified**, and C2PA presence is not an authenticity claim.
- **Raw viewer:** existing tab UI lists all blocks by key, so `c2pa`, `xmp`, `xmp_*`, and `exif_software` are viewable/copyable without frontend changes.

Hand-built container fixtures are in `crates/engine/tests/generator_metadata.rs` (7 tests): PNG `caBX` + XMP + eXIf, JPEG APP11 C2PA (two segments) + XMP + EXIF, WebP C2PA + XMP + EXIF, a metadata-only PNG with **no IDAT chunk** (proves no pixel data is needed), the 128 KiB cap/truncation marker, the raw-metadata pipeline through catalog scan, and XMP entity/attribute extraction. The fixtures are code-generated metadata-only files, not benchmark data.

### Cold scan before/after (M1-02)

| Library / run | Before M1-02 | After M1-02 |
| --- | ---: | ---: |
| Fast SSD fresh catalog (`all`) | 4.65 s | 1.47 s (warm page cache; fresh `seed-app` 1.478 s) |
| Cold HDD fresh catalog (`all`) | 222.28 s (9.88 ms/file) | 205.73 s (9.15 ms/file, -7.4%) |

After-M1-02 cold HDD run (`cold-after`): 22,491 indexed, 0 unchanged, 2 errors, catalog 65.3 MB, scan peak working set 88.0 MB; thumbnail sample 1,200 at 33.11 img/s / 67.6 MB/s (36.2 s, cache 52.6 MB, peakWS 313 MB); previews 109.8 img/s (0.4 s, 9.5 MB). Search timings and coverage counts were unchanged from the baseline within run-to-run noise.

Cold HDD before/after caveat: both runs used the same release benchmark settings (`all --thumb-sample 1200 --sweep-n 0 --preview-n 48 --workers 12`) and real library; the second pass ran minutes after the first and may benefit from OS page cache, while the 42.34 GB folder does not fit in 31.9 GB RAM. Treat the delta as "no regression" evidence rather than a pristine cold-cache scientific comparison. On the fast SSD both runs were page-cache warm on the second pass, which explains 1.47 s vs 4.65 s with identical catalog size and row counts.

## Cold HDD extra measurements

Measured against `J:\Imagenes\AI Slop` with catalog/app data under `bench-out/phase1-baseline/cold-data` (the real folder is never written to):

| Measurement | Result |
| --- | ---: |
| Fresh `seed-app --no-thumbs` (new catalog, after-M1-02 binary) | 204.13 s, 22,491 indexed, 2 errors, 204.1 s total |
| Warm unchanged `seed-app --no-thumbs` | 197 ms, 0 indexed, 22,491 unchanged, 0 errors |
| Background queue build, fresh cache (`queue-build`, 1 worker) | 933.34 ms, 22,491 queued, 0 skipped |
| App TTI, warm catalog, autoscan enabled (release app) | 0.68 s, 0.53 s (first cards; gallery briefly shows scanning/thumb-building status) |
| App TTI, warm catalog, `MEIRAI_LENS_NO_AUTOSCAN=1` | 0.54 s (gallery reports `22,491 images · 120 loaded`) |
| Full thumbnail cache on HDD | Not generated for the baseline: 1,200-image sample produced 52.6 MB (~44 KB/image, ~1 GB extrapolated for 22,491 images); Phase 0 measured ~11 min for a full 22k cache at 33 img/s |
| Search timings (p50 / p95) | Same as the table above: browse ~1 ms, broad text/prefix/phrase ~5-9 ms (p95 up to ~12 ms) |

First cards render in sub-second time on the 22.5k-row HDD library even while the gallery status reports scanning or background thumbnail building; thumbnail generation then continues in the background.

## Reproduction commands

```powershell
# Baseline (already run; writes under bench-out/phase1-baseline/)
cargo build --release -p meirai-lens-engine --bin meirai-lens-bench
.\target\release\meirai-lens-bench.exe all --root "C:\Users\JJMei\ComfyUI\output" `
  --out bench-out\phase1-baseline\fast --label phase1-baseline-fast --thumb-sample all --sweep-n 240 --preview-n 48
.\target\release\meirai-lens-bench.exe all --root "J:\Imagenes\AI Slop" `
  --out bench-out\phase1-baseline\cold-hdd --label phase1-baseline-cold-hdd --thumb-sample 1200 --sweep-n 0 --preview-n 48 --workers 12

# Seed a real catalog and measure warm unchanged scan
.\target\release\meirai-lens-bench.exe seed-app --root "C:\Users\JJMei\ComfyUI\output" `
  --data-dir bench-out\phase1-baseline\fast-data --workers 12
.\target\release\meirai-lens-bench.exe seed-app --root "C:\Users\JJMei\ComfyUI\output" `
  --data-dir bench-out\phase1-baseline\fast-data --no-thumbs

# Background queue build (fresh vs fully cached)
.\target\release\meirai-lens-bench.exe queue-build --db bench-out\phase1-baseline\fast-data\catalog.sqlite `
  --cache bench-out\phase1-baseline\queue-probe-fresh --workers 1
.\target\release\meirai-lens-bench.exe queue-build --db bench-out\phase1-baseline\fast-data\catalog.sqlite `
  --cache bench-out\phase1-baseline\fast-data\cache --workers 1

# M1-02 fixtures and full engine tests
cargo test -p meirai-lens-engine --test generator_metadata
cargo test --workspace
```
