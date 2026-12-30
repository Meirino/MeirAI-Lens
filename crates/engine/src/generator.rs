//! Lightweight generator-origin classifier (M1-03).
//!
//! The classifier never reads pixels and never scans free-form prompt text.
//! It only inspects structured generation metadata:
//!
//! 1. the normalized adapter `source` (`automatic1111`, `comfyui`, `invokeai`,
//!    `novelai`, `fooocus`);
//! 2. structured tool/vendor fields (`xmp_creator_tool`, `xmp_software`,
//!    `exif_software`, or exact `software` / `creator_tool` / `generator`
//!    blocks), with `xmp_credit` as a weaker heuristic fallback;
//! 3. allowlisted scalar fields in generic JSON extras (`generator`,
//!    `software`, `creator_tool`, `creator`, `application`, `app`, `tool`);
//! 4. the C2PA manifest preview (claim generator / issuer strings), as an
//!    unverified heuristic;
//! 5. IPTC `DigitalSourceType` AI claims when no vendor is known.
//!
//! Precedence is documented in `docs/generator-origin.md`.

use crate::metadata::ExtractedMetadata;
use crate::model::RawBlock;

/// Normalized generator-origin values stored in the catalog.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Generator {
    OpenAi,
    GoogleGemini,
    Xai,
    ComfyUi,
    Automatic1111,
    InvokeAi,
    NovelAi,
    Fooocus,
    UnknownAiClaim,
    Unknown,
}

