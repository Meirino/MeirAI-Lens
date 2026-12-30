//! Synthetic fixture coverage for each Phase 0 metadata adapter, plus the
//! read-only boundary check for scanning.

use meirai_lens_engine::db::{add_root, open_catalog};
use meirai_lens_engine::index::scan_root;
use meirai_lens_engine::metadata::{extract_metadata, inspect_file};
use std::fs;
use std::path::Path;
use std::time::SystemTime;

fn write_png(path: &Path, width: u32, height: u32, chunks: &[(&str, &str)]) {
    let file = fs::File::create(path).unwrap();
    let w = std::io::BufWriter::new(file);
    let mut enc = png::Encoder::new(w, width, height);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    let data = vec![96u8; (width * height * 3) as usize];
    writer.write_image_data(&data).unwrap();
    for (key, text) in chunks {
        let payload = [key.as_bytes(), b"\0", text.as_bytes()].concat();
        writer
            .write_chunk(png::chunk::ChunkType(*b"tEXt"), &payload)
            .unwrap();
    }
    writer.finish().unwrap();
}

#[test]
fn fixtures_for_all_phase0_adapters() {
    let dir = tempfile::tempdir().unwrap();
    let fixtures: Vec<(&str, Vec<(&str, &str)>)> = vec![
        (
            "a1111.png",
            vec![(
                "parameters",
                "retrato de una niña, luz de tarde\nNegative prompt: blurry, lowres\nSteps: 28, Sampler: Euler a, CFG scale: 5.5, Seed: 535455269470158, Size: 8x8, Model hash: 44E876939E, Model: waiIllustrious_v16, Clip skip: 2",
            )],
        ),
        (
            "comfyui.png",
            vec![(
                "prompt",
                r#"{"1":{"class_type":"CLIPTextEncode","inputs":{"text":"un gato dormido"}},"2":{"class_type":"CLIPTextEncode","inputs":{"text":"lowres, blurry"}},"3":{"class_type":"KSampler","inputs":{"seed":12345,"steps":25,"cfg":6.5,"sampler_name":"euler_ancestral","scheduler":"karras","positive":["1",0],"negative":["2",0],"denoise":1,"model":["4",0]}},"4":{"class_type":"CheckpointLoaderSimple","inputs":{"ckpt_name":"animagine-xl-3.1.safetensors"}}}"#,
            )],
        ),
        (
            "comfyui_custom.png",
            vec![(
                "prompt",
                r#"{"6":{"class_type":"CLIPTextEncode","inputs":{"text":"un faro al atardecer"}},"12":{"class_type":"UNETLoader","inputs":{"unet_name":"flux1-dev.safetensors"}},"13":{"class_type":"SamplerCustomAdvanced","inputs":{"noise":["25",0],"guider":["22",0],"sampler":["16",0],"sigmas":["17",0]}},"16":{"class_type":"KSamplerSelect","inputs":{"sampler_name":"euler"}},"17":{"class_type":"BasicScheduler","inputs":{"scheduler":"simple","steps":20,"denoise":1.0}},"22":{"class_type":"BasicGuider","inputs":{"conditioning":["6",0]}},"25":{"class_type":"RandomNoise","inputs":{"noise_seed":99}}}"#,
            )],
        ),
        (
            "invokeai.png",
            vec![(
                "invokeai_metadata",
                r#"{"positive_prompt":"niña con globo","negative_prompt":"manos raras","steps":30,"cfg_scale":6.5,"seed":42,"scheduler":"euler","model":{"name":"sdxl-base","hash":"abc"},"width":8,"height":8}"#,
            )],
        ),
        (
            "novelai.png",
            vec![(
                "Comment",
                r#"{"prompt":"1girl, gato, noche","uc":"lowres, bad hands","steps":28,"scale":5,"seed":777,"sampler":"k_euler"}"#,
            )],
        ),
        (
            "fooocus.png",
            vec![(
                "user_comment",
                r#"{"prompt":"retrato en blanco y negro, lluvia","negative_prompt":"texto, marca de agua","guidance_scale":4.0,"image_seed":31337,"base_model":"juggernautXL_v9.safetensors","refiner_model":"None","performance_selection":"Speed"}"#,
            )],
        ),
    ];

    let mut summary = Vec::new();
    for (name, chunks) in &fixtures {
        let path = dir.path().join(name);
        write_png(&path, 8, 8, chunks);
        let inspected = inspect_file(&path).expect("container parsed");
        assert_eq!(inspected.width, Some(8));
        assert_eq!(inspected.height, Some(8));
        let meta = extract_metadata(&inspected.blocks);
        summary.push((
            name.to_string(),
            meta.source.clone().unwrap_or_default(),
            meta.prompt.clone().unwrap_or_default(),
        ));
    }

    let by_name = |n: &str| summary.iter().find(|(name, _, _)| name == n).unwrap();
    assert_eq!(by_name("a1111.png").1, "automatic1111");
    assert!(by_name("a1111.png").2.contains("niña"));
    assert_eq!(by_name("comfyui.png").1, "comfyui");
    assert_eq!(by_name("comfyui.png").2, "un gato dormido");
    assert_eq!(by_name("comfyui_custom.png").1, "comfyui");
    assert_eq!(by_name("comfyui_custom.png").2, "un faro al atardecer");
    assert_eq!(by_name("invokeai.png").1, "invokeai");
    assert_eq!(by_name("invokeai.png").2, "niña con globo");
    assert_eq!(by_name("novelai.png").1, "novelai");
    assert_eq!(by_name("fooocus.png").1, "fooocus");
    assert_eq!(
        by_name("fooocus.png").2,
        "retrato en blanco y negro, lluvia"
    );

    // Spot-check Fooocus's differently named fields.
    let fooocus_path = dir.path().join("fooocus.png");
    let fooocus = extract_metadata(&inspect_file(&fooocus_path).unwrap().blocks);
    assert_eq!(fooocus.cfg_scale, Some(4.0));
    assert_eq!(fooocus.seed.as_deref(), Some("31337"));
    assert_eq!(
        fooocus.model.as_deref(),
        Some("juggernautXL_v9.safetensors")
    );
}

#[test]
fn scanning_never_modifies_source_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("images");
    fs::create_dir_all(&root).unwrap();
    let png = root.join("image.png");
    write_png(&png, 8, 8, &[("parameters", "a red fox\nNegative prompt: blurry\nSteps: 20, Sampler: Euler a, CFG scale: 7, Seed: 1, Size: 8x8")]);
    let txt = root.join("notes.txt");
    fs::write(&txt, b"read-only check").unwrap();

    let before = fs::read(&png).unwrap();
    let mtime_before = fs::metadata(&png).unwrap().modified().unwrap();
    let dir_mtime_before = fs::metadata(&root).unwrap().modified().unwrap();
    let _ = SystemTime::now();

    let db = dir.path().join("catalog.sqlite");
    let mut conn = open_catalog(&db).unwrap();
    let root_id = add_root(&conn, &root.to_string_lossy()).unwrap();
    scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();

    assert_eq!(fs::read(&png).unwrap(), before);
    assert_eq!(
        fs::metadata(&png).unwrap().modified().unwrap(),
        mtime_before
    );
    assert_eq!(
        fs::metadata(&root).unwrap().modified().unwrap(),
        dir_mtime_before
    );
    assert!(
        !root.join("catalog.sqlite").exists(),
        "catalog must live outside the image root"
    );
}
