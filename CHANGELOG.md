# Changelog

All notable changes to MeirAI Lens are documented here. Releases follow the
`0.<GitHub milestone number>.<completed issues on that milestone>` scheme.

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
