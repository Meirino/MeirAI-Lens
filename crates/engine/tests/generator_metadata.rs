//! M1-02: generator-metadata container fixtures (PNG caBX, JPEG APP11, WebP
//! C2PA + XMP/EXIF fields) built by hand in code. These are tiny metadata
//! parser fixtures, not benchmark or UI data.

use image::codecs::jpeg::JpegEncoder;
use image::ExtendedColorType;
use meirai_lens_engine::metadata::inspect_file;
use meirai_lens_engine::model::RawBlock;
use std::fs;
use std::path::Path;

const XMP: &str = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:tiff="http://ns.adobe.com/tiff/1.0/"
    xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/"
    xmlns:Iptc4xmpExt="http://iptc.org/std/Iptc4xmpExt/2008-02-29/"
    xmp:CreatorTool="MeirAI TestCam"
    photoshop:Credit="Test Studio"
    Iptc4xmpExt:DigitalSourceType="http://cv.iptc.org/newscodes/digitalsourcetype/trainedAlgorithmicMedia">
   <tiff:Software>LensForge 2.0</tiff:Software>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;

fn c2pa_payload(vendor: &str, generator: &str) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(b"JP\x00\x01\x00\x00\x00\x00jumbc2pa\x00\x00\x00\x00");
    v.extend_from_slice(b"c2pa.claim_generator\x00");
    v.extend_from_slice(generator.as_bytes());
    v.extend_from_slice(b"\x00issuer\x00");
    v.extend_from_slice(vendor.as_bytes());
    v.extend_from_slice(b"\x00c2pa.actions\x00c2pa.created\x00");
    v
}

fn block<'a>(blocks: &'a [RawBlock], key: &str) -> &'a RawBlock {
    blocks.iter().find(|b| b.key == key).unwrap_or_else(|| {
        panic!(
            "missing block '{key}', have {:?}",
            blocks.iter().map(|b| &b.key).collect::<Vec<_>>()
        )
    })
}

fn assert_common_xmp_fields(blocks: &[RawBlock]) {
    assert_eq!(block(blocks, "xmp").format, "xml");
    assert_eq!(block(blocks, "xmp_creator_tool").text, "MeirAI TestCam");
    assert_eq!(block(blocks, "xmp_software").text, "LensForge 2.0");
    assert_eq!(block(blocks, "xmp_credit").text, "Test Studio");
    assert_eq!(
        block(blocks, "xmp_digital_source_type").text,
        "http://cv.iptc.org/newscodes/digitalsourcetype/trainedAlgorithmicMedia"
    );
}

fn tiff_with_software(software: &str) -> Vec<u8> {
    let bytes = software.as_bytes();
    let mut t = Vec::new();
    t.extend_from_slice(b"II");
    t.extend_from_slice(&42u16.to_le_bytes());
    t.extend_from_slice(&8u32.to_le_bytes());
    t.extend_from_slice(&1u16.to_le_bytes()); // one IFD0 entry
    t.extend_from_slice(&0x0131u16.to_le_bytes()); // Software
    t.extend_from_slice(&2u16.to_le_bytes()); // ASCII
    t.extend_from_slice(&((bytes.len() + 1) as u32).to_le_bytes());
    t.extend_from_slice(&26u32.to_le_bytes()); // value offset: 8 + 2 + 12 + 4
    t.extend_from_slice(&0u32.to_le_bytes()); // next IFD
    t.extend_from_slice(bytes);
    t.push(0);
    t
}

fn write_png_fixture(path: &Path, c2pa: Option<&[u8]>, xmp: Option<&str>) {
    let file = fs::File::create(path).unwrap();
    let w = std::io::BufWriter::new(file);
    let mut enc = png::Encoder::new(w, 8, 8);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    writer.write_image_data(&[90u8; 8 * 8 * 3]).unwrap();
    if let Some(data) = c2pa {
        writer
            .write_chunk(png::chunk::ChunkType(*b"caBX"), data)
            .unwrap();
    }
    if let Some(xmp) = xmp {
        // iTXt keyword + compression flag/method + empty language + empty translated keyword.
        let mut payload = b"XML:com.adobe.xmp\0\x00\x00\x00\x00".to_vec();
        payload.extend_from_slice(xmp.as_bytes());
        writer
            .write_chunk(png::chunk::ChunkType(*b"iTXt"), &payload)
            .unwrap();
    }
    writer
        .write_chunk(
            png::chunk::ChunkType(*b"eXIf"),
            &tiff_with_software("ExifCam 1.0"),
        )
        .unwrap();
    writer.finish().unwrap();
}

