//! M1-03 generator-origin classifier coverage.

use meirai_lens_engine::generator::{
    classify_generator, Generator, GeneratorClassification, GeneratorConfidence,
};
use meirai_lens_engine::metadata::{extract_metadata, ExtractedMetadata};
use meirai_lens_engine::model::{MetaPair, RawBlock};

fn block(key: &str, format: &str, text: &str) -> RawBlock {
    RawBlock {
        key: key.into(),
        format: format.into(),
        text: text.into(),
    }
}

fn c2pa_block(lines: &[&str]) -> RawBlock {
    let mut text =
        "C2PA manifest preview (128 bytes; signature not verified; printable strings only)\n"
            .to_string();
    for line in lines {
        text.push_str(line);
        text.push('\n');
    }
    block("c2pa", "c2pa", &text)
}

fn assert_classified(
    got: &GeneratorClassification,
    generator: Generator,
    confidence: GeneratorConfidence,
    evidence_contains: &str,
) {
    assert_eq!(got.generator, generator, "classification: {got:?}");
    assert_eq!(got.confidence, confidence, "classification: {got:?}");
    assert!(
        got.evidence.contains(evidence_contains),
        "evidence {:?} should contain {:?}",
        got.evidence,
        evidence_contains
    );
    assert!(
        got.evidence.chars().count() <= 140,
        "evidence should stay short: {:?}",
        got.evidence
    );
}

// ---------------------------------------------------------------------------
// Cloud vendors
// ---------------------------------------------------------------------------

#[test]
fn openai_c2pa_and_direct_fields() {
    let blocks = vec![c2pa_block(&[
        "jumbc2pa",
        "c2pa.claim_generator",
        "OpenAI GPT-4o",
        "issuer",
        "OpenAI",
    ])];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_classified(
        &got,
        Generator::OpenAi,
        GeneratorConfidence::Heuristic,
        "c2pa: OpenAI GPT-4o",
    );

    // Structured CreatorTool/Software is direct metadata: strong.
    let blocks = vec![block("xmp_creator_tool", "text", "OpenAI")];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_classified(
        &got,
        Generator::OpenAi,
        GeneratorConfidence::Strong,
        "xmp_creator_tool=OpenAI",
    );

    let blocks = vec![block("exif_software", "text", "DALL·E 3")];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_classified(
        &got,
        Generator::OpenAi,
        GeneratorConfidence::Strong,
        "DALL·E 3",
    );

    // Generic JSON `generator` field: heuristic.
    let meta = ExtractedMetadata {
        source: Some("json_metadata".into()),
        extras: vec![MetaPair {
            key: "generator".into(),
            value: "ChatGPT".into(),
        }],
        ..Default::default()
    };
    let got = classify_generator(&meta, &[]);
    assert_classified(
        &got,
        Generator::OpenAi,
        GeneratorConfidence::Heuristic,
        "json.generator=ChatGPT",
    );
}

#[test]
fn google_gemini_and_imagen() {
    for generator_text in ["Google Gemini", "Imagen 3", "Google DeepMind Imagen"] {
        let blocks = vec![c2pa_block(&[
            "c2pa.claim_generator",
            generator_text,
            "issuer",
            "Google",
        ])];
        let got = classify_generator(&ExtractedMetadata::default(), &blocks);
        assert_classified(
            &got,
            Generator::GoogleGemini,
            GeneratorConfidence::Heuristic,
            "c2pa:",
        );
    }

    let blocks = vec![block("xmp_creator_tool", "text", "Google Imagen 3")];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_classified(
        &got,
        Generator::GoogleGemini,
        GeneratorConfidence::Strong,
        "xmp_creator_tool=Google Imagen 3",
    );

    let blocks = vec![block("xmp_software", "text", "Gemini 2.5 Flash Image")];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_classified(
        &got,
        Generator::GoogleGemini,
        GeneratorConfidence::Strong,
        "Gemini 2.5 Flash Image",
    );

    let blocks = vec![block("xmp_software", "text", "Nano Banana")];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_eq!(got.generator, Generator::GoogleGemini);
    assert_eq!(got.confidence, GeneratorConfidence::Strong);

    // Bare "Google" in a C2PA manifest (e.g. a Pixel camera) is not an AI origin.
    let blocks = vec![c2pa_block(&[
        "c2pa.claim_generator",
        "Google Pixel Camera",
        "issuer",
        "Google LLC",
    ])];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_classified(
        &got,
        Generator::Unknown,
        GeneratorConfidence::None,
        "no generator",
    );
}

