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
