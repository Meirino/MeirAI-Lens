# Generator-origin classifier (M1-03)

Implemented in `crates/engine/src/generator.rs` as a pure function:

```rust
pub fn classify_generator(
    metadata: &ExtractedMetadata,
    blocks: &[RawBlock],
) -> GeneratorClassification
```

It runs on metadata already parsed during the existing header pass (no pixels, no extra file I/O) and returns:

| Field | Values |
| --- | --- |
| `generator` | `openai`, `google_gemini`, `xai`, `comfyui`, `automatic1111`, `invokeai`, `novelai`, `fooocus`, `unknown_ai_claim`, `unknown` |
| `confidence` | `strong`, `heuristic`, `none` |
| `evidence` | Short reason for an inspector tooltip (always ≤ ~140 chars) |

## Precedence rules

Inputs are checked top to bottom; the first match wins. A lower rule can never override a higher one.

| Order | Input | Confidence | Examples / notes |
| ---: | --- | --- | --- |
| 1 | Normalized adapter `source` for a local tool | `strong` | `source=comfyui` from a ComfyUI API graph, `source=automatic1111` from `parameters`, `invokeai`, `novelai`, `fooocus`. Beats any XMP/C2PA claim on the same file. |
| 2 | Structured generator/tool fields: `xmp_creator_tool`, `xmp_software`, `exif_software`, or exact `software` / `creator_tool` / `generator` raw blocks | `strong` | `xmp_creator_tool=OpenAI`, `xmp_software=Google Imagen 3`, `xmp_software=Grok`, `exif_software=ComfyUI`. Field order is fixed as listed. |
| 2b | `xmp_credit` | `heuristic` | Credit often names a studio/photographer, so it is weaker; it never overrides rules 1-2. |
| 3 | Allowlisted scalar fields in generic JSON extras: `generator`, `software`, `creator_tool`, `creator`, `application`, `app`, `tool` | `heuristic` | Field naming is not standardized across JSON savers, so this is heuristic: `json.generator=OpenAI`. |
| 4 | C2PA manifest preview (`c2pa` block) | `heuristic` | Manifest signatures are never verified (see M1-02). A known vendor (`openai`, `google_gemini`, `xai`) wins: `c2pa: OpenAI GPT-4o`. Otherwise an explicit AI claim marker (`trainedAlgorithmicMedia`) or a recognized but unsupported AI brand (Firefly, Midjourney, Stability, Ideogram, Leonardo, Flux, Recraft, Runway, …) becomes `unknown_ai_claim`. A non-AI C2PA manifest (e.g. a camera's provenance) is ignored. |
| 5 | IPTC `xmp_digital_source_type` contains `trainedAlgorithmicMedia` | `heuristic` → `unknown_ai_claim` | Explicit "AI-generated" claim without a vendor: `xmp_digital_source_type=trainedAlgorithmicMedia`. |
| 6 | No match | `none` → `unknown` | Evidence `no generator metadata`. |

### Confidence meaning

- **`strong`** — explicit structured metadata from an adapter or an exact generator/tool field naming a supported origin.
- **`heuristic`** — an unverified C2PA claim, an XMP Credit match, a generic JSON field, or an AI claim whose vendor is unknown/unsupported.
- **`none`** — no generator evidence; origin is `unknown`.

## Vendor token matching

- Matching is case-insensitive and uses whole-token boundaries for alphanumeric ends, so `xai` does not match inside `explanation` and `openai` does not match inside a longer word. Punctuation inside tokens (`x.ai`, `dall-e`, `dall·e`, `sd-webui`) is respected.
- OpenAI: `openai`, `open ai`, `chatgpt`, `dall-e`, `dall·e`, `dalle`, `gpt-image`, `gpt-4o`, `gpt-4.1`, `gpt-5`.
- Google Gemini/Imagen: `google gemini`, `gemini`, `google imagen`, `imagen`, `google ai studio`, `google deepmind`, `deepmind`, `vertex ai`, `nano banana`. Bare `google` is intentionally **not** matched (a Google Pixel camera C2PA manifest is not Gemini).
- xAI: `xai`, `x.ai`, `grok`.
- **C2PA preview nuance:** because the preview is printable strings from CBOR/JUMBF bytes, vendor names are often glued to printable length bytes (for example `dnamejOpenAI API`, `dnamegChatGPT...`). Cloud vendor matching inside C2PA therefore uses case-insensitive substring matching, except `xai` which only accepts canonical `xAI`, `x.ai`, or `grok` so random certificate bytes such as `^XAI` are not misclassified. Unsupported AI brands (for example `Bing Image Creator`) are also matched as substrings inside the heuristic C2PA rule.
- Local tools: `comfyui`/`comfy ui`; `automatic1111`/`a1111`/`sd-webui`/`stable-diffusion-webui`/`stable diffusion webui`/`sd.next`/`forge webui`; `invokeai`; `novelai`; `fooocus`.

## What is intentionally ignored (false-positive guard)

Vendor words in free-form prompt text must never match. The classifier never inspects:

- `prompt`, `negative_prompt`, or `model` fields from `ExtractedMetadata`;
- `parameters` payload text, `Description`, `comment`, `user_comment`, `workflow`, or other free-form prompt blocks as text (they are only used by the adapters to produce `source`/structured fields);
- PNG/JPEG comments, XMP `Credit` for strong assignment, EXIF image descriptions, or C2PA ingredient/prompt strings as a primary signal beyond the heuristic C2PA rule.

Consequences:

- An A1111 image whose prompt says “OpenAI Gemini xAI” is classified `automatic1111` (`strong`), because its `parameters` block is direct local-tool metadata.
- A generic JSON file whose prompt mentions every vendor but has no generator/software field is `unknown` (`none`).
- An image with a camera C2PA manifest (no AI marker) and no other generator metadata is `unknown` (`none`).
- A model filename is not treated as generator proof: the same model can run in different local or hosted tools.

## Tests

`crates/engine/tests/generator_origin.rs` covers (11 tests):

- OpenAI (C2PA, XMP CreatorTool, EXIF Software, JSON generator);
- Google Gemini/Imagen (C2PA, CreatorTool, Software/Nano Banana, and the bare-Google camera negative);
- xAI/Grok (C2PA + structured field, and the `explanation` token-boundary negative);
- all five local tools through the real adapters (`extract_metadata`) and through structured fields;
- `unknown_ai_claim` (C2PA `trainedAlgorithmicMedia`, unsupported brand Firefly, XMP DigitalSourceType, XMP Credit heuristic);
- `unknown` (empty metadata and a non-AI camera C2PA manifest);
- precedence (local source and XMP beat C2PA; extras beat C2PA; C2PA vendor beats bare DigitalSourceType; non-AI C2PA falls through to DigitalSourceType);
- negative false positives with vendor names in prompts/negative prompts/descriptions/comment/JSON prompt/parameters;
- real-world C2PA preview shapes (CBOR-glued `OpenAI API`/`ChatGPT` strings, Microsoft `Bing Image Creator` claim, and a random `^XAI` certificate negative);
- exact normalized value names for all origins and confidence levels.

Run locally:

```powershell
cargo test -p meirai-lens-engine --test generator_origin
cargo test --workspace
```

## Catalog storage, migration and backfill (M1-04)

- **Schema v3** adds three columns to `images`:
  `generator TEXT NOT NULL DEFAULT 'unknown'`,
  `generator_confidence TEXT NOT NULL DEFAULT 'none'`,
  `generator_evidence TEXT NOT NULL DEFAULT ''`, plus the index
  `idx_images_generator ON images(generator)`. Generator fields are not added to FTS5.
- **v2→v3 migration** is in place: existing catalogs get the columns via
  `ALTER TABLE ... ADD COLUMN` (idempotent `pragma_table_info` check), then the
  normal schema batch creates the index. Rows, IDs, FTS5 prefix definition
  (`prefix='2 3'`), triggers, favorites, saved filters and settings are untouched.
  v1→v3 additionally rebuilds FTS as before.
- **Backfill** is driven by `PARSER_VERSION` (now `3`; v2 introduced generator
  classification and v3 applies the C2PA vendor-matching fix from the M1-06
  real-library audit). Since M1-08 the fast scan leaves rows with an older
  parser version (and unchanged fingerprint) alone, and the low-priority
  background pass `index::backfill_stale_metadata` re-reads only headers and
  updates those rows in place in small committed batches. An interrupted pass
  resumes on the next launch. Only metadata is re-read — thumbnail/preview
  cache keys depend on `(id, size, mtime, spec)` and stay identical, so no
  thumbnails are regenerated or deleted.
- Existing rows that have not been backfilled yet (for example offline roots)
  keep the safe defaults `unknown` / `none` / `''` until they are scanned.

Coverage: `crates/engine/tests/schema_v3_migration.rs` builds real legacy v2
catalogs (old table without generator columns, FTS prefix index and triggers,
favorites, saved filters, settings, thumbnail/preview cache files) and verifies
migration, FTS integrity/prefix search, backfill values, preserved IDs/user
data, and untouched cache keys and bytes.

## Search and inspector (M1-05)

- `generator:<value>` is parsed as an exact indexed SQL predicate
  (`i.generator = ?`, or `i.generator != ?` when negated), **not** as FTS text.
  Values are the canonical origin names above (case-insensitive; an unknown
  value returns a helpful search error). Generator fields are still not part
  of FTS5 or card captions.
- When a `generator:` predicate is present, the SQL planner uses
  `INDEXED BY idx_images_generator`; `EXPLAIN QUERY PLAN` shows
  `SEARCH i USING INDEX idx_images_generator (generator=?)` followed by a
  temporary sort for the requested order. This keeps selective origin filters
  from falling back to an ordered browse-index scan.
- `get_image_detail` / `ImageDetail` now expose `generator`,
  `generatorConfidence` and `generatorEvidence` (serialized camelCase to the
  UI).
- The inspector (`src/components/DetailOverlay.tsx`) shows a localized
  `generated_with` metadata row with a human-readable origin and confidence
  (for example `OpenAI · Heuristic`); its tooltip contains the confidence and
  short evidence string, and copy copies the canonical origin name. The raw
  metadata viewer is unchanged.
- Tests: `search.rs` unit test covers `generator:openai`,
  `generator:google_gemini`, `generator:xai`, `generator:comfyui`, local tools,
  unknown origins, negation, combination with text, rejection of invalid
  values, non-FTS behavior, and the `EXPLAIN QUERY PLAN` index assertion.
  `schema_v3_migration.rs` verifies inspector detail fields and generator
  search on a real backfilled catalog.