#[test]
fn xai_grok() {
    let blocks = vec![c2pa_block(&[
        "c2pa.claim_generator",
        "xAI Grok Imagine",
        "issuer",
        "xAI",
    ])];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_classified(
        &got,
        Generator::Xai,
        GeneratorConfidence::Heuristic,
        "c2pa: xAI Grok Imagine",
    );

    let blocks = vec![block("xmp_software", "text", "Grok")];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_classified(
        &got,
        Generator::Xai,
        GeneratorConfidence::Strong,
        "xmp_software=Grok",
    );

    // "explanation" contains the substring "xai" but not the token.
    let blocks = vec![block("xmp_software", "text", "Explanation Studio")];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_eq!(got.generator, Generator::Unknown);
    assert_eq!(got.confidence, GeneratorConfidence::None);
}

// ---------------------------------------------------------------------------
// Local tools
// ---------------------------------------------------------------------------

#[test]
fn local_tools_from_adapters_are_strong() {
    let cases: Vec<(&str, Vec<RawBlock>, Generator, &str)> = vec![
        (
            "a1111",
            vec![block(
                "parameters",
                "text",
                "a cat\nNegative prompt: blurry\nSteps: 20, Sampler: Euler a, CFG scale: 7, Seed: 1, Size: 8x8",
            )],
            Generator::Automatic1111,
            "source=automatic1111",
        ),
        (
            "comfyui",
            vec![block(
                "prompt",
                "json",
                r#"{"1":{"class_type":"CLIPTextEncode","inputs":{"text":"a cat"}},"2":{"class_type":"CLIPTextEncode","inputs":{"text":"lowres"}},"3":{"class_type":"KSampler","inputs":{"seed":1,"steps":20,"cfg":7,"sampler_name":"euler","scheduler":"normal","positive":["1",0],"negative":["2",0],"denoise":1,"model":["4",0]}},"4":{"class_type":"CheckpointLoaderSimple","inputs":{"ckpt_name":"model.safetensors"}}}"#,
            )],
            Generator::ComfyUi,
            "source=comfyui",
        ),
        (
            "invokeai",
            vec![block(
                "invokeai_metadata",
                "json",
                r#"{"positive_prompt":"a cat","negative_prompt":"blurry","steps":30,"cfg_scale":6.5,"seed":42,"scheduler":"euler"}"#,
            )],
            Generator::InvokeAi,
            "source=invokeai",
        ),
        (
            "novelai",
            vec![block(
                "Comment",
                "json",
                r#"{"prompt":"a cat","uc":"lowres","steps":28,"scale":5,"seed":777,"sampler":"k_euler"}"#,
            )],
            Generator::NovelAi,
            "source=novelai",
        ),
        (
            "fooocus",
            vec![block(
                "user_comment",
                "json",
                r#"{"prompt":"a cat","negative_prompt":"text","guidance_scale":4.0,"image_seed":31337,"base_model":"juggernautXL_v9.safetensors","refiner_model":"None"}"#,
            )],
            Generator::Fooocus,
            "source=fooocus",
        ),
    ];

    for (name, blocks, expected, evidence) in cases {
        let meta = extract_metadata(&blocks);
        let got = classify_generator(&meta, &blocks);
        assert_classified(&got, expected, GeneratorConfidence::Strong, evidence);
        assert_eq!(got.confidence.as_str(), "strong", "{name}");
    }
}

#[test]
fn local_tools_from_structured_fields() {
    for (key, value, expected) in [
        ("xmp_software", "ComfyUI", Generator::ComfyUi),
        (
            "xmp_creator_tool",
            "AUTOMATIC1111",
            Generator::Automatic1111,
        ),
        (
            "xmp_software",
            "Stable Diffusion web UI",
            Generator::Automatic1111,
        ),
        ("xmp_software", "InvokeAI", Generator::InvokeAi),
        ("xmp_software", "NovelAI", Generator::NovelAi),
        ("exif_software", "Fooocus", Generator::Fooocus),
        ("Software", "ComfyUI", Generator::ComfyUi),
    ] {
        let blocks = vec![block(key, "text", value)];
        let got = classify_generator(&ExtractedMetadata::default(), &blocks);
        assert_classified(&got, expected, GeneratorConfidence::Strong, value);
    }
}