fn jpeg_segment(marker: u8, payload: &[u8]) -> Vec<u8> {
    assert!(payload.len() + 2 <= u16::MAX as usize);
    let mut seg = vec![0xFF, marker];
    seg.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
    seg.extend_from_slice(payload);
    seg
}

fn write_jpeg_fixture(path: &Path) {
    let mut base = Vec::new();
    JpegEncoder::new_with_quality(&mut base, 70)
        .encode(&[128u8; 8 * 8 * 3], 8, 8, ExtendedColorType::Rgb8)
        .unwrap();
    assert!(base.starts_with(&[0xFF, 0xD8]));

    let mut xmp_payload = b"http://ns.adobe.com/xap/1.0/\0".to_vec();
    xmp_payload.extend_from_slice(XMP.as_bytes());
    let mut exif_payload = b"Exif\0\0".to_vec();
    exif_payload.extend_from_slice(&tiff_with_software("ExifCam 1.0"));

    let mut out = base[..2].to_vec();
    out.extend(jpeg_segment(0xE1, &xmp_payload));
    out.extend(jpeg_segment(0xE1, &exif_payload));
    out.extend(jpeg_segment(0xEB, &c2pa_payload("OpenAI", "OpenAI GPT-4o")));
    out.extend(jpeg_segment(0xEB, &c2pa_payload("OpenAI", "OpenAI GPT-4o")));
    out.extend_from_slice(&base[2..]);
    fs::write(path, out).unwrap();
}

fn riff_chunk(fourcc: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = fourcc.to_vec();
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
    out
}

fn write_webp_fixture(path: &Path) {
    let mut vp8x = vec![0u8; 10];
    let w = 640u32 - 1;
    let h = 480u32 - 1;
    vp8x[4..7].copy_from_slice(&w.to_le_bytes()[..3]);
    vp8x[7..10].copy_from_slice(&h.to_le_bytes()[..3]);

    let mut body = b"WEBP".to_vec();
    body.extend(riff_chunk(b"VP8X", &vp8x));
    body.extend(riff_chunk(b"XMP ", XMP.as_bytes()));
    body.extend(riff_chunk(b"EXIF", &tiff_with_software("ExifCam 1.0")));
    body.extend(riff_chunk(
        b"C2PA",
        &c2pa_payload("Google", "Google Gemini"),
    ));

    let mut riff = b"RIFF".to_vec();
    riff.extend_from_slice(&(body.len() as u32).to_le_bytes());
    riff.extend_from_slice(&body);
    fs::write(path, riff).unwrap();
}

#[test]
fn png_cabx_c2pa_and_xmp_fields_parse() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("png_fixture.png");
    write_png_fixture(
        &path,
        Some(&c2pa_payload("OpenAI", "OpenAI GPT-4o")),
        Some(XMP),
    );
    let info = inspect_file(&path).unwrap();
    assert_eq!(info.width, Some(8));
    assert_eq!(info.height, Some(8));
    let c2pa = block(&info.blocks, "c2pa");
    assert_eq!(c2pa.format, "c2pa");
    assert!(c2pa.text.contains("signature not verified"));
    assert!(c2pa.text.contains("OpenAI GPT-4o"));
    assert!(c2pa.text.contains("issuer"));
    assert_common_xmp_fields(&info.blocks);
    assert_eq!(block(&info.blocks, "exif_software").text, "ExifCam 1.0");
}

#[test]
fn jpeg_app11_c2pa_xmp_and_exif_software_parse() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("jpeg_fixture.jpg");
    write_jpeg_fixture(&path);
    let info = inspect_file(&path).unwrap();
    assert_eq!(info.width, Some(8));
    assert_eq!(info.height, Some(8));
    let c2pa = block(&info.blocks, "c2pa");
    assert!(c2pa.text.contains("OpenAI GPT-4o"));
    assert!(
        !c2pa.text.contains("truncated"),
        "two small APP11 segments should fit under the 128 KiB cap: {}",
        c2pa.text
    );
    assert_common_xmp_fields(&info.blocks);
    assert_eq!(block(&info.blocks, "exif_software").text, "ExifCam 1.0");
}

#[test]
fn webp_c2pa_xmp_and_exif_software_parse() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("webp_fixture.webp");
    write_webp_fixture(&path);
    let info = inspect_file(&path).unwrap();
    assert_eq!(info.width, Some(640));
    assert_eq!(info.height, Some(480));
    let c2pa = block(&info.blocks, "c2pa");
    assert!(c2pa.text.contains("Google Gemini"));
    assert_common_xmp_fields(&info.blocks);
    assert_eq!(block(&info.blocks, "exif_software").text, "ExifCam 1.0");
}

