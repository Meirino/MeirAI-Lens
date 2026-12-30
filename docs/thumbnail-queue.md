# Thumbnail queue: error handling, retry backoff, and startup resume (M1-11, M1-12)

The background thumbnail queue is rebuilt from the catalog by
`index::enqueue_background_thumbs` (used at startup and after each scan) and
executed by `ThumbService` in `crates/engine/src/thumbs.rs`.

## M1-11 — Error rows and transient-failure backoff

- **`metadata_state='error'` rows are never enqueued.** The startup/scan queue
  query selects `missing=0 AND metadata_state!='error'`. Error rows stay in the
  catalog and search results (UI cards remain visible, showing the placeholder).
- **Viewport requests also skip error rows.** The Tauri `ensure_thumbnail` and
  `ensure_preview` commands read `image_source_with_state`; for
  `metadata_state='error'` they return an error immediately without enqueueing
  a guaranteed-failing render job.
- **Transient failures back off.** If a valid/`none`-state row fails during
  decode/render (locked file, temporary I/O error, etc.), `ThumbService` records
  a per-fingerprint failure (`id`, `size`, `mtime`, spec) with attempts and a
  `next_retry_at`. Delay doubles from 10 s up to 5 min
  (`ThumbRetryPolicy::default()`; tests can inject a short policy via
  `ThumbService::with_retry_policy`). Background enqueue requests return
  `EnqueueOutcome::Backoff` and viewport `ensure_thumbnail` requests return a
  backoff error until the window expires, so restart/scan/viewport loops do not
  hammer a failing file.
- **Re-enable on file change.** The cache key includes `(id, size, mtime, spec)`.
  A changed file gets a new fingerprint/cache key, so it is not blocked by the
  old failure; a success also clears stale failures for the same image/spec.
- **Re-enable on manual retry.** `ThumbService::retry_thumbnail` and
  `retry_preview` clear the backoff for that fingerprint and run at high
  priority. The Tauri manual `rescan` command calls
  `ThumbService::clear_retry_backoff()` before triggering the scan, re-indexes
  changed files and resumes the queue.

## M1-12 — Startup queue resume

- At app startup, the scan cycle calls `enqueue_background_thumbs` **before**
  walking folders, rebuilding the low-priority queue from online catalog rows
  lacking cache files (so a fill interrupted by closing the app continues on
  reopen). When `MEIRAI_LENS_NO_AUTOSCAN=1`, a lightweight resume thread does
  the same rebuild without scanning folders.
- After the scan, the queue is rebuilt again to add new/changed rows.
- **Cache hits** are skipped without locking (`dst.is_file()`).
- **Dedupe/promotion**: `ThumbService` deduplicates by cache key; re-running the
  resume while jobs are queued adds no duplicates, and an existing high-priority
  job is never demoted. A viewport `ensure_thumbnail`/`ensure_preview` request
  for a queued low-priority job promotes it to the high-priority queue, which
  workers drain first.
- Scan status tracks the currently pending background queue (including jobs
  resumed at startup) and waits for it to drain as before.

## Tests

`crates/engine/tests/thumb_queue.rs` (7 tests):

1. Error rows stay visible in catalog/search, produce zero thumbnail jobs on
   restart (fresh `ThumbService`), and recover when the file is replaced with a
   valid image and re-scanned.
2. Transient failure: background retry is suppressed by backoff; replacing the
   file (fingerprint change + rescan) enqueues and succeeds immediately.
3. Backoff expires after the configured delay and a retry is allowed; manual
   `retry_thumbnail`/`retry_preview` bypasses the active backoff and succeeds.
4. Startup resume skips offline roots and existing cache hits without
   re-enqueueing them.
5. Real mid-fill shutdown (single worker) followed by a new service resumes
   exactly the uncached rows with no duplicate completions.
6. Viewport `ensure_thumbnail` promotes a queued low-priority job ahead of the
   remaining low-priority queue and deduplicates it.
7. `ensure_thumbnail` cache hits return immediately without enqueueing.

## Cache budget and orphan cleanup (M1-13)

- `ThumbService` enforces a byte budget (`DEFAULT_CACHE_BUDGET_BYTES` = 2 GiB;
  `MEIRAI_LENS_CACHE_BUDGET_MB` env / `with_cache_budget` / setter). The default
  comfortably holds the full ~1 GB 22.5k-image thumbnail cache.
- Recency is tracked persistently by cache-file mtime: visible cache hits
  touch mtime, new renders have fresh mtime, and background enqueues leave it
  unchanged. `prune_cache(valid_paths)` removes orphan `.jpg` files first, then
  only when over budget removes LRU files oldest-first down to
  `CACHE_PRUNE_TARGET_PERCENT` (90%) of the budget.
- Queued/in-flight destinations and image IDs currently in the gallery
  viewport (`set_visible_ids` via Tauri `set_visible_images`) are protected.
  Tauri runs `prune_cache_with_catalog` after queue/scan work with current
  catalog fingerprints as the valid set. `meirai-lens-bench prune-cache`
  measures prune passes on real caches.
- Tests: `crates/engine/tests/cache_budget.rs` (default sizing, over-budget LRU
  to target, visible protection, regeneration on demand, hysteresis, orphan
  cleanup) and a `thumbs.rs` unit test for in-flight + visible protection.

Run locally:

```powershell
cargo test -p meirai-lens-engine --test thumb_queue
cargo test -p meirai-lens-engine --test cache_budget
cargo test --workspace
```