// ---------------------------------------------------------------------------
// Unknown AI claims and unknown
// ---------------------------------------------------------------------------

#[test]
fn c2pa_cbor_glued_vendor_strings_and_random_certificate_bytes() {
    // Real ChatGPT PNG C2PA preview lines: CBOR length bytes are printable and
    // glue themselves to vendor names (OpenAI API, ChatGPT...), so C2PA vendor
    // matching must not require word boundaries.
    let blocks = vec![c2pa_block(&[
        "c2pa.actions.v2",
        "factionlc2pa.createdmsoftwareAgent",
        "dnamefGPT-4o",
        "qdigitalSourceTypexFhttp://cv.iptc.org/newscodes/digitalsourcetype/trainedAlgorithmicMedia",
        "factionnc2pa.convertedmsoftwareAgent",
        "dnamejOpenAI API",
        "dnamegChatGPToorg.cai.c2pa_rsf0.48.2",
        "OpenAI1",
        "ChatGPT1$0\"",
        "Truepic Lens CLI in ChatGPT0Y0",
    ])];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_eq!(got.generator, Generator::OpenAi, "{got:?}");
    assert_eq!(got.confidence, GeneratorConfidence::Heuristic);
    assert!(got.evidence.contains("OpenAI API"), "{got:?}");

    // Microsoft Bing Image Creator C2PA: the preview contains random
    // certificate bytes `^XAI` which must not be mistaken for xAI; the
    // explicit unsupported AI brand should yield unknown_ai_claim instead.
    let blocks = vec![c2pa_block(&[
        "factionlc2pa.createdmsoftwareAgentrBing Image Creatordwhent2023-10-19T15:03:51ZkdescriptionrAI Generated Image",
        "Microsoft Responsible AI/1.0tclaim_generator_info",
        "Microsoft SCD Claimants RSA CA0",
        "^XAI",
    ])];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_eq!(got.generator, Generator::UnknownAiClaim, "{got:?}");
    assert_eq!(got.confidence, GeneratorConfidence::Heuristic);
    assert!(got.evidence.contains("Bing Image Creator"), "{got:?}");

    // Without any AI claim marker, random `^XAI` bytes are not enough.
    let blocks = vec![c2pa_block(&["Leica Camera AG", "c2pa.created", "^XAI"])];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_eq!(got.generator, Generator::Unknown, "{got:?}");
    assert_eq!(got.confidence, GeneratorConfidence::None);
}

#[test]
fn unknown_ai_claims_are_heuristic() {
    let blocks = vec![c2pa_block(&[
        "c2pa.claim_generator",
        "SomeCameraApp",
        "c2pa.actions",
        "trainedAlgorithmicMedia",
    ])];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_classified(
        &got,
        Generator::UnknownAiClaim,
        GeneratorConfidence::Heuristic,
        "trainedAlgorithmicMedia",
    );

    let blocks = vec![c2pa_block(&[
        "c2pa.claim_generator",
        "Adobe Firefly",
        "issuer",
        "Adobe",
    ])];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_classified(
        &got,
        Generator::UnknownAiClaim,
        GeneratorConfidence::Heuristic,
        "Adobe Firefly",
    );

    let blocks = vec![block(
        "xmp_digital_source_type",
        "text",
        "http://cv.iptc.org/newscodes/digitalsourcetype/trainedAlgorithmicMedia",
    )];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_classified(
        &got,
        Generator::UnknownAiClaim,
        GeneratorConfidence::Heuristic,
        "trainedAlgorithmicMedia",
    );

    // XMP Credit is heuristic evidence, not a strong origin assignment.
    let blocks = vec![block("xmp_credit", "text", "Google Gemini")];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_classified(
        &got,
        Generator::GoogleGemini,
        GeneratorConfidence::Heuristic,
        "xmp_credit=Google Gemini",
    );
}