#[test]
fn c2pa_manifest_is_capped_and_marked_truncated() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large_c2pa.png");
    let mut manifest = c2pa_payload("OpenAI", "OpenAI GPT-4o");
    let marker_tail = b"TAIL_MARKER_BEYOND_CAP";
    manifest.resize(140 * 1024, 0);
    manifest.extend_from_slice(marker_tail);
    write_png_fixture(&path, Some(&manifest), None);

    let info = inspect_file(&path).unwrap();
    let c2pa = block(&info.blocks, "c2pa");
    assert!(c2pa.text.contains("truncated at 128 KiB"));
    assert!(c2pa.text.contains("131072 bytes read"));
    assert!(c2pa.text.contains("OpenAI GPT-4o"));
    assert!(!c2pa.text.contains("TAIL_MARKER_BEYOND_CAP"));
    assert!(
        c2pa.text.chars().count() < 33 * 1024,
        "preview stays bounded: {} chars",
        c2pa.text.chars().count()
    );
}

#[test]
fn raw_metadata_pipeline_exposes_c2pa_and_xmp_blocks() {
    use meirai_lens_engine::db::{add_root, open_catalog};
    use meirai_lens_engine::index::{raw_block_infos, read_raw_metadata, scan_root};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("library");
    fs::create_dir_all(&root).unwrap();
    let png = root.join("generated.png");
    write_png_fixture(
        &png,
        Some(&c2pa_payload("Google", "Google Gemini")),
        Some(XMP),
    );
    let db = dir.path().join("catalog.sqlite");
    let mut conn = open_catalog(&db).unwrap();
    let root_id = add_root(&conn, &root.to_string_lossy()).unwrap();
    scan_root(&mut conn, root_id, &root.to_string_lossy(), |_| {}).unwrap();
    let id: i64 = conn
        .query_row(
            "SELECT id FROM images WHERE filename='generated.png'",
            [],
            |r| r.get(0),
        )
        .unwrap();

    let infos = raw_block_infos(&conn, id).unwrap();
    let keys: Vec<&str> = infos.iter().map(|b| b.key.as_str()).collect();
    assert!(keys.contains(&"c2pa"), "raw block info keys: {keys:?}");
    assert!(keys.contains(&"xmp"));
    assert!(keys.contains(&"xmp_creator_tool"));
    assert!(infos.iter().any(|b| b.key == "c2pa" && b.format == "c2pa"));

    let raw = read_raw_metadata(&conn, id).unwrap();
    assert!(raw.error.is_none());
    assert!(block(&raw.blocks, "c2pa").text.contains("Google Gemini"));
    assert_common_xmp_fields(&raw.blocks);
}

#[test]
fn png_metadata_parses_without_any_pixel_data() {
    // A metadata-only PNG: IHDR + caBX + IEND, no IDAT chunk at all. If the
    // reader touched pixel data it could not parse this file.
    fn chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut c = (data.len() as u32).to_be_bytes().to_vec();
        c.extend_from_slice(kind);
        c.extend_from_slice(data);
        c.extend_from_slice(&[0u8; 4]); // reader ignores CRCs
        c
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("metadata_only.png");
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&320u32.to_be_bytes());
    ihdr.extend_from_slice(&200u32.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut png_bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    png_bytes.extend(chunk(b"IHDR", &ihdr));
    png_bytes.extend(chunk(
        b"caBX",
        &c2pa_payload("Adobe", "Adobe Firefly Image 3"),
    ));
    png_bytes.extend(chunk(b"IEND", &[]));
    fs::write(&path, png_bytes).unwrap();

    let info = inspect_file(&path).unwrap();
    assert_eq!((info.width, info.height), (Some(320), Some(200)));
    let c2pa = block(&info.blocks, "c2pa");
    assert!(c2pa.text.contains("Adobe Firefly Image 3"));
}

#[test]
fn xmp_field_extractor_handles_element_text_attributes_and_entities() {
    // Covered through inspect_file fixtures above; this checks nested/prefixed
    // forms through a second small XMP packet in the same PNG helper.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("entities.png");
    let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description xmlns:photoshop="http://ns.adobe.com/photoshop/1.0/"><photoshop:Credit>Studio &amp; Friends</photoshop:Credit></rdf:Description></rdf:RDF></x:xmpmeta>"#;
    write_png_fixture(&path, None, Some(xmp));
    let info = inspect_file(&path).unwrap();
    assert_eq!(block(&info.blocks, "xmp_credit").text, "Studio & Friends");
    assert!(!info.blocks.iter().any(|b| b.key == "c2pa"));
}
