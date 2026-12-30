//! Container parsing and AI metadata adapters.
//!
//! The container readers deliberately do not decode pixels. They only walk
//! headers and metadata chunks, which keeps indexing I/O tiny and safe against
//! malformed files. Raw blocks are returned to the caller for the on-demand
//! inspector viewer and are never stored wholesale in the catalog.

use crate::model::{MetaPair, RawBlock};
use serde_json::Value;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// v2: generator-origin classification (M1-03/M1-04) is stored in the catalog
/// columns added by schema v3. v3: improved C2PA vendor matching discovered by
/// the M1-06 real-library audit (CBOR-glued OpenAI/ChatGPT strings; reject
/// random `^XAI` certificate bytes). Bumping this version makes the next scan
/// backfill generator fields for existing rows (metadata only).
pub const PARSER_VERSION: u32 = 3;

const MAX_TEXT_BLOCK: usize = 16 * 1024 * 1024;
const MAX_DECOMPRESSED: usize = 32 * 1024 * 1024;
/// Maximum number of C2PA manifest bytes read from a PNG `caBX`, JPEG APP11,
/// or WebP `C2PA` payload. Larger manifests are clipped and marked truncated;
/// signatures are never verified and no pixel data is touched.
const MAX_C2PA_MANIFEST: usize = 128 * 1024;
/// Maximum size of the human-readable C2PA preview stored in a raw block.
const MAX_C2PA_PREVIEW_CHARS: usize = 32 * 1024;
/// XMP field extraction scans only a bounded prefix of the XMP packet.
const MAX_XMP_FIELD_SCAN: usize = 256 * 1024;
pub const MAX_SEARCH_EXTRA_CHARS: usize = 8 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImageFormat {
    #[default]
    Png,
    Jpeg,
    Webp,
}

impl ImageFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpeg",
            ImageFormat::Webp => "webp",
        }
    }

    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "png" => Some(ImageFormat::Png),
            "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
            "webp" => Some(ImageFormat::Webp),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct InspectedFile {
    pub format: ImageFormat,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub blocks: Vec<RawBlock>,
}

#[derive(Clone, Debug, Default)]
pub struct ExtractedMetadata {
    pub source: Option<String>,
    pub prompt: Option<String>,
    pub negative_prompt: Option<String>,
    pub model: Option<String>,
    pub model_hash: Option<String>,
    pub vae: Option<String>,
    pub sampler: Option<String>,
    pub scheduler: Option<String>,
    pub steps: Option<i64>,
    pub cfg_scale: Option<f64>,
    pub seed: Option<String>,
    pub clip_skip: Option<i64>,
    pub extras: Vec<MetaPair>,
}

impl ExtractedMetadata {
    pub fn has_any_field(&self) -> bool {
        self.source.is_some()
            || self.prompt.is_some()
            || self.negative_prompt.is_some()
            || self.model.is_some()
            || self.sampler.is_some()
            || self.steps.is_some()
            || self.seed.is_some()
    }

    /// Flattened, length-capped text used for the FTS `extra` column.
    pub fn searchable_extra_text(&self) -> String {
        let mut out = String::new();
        for pair in &self.extras {
            if !out.is_empty() {
                out.push_str("; ");
            }
            out.push_str(&pair.key);
            out.push_str(": ");
            out.push_str(&pair.value);
            if out.len() >= MAX_SEARCH_EXTRA_CHARS {
                break;
            }
        }
        truncate_chars(&out, MAX_SEARCH_EXTRA_CHARS)
    }

    fn push_extra(&mut self, key: impl Into<String>, value: impl Into<String>) {
        let key = key.into();
        let value = value.into();
        if value.trim().is_empty() || self.extras.iter().any(|p| p.key == key) {
            return;
        }
        self.extras.push(MetaPair { key, value });
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    s.chars().take(max).collect()
}

pub fn clean_optional(s: String) -> Option<String> {
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        Some(truncate_chars(t, 32 * 1024))
    }
}

// ---------------------------------------------------------------------------
// Container readers
// ---------------------------------------------------------------------------

pub fn inspect_file(path: &Path) -> Result<InspectedFile, String> {
    inspect_file_with_limit(path, MAX_TEXT_BLOCK, MAX_DECOMPRESSED)
}

pub fn inspect_file_with_limit(
    path: &Path,
    max_block: usize,
    max_decompressed: usize,
) -> Result<InspectedFile, String> {
    let mut file = File::open(path).map_err(|e| format!("open: {e}"))?;
    let mut sig = [0u8; 12];
    let n = file.read(&mut sig).map_err(|e| format!("read: {e}"))?;
    if n < 12 {
        return Err("file too short".into());
    }
    file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
    if sig.starts_with(b"\x89PNG\r\n\x1a\n") {
        read_png(&mut file, max_block, max_decompressed)
    } else if sig.starts_with(&[0xFF, 0xD8, 0xFF]) {
        read_jpeg(&mut file, max_block)
    } else if &sig[0..4] == b"RIFF" && &sig[8..12] == b"WEBP" {
        read_webp(&mut file, max_block)
    } else {
        Err("unsupported image container".into())
    }
}