#[test]
fn empty_and_non_ai_c2pa_are_unknown() {
    let got = classify_generator(&ExtractedMetadata::default(), &[]);
    assert_eq!(
        got,
        GeneratorClassification {
            generator: Generator::Unknown,
            confidence: GeneratorConfidence::None,
            evidence: "no generator metadata".into(),
        }
    );
    assert_eq!(got.confidence.as_str(), "none");
    assert_eq!(got.generator.as_str(), "unknown");

    // A camera provenance manifest with no AI signal is not an AI origin.
    let blocks = vec![c2pa_block(&[
        "c2pa.claim_generator",
        "Leica Camera AG",
        "c2pa.actions",
        "c2pa.created",
    ])];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_classified(
        &got,
        Generator::Unknown,
        GeneratorConfidence::None,
        "no generator",
    );
}

// ---------------------------------------------------------------------------
// Precedence and negative false-positive tests
// ---------------------------------------------------------------------------

#[test]
fn direct_generation_metadata_wins_over_c2pa() {
    // Local adapter source beats an OpenAI C2PA manifest.
    let blocks = vec![
        block(
            "parameters",
            "text",
            "prompt text\nNegative prompt: blurry\nSteps: 20, Sampler: Euler a, CFG scale: 7, Seed: 1, Size: 8x8",
        ),
        c2pa_block(&["c2pa.claim_generator", "OpenAI GPT-4o", "issuer", "OpenAI"]),
    ];
    let meta = extract_metadata(&blocks);
    let got = classify_generator(&meta, &blocks);
    assert_classified(
        &got,
        Generator::Automatic1111,
        GeneratorConfidence::Strong,
        "source=automatic1111",
    );

    // Structured XMP CreatorTool beats a C2PA manifest naming another vendor.
    let blocks = vec![
        block("xmp_creator_tool", "text", "OpenAI"),
        c2pa_block(&["c2pa.claim_generator", "Google Gemini", "issuer", "Google"]),
    ];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_classified(
        &got,
        Generator::OpenAi,
        GeneratorConfidence::Strong,
        "xmp_creator_tool=OpenAI",
    );

    // Extras generator field also takes precedence over C2PA (both heuristic).
    let meta = ExtractedMetadata {
        source: Some("json_metadata".into()),
        extras: vec![MetaPair {
            key: "generator".into(),
            value: "OpenAI".into(),
        }],
        ..Default::default()
    };
    let blocks = vec![c2pa_block(&[
        "c2pa.claim_generator",
        "Google Gemini",
        "issuer",
        "Google",
    ])];
    let got = classify_generator(&meta, &blocks);
    assert_classified(
        &got,
        Generator::OpenAi,
        GeneratorConfidence::Heuristic,
        "json.generator=OpenAI",
    );

    // Known C2PA vendor beats a bare DigitalSourceType AI claim.
    let blocks = vec![
        c2pa_block(&["c2pa.claim_generator", "OpenAI GPT-4o", "issuer", "OpenAI"]),
        block(
            "xmp_digital_source_type",
            "text",
            "http://cv.iptc.org/newscodes/digitalsourcetype/trainedAlgorithmicMedia",
        ),
    ];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_classified(
        &got,
        Generator::OpenAi,
        GeneratorConfidence::Heuristic,
        "c2pa:",
    );

    // A non-AI camera C2PA manifest falls through to the DigitalSourceType claim.
    let blocks = vec![
        c2pa_block(&[
            "c2pa.claim_generator",
            "Leica Camera AG",
            "c2pa.actions",
            "c2pa.created",
        ]),
        block(
            "xmp_digital_source_type",
            "text",
            "http://cv.iptc.org/newscodes/digitalsourcetype/trainedAlgorithmicMedia",
        ),
    ];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_classified(
        &got,
        Generator::UnknownAiClaim,
        GeneratorConfidence::Heuristic,
        "xmp_digital_source_type",
    );
}