impl Generator {
    /// All normalized origin names, in canonical display order.
    pub const ALL: &'static [Generator] = &[
        Generator::OpenAi,
        Generator::GoogleGemini,
        Generator::Xai,
        Generator::ComfyUi,
        Generator::Automatic1111,
        Generator::InvokeAi,
        Generator::NovelAi,
        Generator::Fooocus,
        Generator::UnknownAiClaim,
        Generator::Unknown,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Generator::OpenAi => "openai",
            Generator::GoogleGemini => "google_gemini",
            Generator::Xai => "xai",
            Generator::ComfyUi => "comfyui",
            Generator::Automatic1111 => "automatic1111",
            Generator::InvokeAi => "invokeai",
            Generator::NovelAi => "novelai",
            Generator::Fooocus => "fooocus",
            Generator::UnknownAiClaim => "unknown_ai_claim",
            Generator::Unknown => "unknown",
        }
    }

    /// Parse a canonical generator origin name (case-insensitive, trimmed).
    /// Used by exact `generator:<value>` filters and diagnostics.
    pub fn parse(value: &str) -> Option<Generator> {
        let normalized = value.trim().to_ascii_lowercase();
        Generator::ALL
            .iter()
            .copied()
            .find(|generator| generator.as_str() == normalized)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GeneratorConfidence {
    Strong,
    Heuristic,
    None,
}

impl GeneratorConfidence {
    pub fn as_str(self) -> &'static str {
        match self {
            GeneratorConfidence::Strong => "strong",
            GeneratorConfidence::Heuristic => "heuristic",
            GeneratorConfidence::None => "none",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratorClassification {
    pub generator: Generator,
    pub confidence: GeneratorConfidence,
    /// Short human-readable reason, safe to show in an inspector tooltip.
    pub evidence: String,
}

impl GeneratorClassification {
    pub fn unknown() -> Self {
        Self {
            generator: Generator::Unknown,
            confidence: GeneratorConfidence::None,
            evidence: "no generator metadata".into(),
        }
    }
}

const LOCAL_ORIGINS: &[(Generator, &[&str])] = &[
    (Generator::ComfyUi, &["comfyui", "comfy ui", "comfy.org"]),
    (
        Generator::Automatic1111,
        &[
            "automatic1111",
            "automatic 1111",
            "a1111",
            "sd-webui",
            "stable-diffusion-webui",
            "stable diffusion webui",
            "stable diffusion web ui",
            "sd.next",
            "sdnext",
            "forge webui",
        ],
    ),
    (Generator::InvokeAi, &["invokeai", "invoke ai"]),
    (Generator::NovelAi, &["novelai", "novel ai"]),
    (Generator::Fooocus, &["fooocus"]),
];

const CLOUD_ORIGINS: &[(Generator, &[&str])] = &[
    (
        Generator::OpenAi,
        &[
            "openai",
            "open ai",
            "chatgpt",
            "dall-e",
            "dall·e",
            "dalle",
            "gpt-image",
            "gpt-4o",
            "gpt-4.1",
            "gpt-5",
        ],
    ),
    (
        Generator::GoogleGemini,
        &[
            "google gemini",
            "gemini",
            "google imagen",
            "imagen",
            "google ai studio",
            "google deepmind",
            "deepmind",
            "vertex ai",
            "nano banana",
        ],
    ),
    (Generator::Xai, &["xai", "x.ai", "grok"]),
];

/// AI generator brands that are recognized as AI claims but are not part of
/// the normalized origin set yet.
const UNSUPPORTED_AI_BRANDS: &[&str] = &[
    "adobe firefly",
    "firefly",
    "midjourney",
    "stability ai",
    "stability.ai",
    "ideogram",
    "leonardo ai",
    "leonardo.ai",
    "black forest labs",
    "flux pro",
    "flux schnell",
    "flux dev",
    "flux.1",
    "recraft",
    "runway",
    "krea",
    "nightcafe",
    "playground ai",
    "dreamstudio",
    "wombo",
    "bing image creator",
    "microsoft designer",
    "meta ai",
];

const EXTRAS_KEYS: &[&str] = &[
    "generator",
    "software",
    "creator_tool",
    "creator",
    "application",
    "app",
    "tool",
];

const DIRECT_BLOCK_KEYS: &[&str] = &[
    "xmp_creator_tool",
    "xmp_software",
    "exif_software",
    "software",
    "creator_tool",
    "generator",
];

/// Classify the generator origin from normalized metadata plus raw blocks.
///
/// Direct generation metadata always wins over C2PA. Prompts, negative
/// prompts, descriptions, comments, parameters, workflows, model filenames,
/// and non-allowlisted JSON fields are intentionally ignored; XMP Credit is
/// used only as a heuristic fallback after the strong generator fields.
pub fn classify_generator(
    metadata: &ExtractedMetadata,
    blocks: &[RawBlock],
) -> GeneratorClassification {
    // 1. Adapter-identified local generation tool: the strongest direct signal.
    if let Some(source) = metadata.source.as_deref() {
        if let Some(generator) = source_local_generator(source) {
            return GeneratorClassification {
                generator,
                confidence: GeneratorConfidence::Strong,
                evidence: format!("source={}", source.trim().to_ascii_lowercase()),
            };
        }
    }

    // 2. Exact structured fields (XMP/EXIF, or exact key-named text blocks).
    for key in DIRECT_BLOCK_KEYS {
        if let Some(block) = find_block(blocks, key) {
            if let Some(generator) = match_origin(&block.text) {
                let evidence = format!("{}={}", key, short_value(&block.text, 64));
                return GeneratorClassification {
                    generator,
                    confidence: GeneratorConfidence::Strong,
                    evidence,
                };
            }
        }
    }

    // 2b. XMP Credit is weaker evidence (it often names a studio/photographer,
    // but can carry a vendor credit), so it is heuristic and never
    // overrides the explicit generator fields above.
    if let Some(block) = find_block(blocks, "xmp_credit") {
        if let Some(generator) = match_origin(&block.text) {
            return GeneratorClassification {
                generator,
                confidence: GeneratorConfidence::Heuristic,
                evidence: format!("xmp_credit={}", short_value(&block.text, 64)),
            };
        }
    }

    // 3. Allowlisted structured fields in JSON extras (lower confidence because
    // the field naming convention is not standardized across tools).
    for key in EXTRAS_KEYS {
        if let Some(pair) = metadata
            .extras
            .iter()
            .find(|p| p.key.eq_ignore_ascii_case(key))
        {
            if let Some(generator) = match_origin(&pair.value) {
                return GeneratorClassification {
                    generator,
                    confidence: GeneratorConfidence::Heuristic,
                    evidence: format!("json.{}={}", key, short_value(&pair.value, 64)),
                };
            }
        }
    }

    // 4. C2PA manifest preview. Signatures are never verified, so this is a
    // heuristic claim. A known vendor wins; otherwise explicit AI claim
    // markers become `unknown_ai_claim`. Non-AI C2PA (for example a camera
    // provenance manifest) falls through to unknown.
    if let Some(c2pa) = find_block(blocks, "c2pa") {
        if let Some((generator, line)) = c2pa_find_cloud_origin(&c2pa.text) {
            return GeneratorClassification {
                generator,
                confidence: GeneratorConfidence::Heuristic,
                evidence: format!("c2pa: {line}"),
            };
        }
        if let Some(line) = c2pa_ai_claim_line(&c2pa.text) {
            return GeneratorClassification {
                generator: Generator::UnknownAiClaim,
                confidence: GeneratorConfidence::Heuristic,
                evidence: format!("c2pa: {line}"),
            };
        }
    }

    // 5. IPTC DigitalSourceType AI claim without a known vendor.
    if let Some(source_type) = find_block(blocks, "xmp_digital_source_type") {
        if contains_ai_source_type(&source_type.text) {
            return GeneratorClassification {
                generator: Generator::UnknownAiClaim,
                confidence: GeneratorConfidence::Heuristic,
                evidence: "xmp_digital_source_type=trainedAlgorithmicMedia".into(),
            };
        }
    }

    GeneratorClassification::unknown()
}

fn source_local_generator(source: &str) -> Option<Generator> {
    let s = source.trim().to_ascii_lowercase();
    match s.as_str() {
        "automatic1111" | "a1111" | "forge" | "sdnext" | "sd.next" => {
            Some(Generator::Automatic1111)
        }
        "comfyui" => Some(Generator::ComfyUi),
        "invokeai" => Some(Generator::InvokeAi),
        "novelai" => Some(Generator::NovelAi),
        "fooocus" => Some(Generator::Fooocus),
        _ => None,
    }
}

fn match_origin(value: &str) -> Option<Generator> {
    for (generator, tokens) in LOCAL_ORIGINS.iter().chain(CLOUD_ORIGINS.iter()) {
        if tokens.iter().any(|token| token_match(value, token)) {
            return Some(*generator);
        }
    }
    None
}

/// Case-insensitive whole-token match for ASCII needles. Alphanumeric
/// boundaries are required on both ends so `xai` does not match inside a
/// longer word; punctuation inside the needle (for example `x.ai` or
/// `dall-e`) is respected as written.
fn token_match(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let hay = haystack.to_ascii_lowercase();
    let needle = needle.to_ascii_lowercase();
    let first_alnum = needle.chars().next().is_some_and(|c| c.is_alphanumeric());
    let last_alnum = needle
        .chars()
        .next_back()
        .is_some_and(|c| c.is_alphanumeric());
    let mut start = 0usize;
    while let Some(rel) = hay[start..].find(&needle) {
        let pos = start + rel;
        let end = pos + needle.len();
        let before_ok = !first_alnum
            || hay[..pos]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_alphanumeric());
        let after_ok = !last_alnum
            || hay[end..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_alphanumeric());
        if before_ok && after_ok {
            return true;
        }
        // Advance past the first byte of the match; all needles are ASCII.
        start = pos + 1;
        while start < hay.len() && !hay.is_char_boundary(start) {
            start += 1;
        }
        if start >= hay.len() {
            break;
        }
    }
    false
}

fn contains_ai_source_type(value: &str) -> bool {
    value
        .to_ascii_lowercase()
        .contains("trainedalgorithmicmedia")
}

/// C2PA previews are printable-string scans of CBOR/JUMBF bytes, so a vendor
/// name is often glued to printable CBOR length bytes (for example
/// `dnamejOpenAI API` or `dnamegChatGPT...`). Cloud vendor matching therefore
/// uses case-insensitive substring matching rather than word boundaries.
///
/// The 3-letter `xai` token is special-cased: in raw binary certificate bytes
/// random printable runs like `^XAI` occur, so C2PA only accepts `xAI`
/// (canonical casing), `x.ai`, or `grok`. Direct structured fields elsewhere
/// still match `xai` with normal token boundaries.
fn c2pa_find_cloud_origin(text: &str) -> Option<(Generator, String)> {
    let hay = text.to_ascii_lowercase();
    for (generator, tokens) in CLOUD_ORIGINS {
        if *generator == Generator::Xai {
            if let Some(line) = text.lines().find(|line| {
                line.contains("xAI")
                    || line.to_ascii_lowercase().contains("grok")
                    || line.to_ascii_lowercase().contains("x.ai")
            }) {
                return Some((Generator::Xai, short_value(line, 96)));
            }
            continue;
        }
        for token in *tokens {
            if hay.contains(&token.to_ascii_lowercase()) {
                return Some((*generator, matching_line(text, token)));
            }
        }
    }
    None
}

fn c2pa_ai_claim_line(text: &str) -> Option<String> {
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("trainedalgorithmicmedia") {
            return Some(short_value(line, 96));
        }
    }
    let hay = text.to_ascii_lowercase();
    for brand in UNSUPPORTED_AI_BRANDS {
        if hay.contains(&brand.to_ascii_lowercase()) {
            return Some(short_value(&matching_line(text, brand), 96));
        }
    }
    None
}

fn matching_line(text: &str, token: &str) -> String {
    let lower_token = token.to_ascii_lowercase();
    text.lines()
        .find(|line| line.to_ascii_lowercase().contains(&lower_token))
        .map(|line| short_value(line, 96))
        .unwrap_or_else(|| short_value(token, 96))
}

fn short_value(value: &str, max_chars: usize) -> String {
    let single_line: String = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = single_line.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn find_block<'a>(blocks: &'a [RawBlock], key: &str) -> Option<&'a RawBlock> {
    blocks
        .iter()
        .find(|b| b.key.eq_ignore_ascii_case(key))
        .or_else(|| {
            blocks.iter().find(|b| {
                b.key
                    .rsplit_once('#')
                    .map(|(k, _)| k.eq_ignore_ascii_case(key))
                    .unwrap_or(false)
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_match_respects_word_boundaries() {
        assert!(token_match("OpenAI GPT-4o", "openai"));
        assert!(token_match("model=xai/grok", "xai"));
        assert!(!token_match("explanation", "xai"));
        assert!(!token_match("notopenai", "openai"));
        assert!(token_match("https://x.ai/", "x.ai"));
        assert!(token_match("DALL·E 3", "dall·e"));
    }
}