fn read_png(
    file: &mut File,
    max_block: usize,
    max_decompressed: usize,
) -> Result<InspectedFile, String> {
    let mut out = InspectedFile {
        format: ImageFormat::Png,
        ..Default::default()
    };
    file.seek(SeekFrom::Start(8)).map_err(|e| e.to_string())?;
    let mut hdr = [0u8; 8];
    loop {
        if file.read_exact(&mut hdr).is_err() {
            break;
        }
        let len = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as usize;
        let typ = [hdr[4], hdr[5], hdr[6], hdr[7]];
        match &typ {
            b"IHDR" => {
                let mut data = [0u8; 13];
                file.read_exact(&mut data).map_err(|e| e.to_string())?;
                out.width = Some(u32::from_be_bytes([data[0], data[1], data[2], data[3]]));
                out.height = Some(u32::from_be_bytes([data[4], data[5], data[6], data[7]]));
                file.seek(SeekFrom::Current(4)).map_err(|e| e.to_string())?;
            }
            b"IEND" => break,
            b"caBX" => {
                // C2PA manifest store: read a capped prefix only, then seek over
                // the remainder. This chunk is metadata, never pixel data.
                let read_len = len.min(MAX_C2PA_MANIFEST);
                let mut data = vec![0u8; read_len];
                if read_len > 0 {
                    file.read_exact(&mut data).map_err(|e| e.to_string())?;
                }
                file.seek(SeekFrom::Current((len - read_len + 4) as i64))
                    .map_err(|e| e.to_string())?;
                push_c2pa_block(&mut out.blocks, &data, len > read_len);
            }
            b"eXIf" => {
                if len > max_block {
                    file.seek(SeekFrom::Current((len + 4) as i64))
                        .map_err(|e| e.to_string())?;
                    continue;
                }
                let mut data = vec![0u8; len];
                file.read_exact(&mut data).map_err(|e| e.to_string())?;
                file.seek(SeekFrom::Current(4)).map_err(|e| e.to_string())?;
                let tiff = data.strip_prefix(b"Exif\0\0").unwrap_or(&data);
                for block in exif_text_blocks(tiff) {
                    push_block(&mut out.blocks, block);
                }
            }
            b"tEXt" | b"zTXt" | b"iTXt" => {
                if len > max_block {
                    file.seek(SeekFrom::Current((len + 4) as i64))
                        .map_err(|e| e.to_string())?;
                    continue;
                }
                let mut data = vec![0u8; len];
                file.read_exact(&mut data).map_err(|e| e.to_string())?;
                file.seek(SeekFrom::Current(4)).map_err(|e| e.to_string())?;
                if let Ok(block) = parse_png_text(&typ, &data, max_block, max_decompressed) {
                    if block.key == "xmp" || block.format == "xml" {
                        push_xmp_blocks(&mut out.blocks, &block.text, max_block);
                    } else {
                        push_block(&mut out.blocks, block);
                    }
                }
            }
            _ => {
                file.seek(SeekFrom::Current((len + 4) as i64))
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(out)
}

fn parse_png_text(
    typ: &[u8; 4],
    data: &[u8],
    max_block: usize,
    max_decompressed: usize,
) -> Result<RawBlock, String> {
    let nul = data.iter().position(|&b| b == 0).ok_or("missing keyword")?;
    let mut key = String::from_utf8_lossy(&data[..nul]).to_string();
    if key.eq_ignore_ascii_case("XML:com.adobe.xmp") {
        key = "xmp".into();
    }
    let rest = &data[nul + 1..];
    let text = match typ {
        b"tEXt" => decode_text(rest),
        b"zTXt" => {
            if rest.is_empty() || rest[0] != 0 {
                return Err("unsupported zTXt compression".into());
            }
            let raw = zlib_decompress(&rest[1..], max_decompressed)?;
            decode_text(&raw)
        }
        b"iTXt" => {
            if rest.len() < 2 {
                return Err("bad iTXt".into());
            }
            let compressed = rest[0] == 1;
            let lang_end = rest[2..]
                .iter()
                .position(|&b| b == 0)
                .ok_or("bad iTXt language")?
                + 2;
            let trans_start = lang_end + 1;
            let trans_end = rest[trans_start..]
                .iter()
                .position(|&b| b == 0)
                .ok_or("bad iTXt translated keyword")?
                + trans_start;
            let body = &rest[trans_end + 1..];
            if compressed {
                let raw = zlib_decompress(body, max_decompressed)?;
                String::from_utf8_lossy(&raw).to_string()
            } else {
                String::from_utf8_lossy(body).to_string()
            }
        }
        _ => return Err("not a text chunk".into()),
    };
    let text = truncate_chars(&text, max_block);
    let mut block = RawBlock {
        format: infer_block_format(&key, &text).into(),
        key,
        text,
    };
    if block.key.is_empty() {
        block.key = "text".into();
    }
    Ok(block)
}

fn push_block(blocks: &mut Vec<RawBlock>, block: RawBlock) {
    let mut key = block.key.clone();
    let mut i = 2;
    while blocks.iter().any(|b| b.key == key) {
        key = format!("{}#{i}", block.key);
        i += 1;
    }
    blocks.push(RawBlock { key, ..block });
}

/// Build a bounded, human-readable preview of a C2PA manifest. The manifest is
/// usually CBOR/JUMBF binary; printable strings contain the useful fields
/// (`c2pa.claim_generator`, issuer, actions, JSON payloads) without storing the
/// full binary or verifying signatures.
fn c2pa_preview(bytes: &[u8], truncated: bool) -> (String, usize) {
    let mut out = String::new();
    if truncated {
        out.push_str(&format!(
            "C2PA manifest preview ({} bytes read, truncated at 128 KiB; signature not verified; printable strings only)\n",
            bytes.len()
        ));
    } else {
        out.push_str(&format!(
            "C2PA manifest preview ({} bytes; signature not verified; printable strings only)\n",
            bytes.len()
        ));
    }
    let mut seen = std::collections::HashSet::new();
    let mut out_chars = out.chars().count();
    let mut i = 0usize;
    while i < bytes.len() && out_chars < MAX_C2PA_PREVIEW_CHARS {
        if !(0x20..=0x7e).contains(&bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && (0x20..=0x7e).contains(&bytes[i]) {
            i += 1;
        }
        let raw = String::from_utf8_lossy(&bytes[start..i]);
        let run = raw.trim();
        if run.len() < 4 {
            continue;
        }
        // Split very long printable runs (embedded JSON/minified text) so the
        // raw viewer stays readable and one string cannot dominate the preview.
        for chunk in run.as_bytes().chunks(400) {
            let line = String::from_utf8_lossy(chunk).trim().to_string();
            if line.len() < 4 || !seen.insert(line.clone()) {
                continue;
            }
            let line_chars = line.chars().count();
            if out_chars + line_chars + 1 > MAX_C2PA_PREVIEW_CHARS {
                break;
            }
            out.push_str(&line);
            out.push('\n');
            out_chars += line_chars + 1;
        }
    }
    (out, bytes.len())
}

fn push_c2pa_block(blocks: &mut Vec<RawBlock>, bytes: &[u8], truncated: bool) {
    if bytes.is_empty() {
        return;
    }
    let (text, _) = c2pa_preview(bytes, truncated);
    push_block(
        blocks,
        RawBlock {
            key: "c2pa".into(),
            format: "c2pa".into(),
            text,
        },
    );
}

fn jumbf_app11_looks_like_c2pa(payload: &[u8]) -> bool {
    // JPEG C2PA manifests use JUMBF APP11 segments starting with the "JP"
    // signature and carrying a "c2pa" box label.
    payload.starts_with(b"JP") && payload.windows(4).any(|w| w.eq_ignore_ascii_case(b"c2pa"))
}

fn truncate_at_char_boundary(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn decode_xml_entities(input: &str) -> String {
    let mut out = input
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'");
    // Basic numeric entities (&#NN; and &#xHH;).
    if out.contains("&#") {
        let mut decoded = String::with_capacity(out.len());
        let chars: Vec<char> = out.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            if chars[i] == '&' && i + 2 < chars.len() && chars[i + 1] == '#' {
                let mut j = i + 2;
                let mut hex = false;
                if j < chars.len() && (chars[j] == 'x' || chars[j] == 'X') {
                    hex = true;
                    j += 1;
                }
                let start = j;
                while j < chars.len() && chars[j] != ';' && j - start < 8 {
                    j += 1;
                }
                if j < chars.len() && chars[j] == ';' && j > start {
                    let digits: String = chars[start..j].iter().collect();
                    let code = u32::from_str_radix(&digits, if hex { 16 } else { 10 }).ok();
                    if let Some(ch) = code.and_then(char::from_u32) {
                        decoded.push(ch);
                        i = j + 1;
                        continue;
                    }
                }
            }
            decoded.push(chars[i]);
            i += 1;
        }
        out = decoded;
    }
    out
}

/// Extract one XMP field by local name. Supports element text
/// (`<xmp:CreatorTool>…</xmp:CreatorTool>`), attributes
/// (`xmp:CreatorTool="…"`), and arbitrary namespace prefixes.
fn xmp_local_field(xml: &str, local_name: &str) -> Option<String> {
    let name_len = local_name.len();
    let mut search = 0usize;
    while search + name_len <= xml.len() {
        let Some(rel) = xml[search..].find(local_name) else {
            break;
        };
        let pos = search + rel;
        search = pos + name_len;
        if !xml.is_char_boundary(pos) || !xml.is_char_boundary(pos + name_len) {
            continue;
        }
        let before = xml[..pos].chars().next_back();
        let after = xml[pos + name_len..].chars().next();
        let before_ok = matches!(
            before,
            Some(':') | Some('<') | Some(' ') | Some('\t') | Some('\n') | Some('\r')
        );
        let after_ok = matches!(
            after,
            Some('>') | Some('=') | Some(' ') | Some('\t') | Some('\n') | Some('\r') | Some('/')
        );
        if !before_ok || !after_ok {
            continue;
        }
        let rest = xml[pos + name_len..].trim_start();
        let raw_value = if let Some(attr) = rest.strip_prefix('=') {
            let attr = attr.trim_start();
            let quote = attr.chars().next()?;
            if quote != '"' && quote != '\'' {
                continue;
            }
            let inner = &attr[quote.len_utf8()..];
            inner.split(quote).next()
        } else if let Some(gt) = rest.strip_prefix('>') {
            let end = gt.find('<')?;
            Some(gt[..end].trim())
        } else {
            None
        };
        if let Some(value) = raw_value {
            let decoded = decode_xml_entities(value.trim());
            let decoded = decoded.trim();
            if !decoded.is_empty() {
                return Some(truncate_chars(decoded, 1024));
            }
        }
    }
    None
}

/// Push the raw XMP packet plus the small generator-relevant fields used by
/// the generator-origin check. The raw XMP block remains available in the raw
/// viewer; field extraction scans only a bounded prefix.
fn push_xmp_blocks(blocks: &mut Vec<RawBlock>, xmp_text: &str, max_block: usize) {
    let text = truncate_chars(xmp_text, max_block);
    push_block(
        blocks,
        RawBlock {
            key: "xmp".into(),
            format: "xml".into(),
            text,
        },
    );
    let scan = truncate_at_char_boundary(xmp_text, MAX_XMP_FIELD_SCAN);
    for (local, key) in [
        ("CreatorTool", "xmp_creator_tool"),
        ("Software", "xmp_software"),
        ("Credit", "xmp_credit"),
        ("DigitalSourceType", "xmp_digital_source_type"),
    ] {
        if let Some(value) = xmp_local_field(scan, local) {
            push_block(
                blocks,
                RawBlock {
                    key: key.into(),
                    format: "text".into(),
                    text: value,
                },
            );
        }
    }
}

fn decode_text(bytes: &[u8]) -> String {
    // A1111 writes UTF-8 into tEXt even though PNG specifies Latin-1. Prefer
    // valid UTF-8, then fall back to Latin-1.
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

fn zlib_decompress(data: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    let decoder = flate2::read::ZlibDecoder::new(data);
    let mut out = Vec::new();
    decoder
        .take((limit + 1) as u64)
        .read_to_end(&mut out)
        .map_err(|e| format!("zlib: {e}"))?;
    if out.len() > limit {
        return Err("decompressed metadata exceeds size limit".into());
    }
    Ok(out)
}

fn infer_block_format(key: &str, text: &str) -> &'static str {
    let trimmed = text.trim_start();
    let json_hint = matches!(
        key.to_ascii_lowercase().as_str(),
        "prompt"
            | "workflow"
            | "comment"
            | "user_comment"
            | "xp_comment"
            | "invokeai_metadata"
            | "sd-metadata"
            | "parameters"
    ) || key.to_ascii_lowercase().contains("metadata");
    if json_hint
        && (trimmed.starts_with('{') || trimmed.starts_with('['))
        && serde_json::from_str::<Value>(trimmed).is_ok()
    {
        return "json";
    }
    if key.eq_ignore_ascii_case("xmp")
        || key.eq_ignore_ascii_case("XML:com.adobe.xmp")
        || trimmed.starts_with("<?xpacket")
        || trimmed.starts_with("<x:xmpmeta")
        || trimmed.starts_with("<rdf:RDF")
    {
        return "xml";
    }
    "text"
}

fn read_jpeg(file: &mut File, max_block: usize) -> Result<InspectedFile, String> {
    let mut out = InspectedFile {
        format: ImageFormat::Jpeg,
        ..Default::default()
    };
    // C2PA manifests can span multiple APP11 segments; buffer a capped prefix.
    let mut c2pa_bytes: Vec<u8> = Vec::new();
    let mut c2pa_truncated = false;
    file.seek(SeekFrom::Start(2)).map_err(|e| e.to_string())?;
    loop {
        let mut b = [0u8; 1];
        if file.read_exact(&mut b).is_err() {
            break;
        }
        if b[0] != 0xFF {
            continue;
        }
        let mut marker = [0u8; 1];
        loop {
            if file.read_exact(&mut marker).is_err() {
                return Ok(out);
            }
            if marker[0] != 0xFF {
                break;
            }
        }
        let m = marker[0];
        if m == 0xD9 || m == 0xDA {
            // End of image / start of scan. Header metadata is complete.
            break;
        }
        if (0xD0..=0xD7).contains(&m) || m == 0x01 || (0xD8..=0xDF).contains(&m) {
            continue;
        }
        let mut len_buf = [0u8; 2];
        if file.read_exact(&mut len_buf).is_err() {
            break;
        }
        let len = u16::from_be_bytes(len_buf) as usize;
        if len < 2 {
            break;
        }
        let payload_len = len - 2;
        // SOF0..SOF3, SOF5..SOF7, SOF9..SOF11, SOF13..SOF15
        if matches!(
            m,
            0xC0 | 0xC1
                | 0xC2
                | 0xC3
                | 0xC5
                | 0xC6
                | 0xC7
                | 0xC9
                | 0xCA
                | 0xCB
                | 0xCD
                | 0xCE
                | 0xCF
        ) && payload_len >= 5
        {
            let mut d = [0u8; 5];
            file.read_exact(&mut d).map_err(|e| e.to_string())?;
            out.height = Some(u16::from_be_bytes([d[1], d[2]]) as u32);
            out.width = Some(u16::from_be_bytes([d[3], d[4]]) as u32);
            file.seek(SeekFrom::Current((payload_len - 5) as i64))
                .map_err(|e| e.to_string())?;
            continue;
        }
        if payload_len > max_block {
            file.seek(SeekFrom::Current(payload_len as i64))
                .map_err(|e| e.to_string())?;
            continue;
        }
        let mut payload = vec![0u8; payload_len];
        file.read_exact(&mut payload).map_err(|e| e.to_string())?;
        if m == 0xE1 && payload.starts_with(b"Exif\0\0") {
            for block in exif_text_blocks(&payload[6..]) {
                push_block(&mut out.blocks, block);
            }
        } else if m == 0xE1 && payload.starts_with(b"http://ns.adobe.com/xap/1.0/\0") {
            let text = String::from_utf8_lossy(&payload[29..]).to_string();
            push_xmp_blocks(&mut out.blocks, &text, max_block);
        } else if m == 0xEB && jumbf_app11_looks_like_c2pa(&payload) {
            let remaining = MAX_C2PA_MANIFEST.saturating_sub(c2pa_bytes.len());
            if remaining == 0 {
                c2pa_truncated = true;
            } else {
                let take = remaining.min(payload.len());
                c2pa_bytes.extend_from_slice(&payload[..take]);
                if take < payload.len() {
                    c2pa_truncated = true;
                }
            }
        } else if m == 0xFE {
            let text = decode_text(&payload);
            let block = RawBlock {
                format: infer_block_format("comment", &text).into(),
                key: "comment".into(),
                text: truncate_chars(&text, max_block),
            };
            push_block(&mut out.blocks, block);
        }
    }
    if !c2pa_bytes.is_empty() {
        push_c2pa_block(&mut out.blocks, &c2pa_bytes, c2pa_truncated);
    }
    Ok(out)
}

/// Minimal TIFF/EXIF reader for text-bearing tags only. No pixel data and no
/// heavy dependencies are involved.
fn exif_text_blocks(tiff: &[u8]) -> Vec<RawBlock> {
    let mut blocks = Vec::new();
    let Some((le, ifd0)) = tiff_header(tiff) else {
        return blocks;
    };
    let report = read_ifd(tiff, le, ifd0, 0);
    let mut description = None;
    let mut user_comment = None;
    let mut xp_comment = None;
    let mut software = None;
    let mut exif_ifd = None;
    for (tag, typ, count, value_field) in report {
        match tag {
            0x010E => description = read_ascii(tiff, le, typ, count, value_field),
            0x0131 => software = read_ascii(tiff, le, typ, count, value_field),
            0x8769 => exif_ifd = Some(read_uint(le, typ, value_field) as usize),
            0x9C9C => xp_comment = read_utf16le(tiff, le, typ, count, value_field),
            _ => {}
        }
    }
    if let Some(off) = exif_ifd {
        for (tag, typ, count, value_field) in read_ifd(tiff, le, off, 0) {
            if tag == 0x9286 {
                user_comment = read_user_comment(tiff, le, typ, count, value_field);
            }
        }
    }
    if let Some(text) = description.filter(|s| !s.trim().is_empty()) {
        let block = RawBlock {
            format: infer_block_format("description", &text).into(),
            key: "exif_description".into(),
            text: truncate_chars(&text, MAX_TEXT_BLOCK),
        };
        blocks.push(block);
    }
    if let Some(text) = user_comment.filter(|s| !s.trim().is_empty()) {
        let looks_like_parameters = text.contains("Steps:") || text.contains("Negative prompt:");
        let (key, format) = if looks_like_parameters {
            ("parameters".to_string(), "text".to_string())
        } else {
            (
                "user_comment".to_string(),
                infer_block_format("comment", &text).to_string(),
            )
        };
        blocks.push(RawBlock {
            key,
            format,
            text: truncate_chars(&text, MAX_TEXT_BLOCK),
        });
    }
    if let Some(text) = xp_comment.filter(|s| !s.trim().is_empty()) {
        blocks.push(RawBlock {
            key: "xp_comment".into(),
            format: infer_block_format("comment", &text).into(),
            text: truncate_chars(&text, MAX_TEXT_BLOCK),
        });
    }
    if let Some(text) = software.filter(|s| !s.trim().is_empty()) {
        blocks.push(RawBlock {
            key: "exif_software".into(),
            format: "text".into(),
            text: truncate_chars(&text, 4096),
        });
    }
    blocks
}

fn tiff_header(tiff: &[u8]) -> Option<(bool, usize)> {
    if tiff.len() < 8 {
        return None;
    }
    let le = match &tiff[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |o: usize| -> Option<u16> {
        tiff.get(o..o + 2).map(|b| {
            if le {
                u16::from_le_bytes([b[0], b[1]])
            } else {
                u16::from_be_bytes([b[0], b[1]])
            }
        })
    };
    let u32_at = |o: usize| -> Option<u32> {
        tiff.get(o..o + 4).map(|b| {
            if le {
                u32::from_le_bytes([b[0], b[1], b[2], b[3]])
            } else {
                u32::from_be_bytes([b[0], b[1], b[2], b[3]])
            }
        })
    };
    if u16_at(2)? != 42 {
        return None;
    }
    Some((le, u32_at(4)? as usize))
}

fn read_ifd(tiff: &[u8], le: bool, off: usize, _depth: usize) -> Vec<(u16, u16, u32, u32)> {
    let mut out = Vec::new();
    let Some(count_bytes) = tiff.get(off..off + 2) else {
        return out;
    };
    let count = if le {
        u16::from_le_bytes([count_bytes[0], count_bytes[1]])
    } else {
        u16::from_be_bytes([count_bytes[0], count_bytes[1]])
    } as usize;
    for i in 0..count.min(512) {
        let e = off + 2 + i * 12;
        let Some(b) = tiff.get(e..e + 12) else {
            break;
        };
        let u16_at = |o: usize| {
            if le {
                u16::from_le_bytes([b[o], b[o + 1]])
            } else {
                u16::from_be_bytes([b[o], b[o + 1]])
            }
        };
        let u32_at = |o: usize| {
            if le {
                u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
            } else {
                u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
            }
        };
        out.push((u16_at(0), u16_at(2), u32_at(4), u32_at(8)));
    }
    out
}

fn read_uint(le: bool, typ: u16, value_field: u32) -> u64 {
    if typ == 3 {
        if le {
            (value_field & 0xFFFF) as u64
        } else {
            (value_field >> 16) as u64
        }
    } else {
        value_field as u64
    }
}

fn tag_bytes<'a>(
    tiff: &'a [u8],
    le: bool,
    typ: u16,
    count: u32,
    value_field: u32,
) -> Option<&'a [u8]> {
    let unit = match typ {
        1 | 2 | 6 | 7 => 1usize,
        3 | 8 => 2,
        4 | 9 | 11 => 4,
        5 | 10 | 12 => 8,
        _ => return None,
    };
    let total = (count as usize).checked_mul(unit)?;
    if total <= 4 {
        let start = {
            // The 4-byte value field sits inside the 12-byte entry; we cannot
            // recover its position from the value alone, so callers for short
            // fields use dedicated helpers. This path is only for offsets.
            let _ = le;
            0
        };
        let _ = start;
        None
    } else {
        let off = value_field as usize;
        tiff.get(off..off + total)
    }
}

fn read_ascii(tiff: &[u8], le: bool, typ: u16, count: u32, value_field: u32) -> Option<String> {
    let bytes = if count as usize <= 4 {
        let raw = if le {
            value_field.to_le_bytes()
        } else {
            value_field.to_be_bytes()
        };
        let mut v = raw.to_vec();
        v.truncate(count as usize);
        v
    } else {
        tag_bytes(tiff, le, typ, count, value_field)?.to_vec()
    };
    let bytes = bytes
        .into_iter()
        .take_while(|&b| b != 0)
        .collect::<Vec<u8>>();
    Some(decode_text(&bytes))
}

fn read_utf16le(tiff: &[u8], le: bool, typ: u16, count: u32, value_field: u32) -> Option<String> {
    let bytes = if count as usize <= 4 {
        let raw = if le {
            value_field.to_le_bytes()
        } else {
            value_field.to_be_bytes()
        };
        raw.into_iter().take(count as usize).collect::<Vec<u8>>()
    } else {
        tag_bytes(tiff, le, typ, count, value_field)?.to_vec()
    };
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&u| u != 0)
        .collect();
    Some(String::from_utf16_lossy(&units))
}

fn read_user_comment(
    tiff: &[u8],
    le: bool,
    typ: u16,
    count: u32,
    value_field: u32,
) -> Option<String> {
    if typ == 2 {
        return read_ascii(tiff, le, typ, count, value_field);
    }
    let bytes = if count as usize <= 4 {
        return None;
    } else {
        tag_bytes(tiff, le, typ, count, value_field)?
    };
    if bytes.len() < 8 {
        return Some(decode_text(bytes));
    }
    let prefix = &bytes[..8];
    let body = &bytes[8..];
    if prefix.starts_with(b"UNICODE") {
        let body = body
            .strip_prefix(&[0xFE, 0xFF])
            .map(|b| (true, b))
            .unwrap_or((false, body));
        let (be, body) = body;
        if body.starts_with(&[0xFF, 0xFE]) {
            let units: Vec<u16> = body[2..]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .take_while(|&u| u != 0)
                .collect();
            return Some(String::from_utf16_lossy(&units));
        }
        if body.starts_with(&[0xFE, 0xFF]) {
            let units: Vec<u16> = body[2..]
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .take_while(|&u| u != 0)
                .collect();
            return Some(String::from_utf16_lossy(&units));
        }
        if let Ok(s) = std::str::from_utf8(body) {
            if !s.contains('\u{0}') {
                return Some(s.to_string());
            }
        }
        let units: Vec<u16> = body
            .chunks_exact(2)
            .map(|c| {
                if be {
                    u16::from_be_bytes([c[0], c[1]])
                } else {
                    u16::from_be_bytes([c[0], c[1]])
                }
            })
            .take_while(|&u| u != 0)
            .collect();
        return Some(String::from_utf16_lossy(&units));
    }
    if prefix.starts_with(b"ASCII") {
        let body = body
            .iter()
            .copied()
            .take_while(|&b| b != 0)
            .collect::<Vec<u8>>();
        return Some(decode_text(&body));
    }
    Some(decode_text(bytes).trim_matches('\u{0}').to_string())
}

fn read_webp(file: &mut File, max_block: usize) -> Result<InspectedFile, String> {
    let mut out = InspectedFile {
        format: ImageFormat::Webp,
        ..Default::default()
    };
    file.seek(SeekFrom::Start(12)).map_err(|e| e.to_string())?;
    let mut hdr = [0u8; 8];
    loop {
        if file.read_exact(&mut hdr).is_err() {
            break;
        }
        let fourcc = &hdr[0..4];
        let len = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
        let padded = len + (len & 1);
        match fourcc {
            b"VP8X" if len >= 10 => {
                let mut d = [0u8; 10];
                file.read_exact(&mut d).map_err(|e| e.to_string())?;
                let w = 1 + (d[4] as u32 | (d[5] as u32) << 8 | (d[6] as u32) << 16);
                let h = 1 + (d[7] as u32 | (d[8] as u32) << 8 | (d[9] as u32) << 16);
                out.width = Some(w);
                out.height = Some(h);
                file.seek(SeekFrom::Current((padded - 10) as i64))
                    .map_err(|e| e.to_string())?;
            }
            b"VP8 " if len >= 10 => {
                let mut d = [0u8; 10];
                file.read_exact(&mut d).map_err(|e| e.to_string())?;
                if d[3] == 0x9d && d[4] == 0x01 && d[5] == 0x2a {
                    out.width = Some(u16::from_le_bytes([d[6], d[7]]) as u32 & 0x3FFF);
                    out.height = Some(u16::from_le_bytes([d[8], d[9]]) as u32 & 0x3FFF);
                }
                file.seek(SeekFrom::Current((padded - 10) as i64))
                    .map_err(|e| e.to_string())?;
            }
            b"VP8L" if len >= 5 => {
                let mut d = [0u8; 5];
                file.read_exact(&mut d).map_err(|e| e.to_string())?;
                if d[0] == 0x2f {
                    let bits = u32::from_le_bytes([d[1], d[2], d[3], d[4]]);
                    out.width = Some((bits & 0x3FFF) + 1);
                    out.height = Some(((bits >> 14) & 0x3FFF) + 1);
                }
                file.seek(SeekFrom::Current((padded - 5) as i64))
                    .map_err(|e| e.to_string())?;
            }
            b"C2PA" | b"c2pa" => {
                let read_len = len.min(MAX_C2PA_MANIFEST);
                let mut d = vec![0u8; read_len];
                if read_len > 0 {
                    file.read_exact(&mut d).map_err(|e| e.to_string())?;
                }
                file.seek(SeekFrom::Current((padded - read_len) as i64))
                    .map_err(|e| e.to_string())?;
                push_c2pa_block(&mut out.blocks, &d, len > read_len);
            }
            b"EXIF" | b"XMP " if len <= max_block => {
                let mut d = vec![0u8; len];
                file.read_exact(&mut d).map_err(|e| e.to_string())?;
                file.seek(SeekFrom::Current((len & 1) as i64))
                    .map_err(|e| e.to_string())?;
                if fourcc == b"EXIF" {
                    if let Some(tiff) = d.strip_prefix(b"Exif\0\0") {
                        for block in exif_text_blocks(tiff) {
                            push_block(&mut out.blocks, block);
                        }
                    } else {
                        for block in exif_text_blocks(&d) {
                            push_block(&mut out.blocks, block);
                        }
                    }
                } else {
                    let text = String::from_utf8_lossy(&d).to_string();
                    push_xmp_blocks(&mut out.blocks, &text, max_block);
                }
            }
            _ => {
                file.seek(SeekFrom::Current(padded as i64))
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Adapter dispatch
// ---------------------------------------------------------------------------

/// Extract normalized generation metadata from container text blocks.
pub fn extract_metadata(blocks: &[RawBlock]) -> ExtractedMetadata {
    // 1. Automatic1111/Forge/SD.Next `parameters` is the most reliable format.
    if let Some(block) = find_block(blocks, "parameters") {
        if block.format != "json" {
            if let Some(parsed) = parse_a1111(&block.text) {
                if parsed.has_any_field() {
                    return parsed;
                }
            }
        }
        if let Some(parsed) = parse_json_block(block, JsonDialect::Generic) {
            if parsed.has_any_field() {
                return parsed;
            }
        }
    }
    // 1b. A1111 parameters stored in an EXIF UserComment / JPEG comment.
    for block in blocks {
        if matches!(
            block.key.as_str(),
            "user_comment" | "comment" | "xp_comment" | "exif_description"
        ) {
            if looks_like_a1111_text(&block.text) {
                if let Some(parsed) = parse_a1111(&block.text) {
                    if parsed.has_any_field() {
                        return parsed;
                    }
                }
            }
            // Fooocus and some tools store JSON in EXIF UserComment rather than
            // in a PNG text chunk. Try the generic JSON dialect on those blocks.
            if block.text.trim_start().starts_with('{') {
                let as_json = RawBlock {
                    format: "json".into(),
                    ..block.clone()
                };
                if let Some(parsed) = parse_json_block(&as_json, JsonDialect::Generic) {
                    if parsed.has_any_field() {
                        return parsed;
                    }
                }
            }
        }
    }
    // 2. InvokeAI JSON.
    for key in ["invokeai_metadata", "sd-metadata"] {
        if let Some(block) = find_block(blocks, key) {
            if let Some(parsed) = parse_json_block(block, JsonDialect::InvokeAi) {
                if parsed.has_any_field() {
                    return parsed;
                }
            }
        }
    }
    // 3. NovelAI JSON.
    if let Some(block) = find_block(blocks, "Comment") {
        if let Some(parsed) = parse_json_block(block, JsonDialect::NovelAi) {
            if parsed.has_any_field() {
                return parsed;
            }
        }
    }
    // 4. ComfyUI API prompt graph.
    if let Some(block) = find_block(blocks, "prompt") {
        if block.format == "json" {
            if let Some(parsed) = parse_comfy_prompt(&block.text) {
                if parsed.has_any_field() {
                    return parsed;
                }
            }
        }
    }
    // 5. Other JSON text blocks (Fooocus, SwarmUI, metadata saver nodes, ...).
    for block in blocks {
        if block.format == "json" && block.key != "workflow" && block.key != "workflow#2" {
            if let Some(parsed) = parse_json_block(block, JsonDialect::Generic) {
                if parsed.has_any_field() {
                    return parsed;
                }
            }
        }
    }
    // 6. Plain text fallbacks in less common keys.
    for block in blocks {
        if block.key == "Description" || block.key == "description" || block.key == "prompt_text" {
            if looks_like_a1111_text(&block.text) {
                if let Some(parsed) = parse_a1111(&block.text) {
                    if parsed.has_any_field() {
                        return parsed;
                    }
                }
            }
            let mut m = ExtractedMetadata::default();
            if let Some(p) = clean_optional(block.text.clone()) {
                m.prompt = Some(p);
                m.source = Some("embedded_text".into());
                return m;
            }
        }
    }
    ExtractedMetadata::default()
}

/// Plain text blocks (EXIF comments, descriptions) are only treated as A1111
/// parameters when they actually carry the A1111 signature line. Otherwise
/// arbitrary prose or JSON would be mislabelled as a prompt.
fn looks_like_a1111_text(text: &str) -> bool {
    text.lines().any(|line| {
        let l = line.trim_start();
        (l.starts_with("Steps:") && l.contains("Sampler:")) || l.starts_with("Negative prompt:")
    })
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

// ---------------------------------------------------------------------------
// Automatic1111 / Forge parameters
// ---------------------------------------------------------------------------

pub fn parse_a1111(text: &str) -> Option<ExtractedMetadata> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let lines: Vec<&str> = text.lines().collect();
    let params_idx = lines
        .iter()
        .rposition(|l| l.trim_start().starts_with("Steps:") && l.contains("Sampler:"));
    let (prompt_lines, params_line) = match params_idx {
        Some(i) => (&lines[..i], Some(lines[i].trim())),
        None => (&lines[..], None),
    };
    let joined = prompt_lines.join("\n");
    let (positive, negative) = split_prompt_negative(&joined);
    if positive.is_none() && negative.is_none() && params_line.is_none() {
        return None;
    }
    let mut m = ExtractedMetadata {
        source: Some("automatic1111".into()),
        prompt: positive,
        negative_prompt: negative,
        ..Default::default()
    };
    if let Some(line) = params_line {
        let mut consumed_steps = false;
        for part in split_param_line(line) {
            let Some((raw_key, raw_val)) = part.split_once(':') else {
                continue;
            };
            let key = raw_key.trim();
            let val = raw_val.trim().trim_matches('"').trim();
            match key.to_ascii_lowercase().as_str() {
                "steps" => {
                    m.steps = val.parse().ok();
                    if m.steps.is_some() {
                        consumed_steps = true;
                    } else {
                        m.push_extra(key, val);
                    }
                }
                "sampler" => m.sampler = clean_optional(val.to_string()),
                "schedule type" | "scheduler" => m.scheduler = clean_optional(val.to_string()),
                "cfg scale" => m.cfg_scale = val.parse().ok(),
                "seed" => m.seed = clean_optional(val.to_string()),
                "size" => {
                    if let Some((w, h)) = parse_size(val) {
                        m.push_extra("width", w.to_string());
                        m.push_extra("height", h.to_string());
                    } else {
                        m.push_extra(key, val);
                    }
                }
                "model" => m.model = clean_optional(val.to_string()),
                "model hash" => m.model_hash = clean_optional(val.to_string()),
                "vae" => m.vae = clean_optional(val.to_string()),
                "vae hash" => m.push_extra("vae_hash", val),
                "clip skip" => m.clip_skip = val.parse().ok(),
                _ => m.push_extra(key, val),
            }
        }
        if consumed_steps {
            // `Steps` is always present and numeric in valid parameter lines.
        }
    }
    Some(m)
}

/// Split an A1111 parameter line on comma boundaries that begin a new
/// `Key: value` pair. Commas inside quoted values (for example LoRA hashes) or
/// inside ordinary values are preserved.
fn split_param_line(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.chars().collect();
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut in_quotes = false;
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '"' {
            in_quotes = !in_quotes;
            i += 1;
            continue;
        }
        if ch == ',' && !in_quotes {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            let key_start = j;
            let mut saw_alpha = false;
            while j < chars.len() {
                let c = chars[j];
                if c.is_ascii_alphabetic() {
                    saw_alpha = true;
                    j += 1;
                } else if c.is_ascii_alphanumeric()
                    || c == ' '
                    || c == '_'
                    || c == '.'
                    || c == '/'
                    || c == '-'
                {
                    j += 1;
                } else {
                    break;
                }
                if j - key_start > 42 {
                    break;
                }
            }
            // Trim trailing spaces before the colon.
            let mut k = j;
            while k > key_start && chars[k - 1] == ' ' {
                k -= 1;
            }
            let is_key = saw_alpha && k > key_start && k < chars.len() && chars[k] == ':';
            if is_key {
                parts.push(chars[start..i].iter().collect::<String>());
                start = key_start;
                i = j;
                continue;
            }
        }
        i += 1;
    }
    if start < chars.len() {
        parts.push(chars[start..].iter().collect::<String>());
    }
    parts
}

fn split_prompt_negative(text: &str) -> (Option<String>, Option<String>) {
    let marker = "Negative prompt:";
    let found = text.find(marker).map(|idx| {
        // Only split at the beginning of a line (or the very start).
        if idx == 0 || text[..idx].ends_with('\n') {
            Some(idx)
        } else {
            // Look for a line-anchored occurrence later.
            let mut search = 0;
            let mut result = None;
            while let Some(pos) = text[search..].find(marker) {
                let abs = search + pos;
                if abs == 0 || text[..abs].ends_with('\n') {
                    result = Some(abs);
                    break;
                }
                search = abs + marker.len();
            }
            result
        }
    });
    let (pos_text, neg_text) = match found.flatten() {
        Some(idx) => (&text[..idx], Some(&text[idx + marker.len()..])),
        None => (text, None),
    };
    (
        clean_prompt(pos_text),
        neg_text.and_then(|t| clean_prompt(t)),
    )
}

fn clean_prompt(s: &str) -> Option<String> {
    let t = s.trim().trim_matches(',').trim();
    if t.is_empty() {
        None
    } else {
        Some(truncate_chars(t, 16 * 1024))
    }
}

fn parse_size(value: &str) -> Option<(u32, u32)> {
    let (w, h) = value.trim().split_once(['x', 'X'])?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}

// ---------------------------------------------------------------------------
// JSON adapters (InvokeAI, NovelAI, Fooocus, generic)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum JsonDialect {
    InvokeAi,
    NovelAi,
    Generic,
}

/// Convert either a raw JSON object string or a JSON string nested inside a
/// block into an object reference. ComfyUI `workflow` files are UI graphs and
/// are intentionally not treated as API prompts.
fn parse_json_block(block: &RawBlock, dialect: JsonDialect) -> Option<ExtractedMetadata> {
    let text = block.text.trim();
    let value: Value = serde_json::from_str(text).ok()?;
    let obj = value.as_object()?;
    let mut m = ExtractedMetadata::default();
    match dialect {
        JsonDialect::InvokeAi => {
            m.source = Some("invokeai".into());
            m.prompt = json_str(obj.get("positive_prompt").or_else(|| obj.get("prompt")));
            m.negative_prompt = json_str(
                obj.get("negative_prompt")
                    .or_else(|| obj.get("negative"))
                    .or_else(|| obj.get("negative_prompt_text")),
            );
            m.steps = json_i64(obj.get("steps"));
            m.cfg_scale = json_f64(obj.get("cfg_scale").or_else(|| obj.get("cfg")));
            m.seed = json_seed(obj.get("seed"));
            m.sampler = json_str(obj.get("sampler").or_else(|| obj.get("scheduler")));
            m.scheduler = json_str(obj.get("scheduler"));
            m.clip_skip = json_i64(obj.get("clip_skip"));
            if let Some(model) = obj.get("model").and_then(|v| v.as_object()) {
                m.model = json_str(model.get("name").or_else(|| model.get("model_name")));
                m.model_hash = json_str(model.get("hash"));
                m.vae = json_str(model.get("vae"));
            } else if let Some(model) = obj.get("model") {
                m.model = json_str(Some(model));
            }
            m.model = m.model.or_else(|| json_str(obj.get("model_name")));
            for (k, v) in obj {
                let kl = k.to_ascii_lowercase();
                if matches!(
                    kl.as_str(),
                    "positive_prompt"
                        | "negative_prompt"
                        | "prompt"
                        | "model"
                        | "steps"
                        | "cfg_scale"
                        | "seed"
                        | "scheduler"
                        | "sampler"
                ) {
                    continue;
                }
                if let Some(s) = scalar_to_string(v) {
                    m.push_extra(k.clone(), s);
                }
            }
        }
        JsonDialect::NovelAi => {
            m.source = Some("novelai".into());
            m.prompt = json_str(obj.get("prompt"));
            m.negative_prompt = json_str(obj.get("uc").or_else(|| obj.get("negative_prompt")));
            m.steps = json_i64(obj.get("steps"));
            m.cfg_scale = json_f64(obj.get("scale").or_else(|| obj.get("cfg_scale")));
            m.seed = json_seed(obj.get("seed"));
            m.sampler = json_str(obj.get("sampler"));
            m.scheduler = json_str(obj.get("noise_schedule").or_else(|| obj.get("scheduler")));
            for (k, v) in obj {
                let kl = k.to_ascii_lowercase();
                if matches!(
                    kl.as_str(),
                    "prompt"
                        | "uc"
                        | "negative_prompt"
                        | "steps"
                        | "scale"
                        | "cfg_scale"
                        | "seed"
                        | "sampler"
                ) {
                    continue;
                }
                if let Some(s) = scalar_to_string(v) {
                    m.push_extra(k.clone(), s);
                }
            }
        }
        JsonDialect::Generic => {
            // Only accept objects that actually look like generation metadata.
            let known = [
                "prompt",
                "positive_prompt",
                "negative_prompt",
                "steps",
                "sampler",
                "seed",
                "cfg_scale",
                "scale",
                "base_model",
                "model",
                "scheduler",
            ];
            let is_metadata = known.iter().any(|k| obj.contains_key(*k));
            let is_comfy_workflow = obj.contains_key("nodes") && obj.contains_key("links");
            if !is_metadata || is_comfy_workflow {
                return None;
            }
            let source = if obj.contains_key("base_model") || obj.contains_key("refiner_model") {
                "fooocus"
            } else {
                "json_metadata"
            };
            m.source = Some(source.into());
            m.prompt = json_str(
                obj.get("prompt")
                    .or_else(|| obj.get("positive_prompt"))
                    .or_else(|| obj.get("positive")),
            );
            m.negative_prompt = json_str(
                obj.get("negative_prompt")
                    .or_else(|| obj.get("negative"))
                    .or_else(|| obj.get("uc")),
            );
            m.model = json_str(
                obj.get("base_model")
                    .or_else(|| obj.get("model_name"))
                    .or_else(|| obj.get("model")),
            );
            m.model_hash = json_str(obj.get("model_hash"));
            m.vae = json_str(obj.get("vae"));
            m.sampler = json_str(obj.get("sampler").or_else(|| obj.get("sampler_name")));
            m.scheduler = json_str(obj.get("scheduler").or_else(|| obj.get("schedule_type")));
            m.steps = json_i64(obj.get("steps"));
            m.cfg_scale = json_f64(
                obj.get("cfg_scale")
                    .or_else(|| obj.get("cfg"))
                    .or_else(|| obj.get("scale")),
            );
            m.seed = json_seed(obj.get("seed").or_else(|| obj.get("image_seed")));
            m.cfg_scale = m.cfg_scale.or_else(|| json_f64(obj.get("guidance_scale")));
            m.clip_skip = json_i64(obj.get("clip_skip"));
            for (k, v) in obj {
                let kl = k.to_ascii_lowercase();
                if matches!(
                    kl.as_str(),
                    "prompt"
                        | "positive_prompt"
                        | "negative_prompt"
                        | "negative"
                        | "uc"
                        | "base_model"
                        | "model"
                        | "model_name"
                        | "model_hash"
                        | "vae"
                        | "sampler"
                        | "sampler_name"
                        | "scheduler"
                        | "schedule_type"
                        | "steps"
                        | "cfg_scale"
                        | "cfg"
                        | "scale"
                        | "seed"
                        | "image_seed"
                        | "guidance_scale"
                        | "clip_skip"
                ) {
                    continue;
                }
                if let Some(s) = scalar_to_string(v) {
                    m.push_extra(k.clone(), s);
                }
            }
        }
    }
    Some(m)
}

fn json_str(v: Option<&Value>) -> Option<String> {
    v.and_then(|v| v.as_str())
        .and_then(|s| clean_optional(s.to_string()))
}

fn json_i64(v: Option<&Value>) -> Option<i64> {
    v.and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_f64().filter(|f| f.is_finite()).map(|f| f as i64))
            .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
    })
}

fn json_f64(v: Option<&Value>) -> Option<f64> {
    v.and_then(|v| {
        v.as_f64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
    })
}

fn json_seed(v: Option<&Value>) -> Option<String> {
    v.and_then(|v| match v {
        Value::String(s) => clean_optional(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
}

fn scalar_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => clean_optional(truncate_chars(s, 2048)),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// ComfyUI API prompt graph
// ---------------------------------------------------------------------------

fn parse_comfy_prompt(text: &str) -> Option<ExtractedMetadata> {
    let value: Value = serde_json::from_str(text).ok()?;
    let nodes = value.as_object()?;
    if nodes.is_empty() || nodes.values().any(|v| v.get("class_type").is_none()) {
        return None;
    }
    let mut m = ExtractedMetadata {
        source: Some("comfyui".into()),
        ..Default::default()
    };

    // Model / checkpoint.
    for (_, node) in nodes {
        let class = node_class(node);
        if class.contains("CheckpointLoader")
            || class.contains("UNETLoader")
            || class.contains("DiffusersLoader")
        {
            let inputs = node_inputs(node);
            for key in ["ckpt_name", "unet_name", "model_name", "model"] {
                if let Some(s) = resolve_text(nodes, inputs.get(key), &[key], 0, &mut Vec::new()) {
                    if !s.trim().is_empty() {
                        m.model = Some(s);
                        break;
                    }
                }
            }
            if m.model.is_some() {
                break;
            }
        }
    }

    // Choose the best base sampler candidate.
    let mut candidates: Vec<SamplerCandidate> = Vec::new();
    for (id, node) in nodes {
        let class = node_class(node);
        if class == "KSamplerSelect"
            || class == "KSampler"
            || class == "KSamplerAdvanced"
            || class.starts_with("SamplerCustom")
        {
            let c = inspect_sampler(nodes, id, node, &class);
            if c.has_positive || c.steps.is_some() || c.cfg.is_some() || !c.sampler.is_empty() {
                candidates.push(c);
            }
        }
    }
    candidates.sort_by(|a, b| {
        b.score()
            .cmp(&a.score())
            .then_with(|| a.order.cmp(&b.order))
    });
    let best = candidates.into_iter().next();

    if let Some(c) = best {
        m.prompt = clean_prompt(&c.positive.join(", "));
        m.negative_prompt = clean_prompt(&c.negative.join(", "));
        m.steps = c.steps;
        m.cfg_scale = c.cfg;
        m.sampler = clean_optional(c.sampler);
        m.scheduler = clean_optional(c.scheduler);
        m.seed = c.seed;
        if let Some(d) = c.denoise {
            m.push_extra("denoise", format_float(d));
        }
        if let Some(s) = c.sampler_class {
            m.push_extra("sampler_node", s);
        }
    }

    // Latent dimensions (actual image dimensions come from the container).
    for (_, node) in nodes {
        let class = node_class(node);
        if class.contains("EmptyLatentImage") || class.contains("EmptySD3LatentImage") {
            let inputs = node_inputs(node);
            if let Some(w) = resolve_number(nodes, inputs.get("width"), 0) {
                m.push_extra("latent_width", format_float(w));
            }
            if let Some(h) = resolve_number(nodes, inputs.get("height"), 0) {
                m.push_extra("latent_height", format_float(h));
            }
            break;
        }
    }

    Some(m)
}

#[derive(Default)]
struct SamplerCandidate {
    order: u64,
    class_rank: u8,
    positive: Vec<String>,
    negative: Vec<String>,
    steps: Option<i64>,
    cfg: Option<f64>,
    sampler: String,
    scheduler: String,
    seed: Option<String>,
    denoise: Option<f64>,
    start_at_step: f64,
    is_partial: bool,
    sampler_class: Option<String>,
    has_positive: bool,
}

impl SamplerCandidate {
    fn score(&self) -> i32 {
        let mut s = self.class_rank as i32;
        if !self.positive.is_empty() {
            s += 6;
        }
        if !self.negative.is_empty() {
            s += 2;
        }
        if self.steps.is_some() {
            s += 2;
        }
        if self.cfg.is_some() {
            s += 2;
        }
        if !self.sampler.is_empty() {
            s += 1;
        }
        if self.seed.is_some() {
            s += 1;
        }
        // Prefer full-strength base passes over hires/refiner passes.
        if !self.is_partial && self.start_at_step <= 0.001 {
            s += 5;
        }
        s
    }
}

fn inspect_sampler(
    nodes: &serde_json::Map<String, Value>,
    id: &str,
    node: &Value,
    class: &str,
) -> SamplerCandidate {
    let inputs = node_inputs(node);
    let mut c = SamplerCandidate {
        order: id.parse::<u64>().unwrap_or(u64::MAX),
        class_rank: if class == "KSampler" || class == "KSamplerAdvanced" {
            3
        } else if class.starts_with("SamplerCustom") && class != "SamplerCustom" {
            2
        } else if class == "SamplerCustom" {
            2
        } else {
            0
        },
        sampler_class: Some(class.to_string()),
        ..Default::default()
    };

    let mut positive_link = inputs.get("positive");
    let mut negative_link = inputs.get("negative");
    let mut cfg_source_node = None;
    let mut sampler_source_node = None;
    let mut sigmas_source_node = None;
    let mut noise_source_node = None;

    if positive_link.is_none() {
        // SamplerCustomAdvanced: guider -> CFGGuider/BasicGuider.
        if let Some(link) = inputs.get("guider") {
            if let Some(guider) = follow_link(nodes, link) {
                let gi = node_inputs(guider);
                positive_link = gi.get("positive");
                negative_link = gi.get("negative");
                // BasicGuider (used by Flux and other guidance-distilled
                // models) has a single `conditioning` input and no negative.
                if positive_link.is_none() {
                    positive_link = gi.get("conditioning");
                }
                cfg_source_node = Some(guider);
            }
        }
    }
    if let Some(link) = inputs.get("sampler") {
        sampler_source_node = follow_link(nodes, link);
    }
    if let Some(link) = inputs.get("sigmas") {
        sigmas_source_node = follow_link(nodes, link);
    }
    if let Some(link) = inputs.get("noise") {
        noise_source_node = follow_link(nodes, link);
    }

    if let Some(link) = positive_link {
        let texts = trace_conditioning(nodes, link, 0, &mut Vec::new());
        c.has_positive = !texts.is_empty();
        c.positive = texts;
    }
    if let Some(link) = negative_link {
        c.negative = trace_conditioning(nodes, link, 1, &mut Vec::new());
    }

    let get_num = |keys: &[&str], source: Option<&Value>| -> Option<f64> {
        for key in keys {
            if let Some(v) = inputs.get(*key) {
                if let Some(n) = resolve_number(nodes, Some(v), 0) {
                    return Some(n);
                }
            }
            if let Some(src) = source {
                let si = node_inputs(src);
                if let Some(v) = si.get(*key) {
                    if let Some(n) = resolve_number(nodes, Some(v), 0) {
                        return Some(n);
                    }
                }
            }
        }
        // SamplerCustomAdvanced often nests scheduler/denoise under sigmas.
        if let Some(src) = sigmas_source_node {
            let si = node_inputs(src);
            for key in keys {
                if let Some(v) = si.get(*key) {
                    if let Some(n) = resolve_number(nodes, Some(v), 0) {
                        return Some(n);
                    }
                }
            }
        }
        None
    };
    let get_str = |keys: &[&str], source: Option<&Value>| -> Option<String> {
        for key in keys {
            if let Some(v) = inputs.get(*key) {
                if let Some(s) = resolve_text(nodes, Some(v), &[key], 0, &mut Vec::new()) {
                    if !s.trim().is_empty() {
                        return Some(s);
                    }
                }
            }
            if let Some(src) = source {
                let si = node_inputs(src);
                if let Some(v) = si.get(*key) {
                    if let Some(s) = resolve_text(nodes, Some(v), &[key], 0, &mut Vec::new()) {
                        if !s.trim().is_empty() {
                            return Some(s);
                        }
                    }
                }
            }
        }
        if let Some(src) = sampler_source_node {
            let si = node_inputs(src);
            for key in keys {
                if let Some(v) = si.get(*key) {
                    if let Some(s) = resolve_text(nodes, Some(v), &[key], 0, &mut Vec::new()) {
                        if !s.trim().is_empty() {
                            return Some(s);
                        }
                    }
                }
            }
        }
        None
    };

    c.steps = get_num(&["steps"], None).map(|n| n as i64);
    c.cfg = get_num(&["cfg", "cfg_scale"], cfg_source_node)
        .or_else(|| get_num(&["cfg", "cfg_scale"], None));
    c.denoise = get_num(&["denoise"], sigmas_source_node).or_else(|| get_num(&["denoise"], None));
    if let Some(d) = c.denoise {
        if d < 0.999 {
            c.is_partial = true;
        }
    }
    let sched =
        get_str(&["scheduler"], sigmas_source_node).or_else(|| get_str(&["scheduler"], None));
    c.scheduler = sched.unwrap_or_default();
    let sampler = get_str(&["sampler_name"], sampler_source_node)
        .or_else(|| get_str(&["sampler_name"], None))
        .or_else(|| get_str(&["sampler"], None));
    c.sampler = sampler.unwrap_or_default();
    let seed = get_str(&["seed", "noise_seed"], noise_source_node)
        .or_else(|| get_str(&["seed", "noise_seed"], None));
    c.seed = seed.and_then(|s| clean_optional(s));
    c.start_at_step = get_num(&["start_at_step"], None).unwrap_or(0.0);
    if let Some(end) = get_num(&["end_at_step"], None) {
        if end == 0.0 {
            c.is_partial = true;
        }
    }
    c
}

fn node_class(node: &Value) -> String {
    node.get("class_type")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

fn node_inputs(node: &Value) -> &serde_json::Map<String, Value> {
    static EMPTY: std::sync::OnceLock<serde_json::Map<String, Value>> = std::sync::OnceLock::new();
    node.get("inputs")
        .and_then(|v| v.as_object())
        .unwrap_or_else(|| EMPTY.get_or_init(serde_json::Map::new))
}

fn link_parts(v: &Value) -> Option<(&str, i64)> {
    let arr = v.as_array()?;
    if arr.len() != 2 {
        return None;
    }
    let id = arr[0].as_str()?;
    let slot = arr[1].as_i64()?;
    Some((id, slot))
}

fn follow_link<'a>(nodes: &'a serde_json::Map<String, Value>, v: &Value) -> Option<&'a Value> {
    let (id, _) = link_parts(v)?;
    nodes.get(id)
}

fn resolve_number(
    nodes: &serde_json::Map<String, Value>,
    v: Option<&Value>,
    depth: usize,
) -> Option<f64> {
    if depth > 10 {
        return None;
    }
    let v = v?;
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        Value::Bool(_) => None,
        Value::Array(_) => {
            let (id, _) = link_parts(v)?;
            let node = nodes.get(id)?;
            let inputs = node_inputs(node);
            // mxSlider (common in Image Saver workflows) stores integer and
            // float values side-by-side and selects one via `isfloatX`.
            if let Some(is_float) = inputs.get("isfloatX") {
                let is_float = is_float.as_i64().unwrap_or(0) != 0;
                let key = if is_float { "Xf" } else { "Xi" };
                if let Some(iv) = inputs.get(key) {
                    if let Some(n) = resolve_number(nodes, Some(iv), depth + 1) {
                        return Some(n);
                    }
                }
            }
            for key in [
                "value",
                "int",
                "float",
                "number",
                "seed",
                "noise_seed",
                "steps",
                "cfg",
                "width",
                "height",
                "Xi",
                "Xf",
                "denoise",
                "start_at_step",
                "end_at_step",
            ] {
                if let Some(iv) = inputs.get(key) {
                    if !iv.is_array() || link_parts(iv).is_some() {
                        if let Some(n) = resolve_number(nodes, Some(iv), depth + 1) {
                            return Some(n);
                        }
                    }
                }
            }
            // Pass-through / math nodes: try every scalar or linked input.
            for (_, iv) in inputs {
                if iv.is_number() || iv.is_string() {
                    if let Some(n) = resolve_number(nodes, Some(iv), depth + 1) {
                        return Some(n);
                    }
                }
            }
            None
        }
        _ => None,
    }
}

/// Resolve a scalar or linked-value chain to text. `preferred` controls which
/// inputs of a linked node are inspected first.
fn resolve_text(
    nodes: &serde_json::Map<String, Value>,
    v: Option<&Value>,
    preferred: &[&str],
    depth: usize,
    visited: &mut Vec<String>,
) -> Option<String> {
    if depth > 12 {
        return None;
    }
    let v = v?;
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(_) => None,
        Value::Array(_) => {
            let (id, _) = link_parts(v)?;
            if visited.iter().any(|x| x == id) {
                return None;
            }
            visited.push(id.to_string());
            let node = nodes.get(id)?;
            let inputs = node_inputs(node);
            let mut candidates: Vec<&str> = preferred.to_vec();
            for key in [
                "populated_text",
                "text",
                "string",
                "value",
                "wildcard_text",
                "prompt",
                "seed",
                "noise_seed",
                "ckpt_name",
                "unet_name",
                "model_name",
                "sampler_name",
                "scheduler",
                "steps",
                "cfg",
                "width",
                "height",
            ] {
                if !candidates.contains(&key) {
                    candidates.push(key);
                }
            }
            // Avoid grabbing a linked clip/model input as text.
            for key in candidates {
                let Some(iv) = inputs.get(key) else { continue };
                if iv.is_array() && link_parts(iv).is_some() {
                    if let Some(s) = resolve_text(nodes, Some(iv), &[key], depth + 1, visited) {
                        if !s.is_empty() {
                            return Some(s);
                        }
                    }
                } else if let Some(s) = resolve_text(nodes, Some(iv), &[key], depth + 1, visited) {
                    if !s.is_empty() {
                        return Some(s);
                    }
                }
            }
            None
        }
        _ => None,
    }
}

/// Follow a conditioning link back to one or more text encoders.
fn trace_conditioning(
    nodes: &serde_json::Map<String, Value>,
    link: &Value,
    output_slot: i64,
    visited: &mut Vec<(String, i64)>,
) -> Vec<String> {
    if visited.len() > 64 {
        return Vec::new();
    }
    let Some((id, slot)) = link_parts(link) else {
        return Vec::new();
    };
    let key = (id.to_string(), slot);
    if visited.contains(&key) {
        return Vec::new();
    }
    visited.push(key);
    let Some(node) = nodes.get(id) else {
        return Vec::new();
    };
    let class = node_class(node);
    let inputs = node_inputs(node);

    let is_text_encoder = class.contains("CLIPTextEncode")
        || class.contains("TextEncode")
        || class.contains("CLIPTextEncodeFlux");
    if is_text_encoder {
        let mut out = Vec::new();
        for key in ["text", "text_g", "text_l", "prompt"] {
            if let Some(v) = inputs.get(key) {
                if let Some(s) = resolve_text(
                    nodes,
                    Some(v),
                    &["text", "populated_text", "wildcard_text", "string", "value"],
                    0,
                    &mut Vec::new(),
                ) {
                    let s = clean_prompt(&s);
                    if let Some(s) = s {
                        if !out.contains(&s) {
                            out.push(s);
                        }
                    }
                }
            }
        }
        return out;
    }

    // Non-text conditioning nodes: follow positive/negative/conditioning links.
    let slot_for_trace = if output_slot == 1 { 1 } else { 0 };
    let ordered_keys: &[&str] = if slot_for_trace == 1 {
        &[
            "negative",
            "conditioning",
            "conditioning_1",
            "conditioning_2",
            "conditioning_to",
            "conditioning_from",
        ]
    } else {
        &[
            "positive",
            "conditioning",
            "conditioning_1",
            "conditioning_2",
            "conditioning_to",
            "conditioning_from",
        ]
    };
    let mut out = Vec::new();
    for k in ordered_keys {
        if let Some(v) = inputs.get(*k) {
            if link_parts(v).is_some() {
                for s in trace_conditioning(nodes, v, slot_for_trace, visited) {
                    if !out.contains(&s) {
                        out.push(s);
                    }
                }
            }
        }
    }
    if !out.is_empty() {
        return out;
    }
    // Some wrapper nodes (e.g. ConditioningSetAreaStrength) only use one
    // generic conditioning input. Try any remaining conditioning-like links.
    for (k, v) in inputs {
        if k == "model" || k == "clip" || k == "vae" || k == "image" || k == "control_net" {
            continue;
        }
        if k.to_ascii_lowercase().contains("condition") && link_parts(v).is_some() {
            for s in trace_conditioning(nodes, v, slot_for_trace, visited) {
                if !out.contains(&s) {
                    out.push(s);
                }
            }
        }
    }
    out
}

fn format_float(n: f64) -> String {
    if (n.fract()).abs() < 1e-9 {
        format!("{}", n as i64)
    } else {
        let s = format!("{n}");
        s
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a1111_parameters_parse_prompt_negative_and_fields() {
        let text = "masterpiece, best quality, 1girl,\nNegative prompt: worst quality, low quality,\nSteps: 28, Sampler: Euler a, CFG scale: 5.5, Seed: 535455269470158, Size: 952x1432, Model hash: 44E876939E, Model: toonimaSeries_toonimaFizz, Denoising strength: 0.4, Clip skip: 2";
        let m = parse_a1111(text).expect("parsed");
        assert_eq!(m.source.as_deref(), Some("automatic1111"));
        assert_eq!(
            m.prompt.as_deref(),
            Some("masterpiece, best quality, 1girl")
        );
        assert_eq!(
            m.negative_prompt.as_deref(),
            Some("worst quality, low quality")
        );
        assert_eq!(m.steps, Some(28));
        assert_eq!(m.sampler.as_deref(), Some("Euler a"));
        assert_eq!(m.cfg_scale, Some(5.5));
        assert_eq!(m.seed.as_deref(), Some("535455269470158"));
        assert_eq!(m.model_hash.as_deref(), Some("44E876939E"));
        assert_eq!(m.model.as_deref(), Some("toonimaSeries_toonimaFizz"));
        assert_eq!(m.clip_skip, Some(2));
        assert!(m
            .extras
            .iter()
            .any(|p| p.key == "width" && p.value == "952"));
        assert!(m
            .extras
            .iter()
            .any(|p| p.key == "Denoising strength" && p.value == "0.4"));
    }

    #[test]
    fn a1111_handles_prompt_containing_negative_words() {
        let text = "a cat says Negative prompt: in prose\nNegative prompt: blurry\nSteps: 20, Sampler: DPM++ 2M, CFG scale: 7, Seed: 1, Size: 512x512";
        let m = parse_a1111(text).unwrap();
        assert_eq!(
            m.prompt.as_deref(),
            Some("a cat says Negative prompt: in prose")
        );
        assert_eq!(m.negative_prompt.as_deref(), Some("blurry"));
    }

    #[test]
    fn invokes_novelai_and_generic_json() {
        let novel = br#"{"prompt":"1girl, gato","uc":"lowres","steps":28,"scale":5,"seed":123,"sampler":"k_euler"}"#;
        let block = RawBlock {
            key: "Comment".into(),
            format: "json".into(),
            text: String::from_utf8_lossy(novel).into(),
        };
        let m = extract_metadata(&[block]);
        assert_eq!(m.source.as_deref(), Some("novelai"));
        assert_eq!(m.prompt.as_deref(), Some("1girl, gato"));
        assert_eq!(m.negative_prompt.as_deref(), Some("lowres"));
        assert_eq!(m.steps, Some(28));
        assert_eq!(m.cfg_scale, Some(5.0));
        assert_eq!(m.seed.as_deref(), Some("123"));

        let inv = r#"{"positive_prompt":"niña con globo","negative_prompt":"manos raras","steps":30,"cfg_scale":6.5,"seed":42,"scheduler":"euler","model":{"name":"sdxl-base","hash":"abc"},"width":1024,"height":1024}"#;
        let block = RawBlock {
            key: "invokeai_metadata".into(),
            format: "json".into(),
            text: inv.into(),
        };
        let m = extract_metadata(&[block]);
        assert_eq!(m.source.as_deref(), Some("invokeai"));
        assert_eq!(m.prompt.as_deref(), Some("niña con globo"));
        assert_eq!(m.model.as_deref(), Some("sdxl-base"));
        assert_eq!(m.model_hash.as_deref(), Some("abc"));
        assert_eq!(m.cfg_scale, Some(6.5));
    }

    #[test]
    fn comfy_prompt_graph_extracts_linked_text_and_sampler() {
        let graph = r#"{
          "1":{"class_type":"CLIPTextEncode","inputs":{"text":["10",0],"clip":["5",1]}},
          "2":{"class_type":"CLIPTextEncode","inputs":{"text":"worst quality, blurry","clip":["5",1]}},
          "3":{"class_type":"KSampler","inputs":{"seed":["11",0],"steps":["12",0],"cfg":["13",0],"sampler_name":["14",0],"scheduler":["15",0],"positive":["1",0],"negative":["2",0],"latent_image":["7",0],"denoise":1,"model":["5",0]}},
          "5":{"class_type":"CheckpointLoaderSimple","inputs":{"ckpt_name":"waiNSFWIllustrious_v140.safetensors"}},
          "7":{"class_type":"EmptyLatentImage","inputs":{"width":832,"height":1216,"batch_size":1}},
          "10":{"class_type":"Text Multiline","inputs":{"text":"1girl, gato, pelirroja, noche"}},
          "11":{"class_type":"Seed Generator (Image Saver)","inputs":{"seed":250311031659024,"increment":0}},
          "12":{"class_type":"mxSlider","inputs":{"Xi":30,"Xf":30.0,"isfloatX":0}},
          "13":{"class_type":"mxSlider","inputs":{"Xi":5,"Xf":5.5,"isfloatX":1}},
          "14":{"class_type":"Sampler Selector (Image Saver)","inputs":{"sampler_name":"euler_ancestral"}},
          "15":{"class_type":"Scheduler Selector (Image Saver)","inputs":{"scheduler":"simple"}},
          "16":{"class_type":"CLIPTextEncode","inputs":{"text":"refiner prompt","clip":["5",1]}},
          "17":{"class_type":"KSampler","inputs":{"seed":1,"steps":20,"cfg":7,"sampler_name":"euler","scheduler":"normal","positive":["16",0],"negative":["2",0],"denoise":0.2,"model":["5",0]}}
        }"#;
        let blocks = vec![RawBlock {
            key: "prompt".into(),
            format: "json".into(),
            text: graph.into(),
        }];
        let m = extract_metadata(&blocks);
        assert_eq!(m.source.as_deref(), Some("comfyui"));
        assert_eq!(m.prompt.as_deref(), Some("1girl, gato, pelirroja, noche"));
        assert_eq!(m.negative_prompt.as_deref(), Some("worst quality, blurry"));
        assert_eq!(
            m.model.as_deref(),
            Some("waiNSFWIllustrious_v140.safetensors")
        );
        assert_eq!(m.steps, Some(30));
        assert_eq!(m.cfg_scale, Some(5.5));
        assert_eq!(m.sampler.as_deref(), Some("euler_ancestral"));
        assert_eq!(m.scheduler.as_deref(), Some("simple"));
        assert_eq!(m.seed.as_deref(), Some("250311031659024"));
    }

    #[test]
    fn comfy_supports_sampler_custom_advanced_with_basic_guider() {
        let graph = r#"{
          "5":{"class_type":"EmptyLatentImage","inputs":{"width":768,"height":1280,"batch_size":1}},
          "6":{"class_type":"CLIPTextEncode","inputs":{"text":"un faro en la costa al atardecer","clip":["11",0]}},
          "12":{"class_type":"UNETLoader","inputs":{"unet_name":"flux1-dev.safetensors","weight_dtype":"default"}},
          "13":{"class_type":"SamplerCustomAdvanced","inputs":{"noise":["25",0],"guider":["22",0],"sampler":["16",0],"sigmas":["17",0],"latent_image":["5",0]}},
          "16":{"class_type":"KSamplerSelect","inputs":{"sampler_name":"euler"}},
          "17":{"class_type":"BasicScheduler","inputs":{"scheduler":"simple","steps":20,"denoise":1.0,"model":["12",0]}},
          "22":{"class_type":"BasicGuider","inputs":{"model":["12",0],"conditioning":["6",0]}},
          "25":{"class_type":"RandomNoise","inputs":{"noise_seed":475506339772114}}
        }"#;
        let blocks = vec![RawBlock {
            key: "prompt".into(),
            format: "json".into(),
            text: graph.into(),
        }];
        let m = extract_metadata(&blocks);
        assert_eq!(m.source.as_deref(), Some("comfyui"));
        assert_eq!(
            m.prompt.as_deref(),
            Some("un faro en la costa al atardecer")
        );
        assert_eq!(m.model.as_deref(), Some("flux1-dev.safetensors"));
        assert_eq!(m.sampler.as_deref(), Some("euler"));
        assert_eq!(m.scheduler.as_deref(), Some("simple"));
        assert_eq!(m.steps, Some(20));
        assert_eq!(m.seed.as_deref(), Some("475506339772114"));
    }

    #[test]
    fn comfy_follows_conditioning_wrappers() {
        let graph = r#"{
          "1":{"class_type":"CLIPTextEncode","inputs":{"text":"a red fox in snow"}},
          "2":{"class_type":"CLIPTextEncode","inputs":{"text":"low quality"}},
          "3":{"class_type":"ControlNetApplyAdvanced","inputs":{"positive":["1",0],"negative":["2",0],"control_net":["9",0],"image":["8",0]}},
          "4":{"class_type":"KSampler","inputs":{"seed":7,"steps":20,"cfg":7,"sampler_name":"euler","scheduler":"normal","positive":["3",0],"negative":["3",1],"denoise":1,"model":["5",0]}},
          "5":{"class_type":"CheckpointLoaderSimple","inputs":{"ckpt_name":"base.safetensors"}}
        }"#;
        let blocks = vec![RawBlock {
            key: "prompt".into(),
            format: "json".into(),
            text: graph.into(),
        }];
        let m = extract_metadata(&blocks);
        assert_eq!(m.prompt.as_deref(), Some("a red fox in snow"));
        assert_eq!(m.negative_prompt.as_deref(), Some("low quality"));
    }
}