#[test]
fn vendor_words_in_prompt_text_never_match() {
    let vendor_prompt =
        "OpenAI ChatGPT DALL-E GPT-4o GPT-image Google Gemini Imagen DeepMind xAI Grok Automatic1111 ComfyUI InvokeAI NovelAI Fooocus Adobe Firefly Midjourney";
    let vendor_negative = "OpenAI Gemini xAI Grok DALL-E Imagen Firefly";

    // 1. Raw prompt-like metadata objects: classifier must ignore them.
    let meta = ExtractedMetadata {
        source: Some("embedded_text".into()),
        prompt: Some(vendor_prompt.into()),
        negative_prompt: Some(vendor_negative.into()),
        model: Some("OpenAI Gemini xAI".into()),
        ..Default::default()
    };
    let blocks = vec![
        block("Description", "text", vendor_prompt),
        block("comment", "text", vendor_negative),
        block("prompt_text", "text", vendor_prompt),
    ];
    let got = classify_generator(&meta, &blocks);
    assert_classified(
        &got,
        Generator::Unknown,
        GeneratorConfidence::None,
        "no generator",
    );

    // 2. Free-form prompt blocks (including parameters text) are ignored by
    // the classifier itself when no adapter identified a source.
    let blocks = vec![
        block("parameters", "text", vendor_prompt),
        block("workflow", "json", r#"{"prompt":"OpenAI Gemini xAI Grok"}"#),
    ];
    let got = classify_generator(&ExtractedMetadata::default(), &blocks);
    assert_classified(
        &got,
        Generator::Unknown,
        GeneratorConfidence::None,
        "no generator",
    );

    // 3. Generic JSON metadata whose prompt mentions every vendor but whose
    // generator fields are absent must not be assigned a vendor.
    let json = format!(
        r#"{{"prompt":"{}","negative_prompt":"{}","steps":20,"sampler":"Euler a","model":"{}"}}"#,
        vendor_prompt, vendor_negative, vendor_prompt
    );
    let blocks = vec![block("user_comment", "json", &json)];
    let meta = extract_metadata(&blocks);
    assert_eq!(meta.source.as_deref(), Some("json_metadata"));
    let got = classify_generator(&meta, &blocks);
    assert_classified(
        &got,
        Generator::Unknown,
        GeneratorConfidence::None,
        "no generator",
    );

    // 4. An A1111 image whose prompt names OpenAI/Gemini/xAI is still A1111.
    let a1111 = format!(
        "{}\nNegative prompt: {}\nSteps: 20, Sampler: Euler a, CFG scale: 7, Seed: 1, Size: 8x8",
        vendor_prompt, vendor_negative
    );
    let blocks = vec![block("parameters", "text", &a1111)];
    let meta = extract_metadata(&blocks);
    let got = classify_generator(&meta, &blocks);
    assert_classified(
        &got,
        Generator::Automatic1111,
        GeneratorConfidence::Strong,
        "source=automatic1111",
    );
    assert_ne!(got.generator, Generator::OpenAi);
    assert_ne!(got.generator, Generator::GoogleGemini);
    assert_ne!(got.generator, Generator::Xai);
}

#[test]
fn normalized_origin_names_match_spec() {
    assert_eq!(Generator::OpenAi.as_str(), "openai");
    assert_eq!(Generator::GoogleGemini.as_str(), "google_gemini");
    assert_eq!(Generator::Xai.as_str(), "xai");
    assert_eq!(Generator::ComfyUi.as_str(), "comfyui");
    assert_eq!(Generator::Automatic1111.as_str(), "automatic1111");
    assert_eq!(Generator::InvokeAi.as_str(), "invokeai");
    assert_eq!(Generator::NovelAi.as_str(), "novelai");
    assert_eq!(Generator::Fooocus.as_str(), "fooocus");
    assert_eq!(Generator::UnknownAiClaim.as_str(), "unknown_ai_claim");
    assert_eq!(Generator::Unknown.as_str(), "unknown");
    assert_eq!(GeneratorConfidence::Strong.as_str(), "strong");
    assert_eq!(GeneratorConfidence::Heuristic.as_str(), "heuristic");
    assert_eq!(GeneratorConfidence::None.as_str(), "none");
    for generator in Generator::ALL {
        assert_eq!(Generator::parse(generator.as_str()), Some(*generator));
    }
    assert_eq!(Generator::parse("OPENAI"), Some(Generator::OpenAi));
    assert_eq!(
        Generator::parse(" google_gemini "),
        Some(Generator::GoogleGemini)
    );
    assert_eq!(Generator::parse("midjourney"), None);
    assert_eq!(Generator::parse(""), None);
}
