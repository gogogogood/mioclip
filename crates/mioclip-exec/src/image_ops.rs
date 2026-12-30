//! Lightweight local image inspection and processing for JS extensions (`mioclip.image`).
//!
//! Reuses the workspace `image` crate (`png`, `jpeg`, `webp`, `gif`) with zero extra dependencies.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::webp::WebPEncoder;
use image::imageops::FilterType;
use image::{GrayImage, ImageFormat, ImageReader, Limits};
use serde::{Deserialize, Serialize};

/// Safety limit on input image file size (64 MiB).
pub const MAX_IMAGE_INPUT_BYTES: u64 = 64 * 1024 * 1024;
/// Safety limit on decoded pixel count (100 MP decompression-bomb guard).
pub const MAX_IMAGE_PIXELS: u64 = 100_000_000;
/// Safety limit on single image dimension (16,384 px).
pub const MAX_IMAGE_DIM: u32 = 16_384;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageInfo {
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageCrop {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageProcessOptions {
    pub format: Option<String>,
    pub quality: Option<u8>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub max_width: Option<u32>,
    pub max_height: Option<u32>,
    pub upscale: Option<bool>,
    pub crop: Option<ImageCrop>,
    pub rotate: Option<u16>,
    pub flip: Option<String>,
    pub grayscale: Option<bool>,
    pub overwrite: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageProcessResult {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub bytes: u64,
}

fn format_name(fmt: ImageFormat) -> &'static str {
    match fmt {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpeg",
        ImageFormat::WebP => "webp",
        ImageFormat::Gif => "gif",
        _ => "unknown",
    }
}

fn parse_format(raw: &str) -> Result<ImageFormat, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "png" => Ok(ImageFormat::Png),
        "jpeg" | "jpg" => Ok(ImageFormat::Jpeg),
        "webp" => Ok(ImageFormat::WebP),
        "gif" => Ok(ImageFormat::Gif),
        other => Err(format!(
            "unsupported image format `{other}` (expected png, jpeg, webp, or gif)"
        )),
    }
}

fn format_from_path(path: &Path) -> Option<ImageFormat> {
    let ext = path.extension()?.to_str()?;
    parse_format(ext).ok()
}

/// Inspects an image's dimensions, detected format, and file size without decoding full pixels.
pub fn info(raw_path: &str) -> Result<ImageInfo, String> {
    let path = crate::fs_ops::resolve_path(raw_path)?;
    crate::fs_ops::guard_not_protected_secret_path(&path)?;
    let meta = std::fs::metadata(&path).map_err(|e| format!("failed to stat image: {e}"))?;
    if !meta.is_file() {
        return Err("target path is not a regular file".into());
    }
    if meta.len() > MAX_IMAGE_INPUT_BYTES {
        return Err(format!(
            "image exceeds {MAX_IMAGE_INPUT_BYTES} bytes limit ({} bytes)",
            meta.len()
        ));
    }
    let reader = ImageReader::open(&path)
        .map_err(|e| format!("failed to open image: {e}"))?
        .with_guessed_format()
        .map_err(|e| format!("failed to detect image format: {e}"))?;
    let fmt = reader
        .format()
        .map(format_name)
        .unwrap_or("unknown")
        .to_owned();
    let (width, height) = reader
        .into_dimensions()
        .map_err(|e| format!("failed to read image dimensions: {e}"))?;
    Ok(ImageInfo {
        width,
        height,
        format: fmt,
        bytes: meta.len(),
    })
}

/// Transforms (crop/rotate/flip/resize/grayscale) and re-encodes an image atomically.
pub fn process(
    src_raw: &str,
    dst_raw: &str,
    opts: &ImageProcessOptions,
) -> Result<ImageProcessResult, String> {
    let src = crate::fs_ops::resolve_path(src_raw)?;
    let dst = crate::fs_ops::resolve_path(dst_raw)?;
    crate::fs_ops::guard_not_protected_secret_path(&src)?;
    crate::fs_ops::guard_not_protected_secret_path(&dst)?;

    let src_meta =
        std::fs::metadata(&src).map_err(|e| format!("failed to stat source image: {e}"))?;
    if !src_meta.is_file() {
        return Err("source path is not a regular file".into());
    }
    if src_meta.len() > MAX_IMAGE_INPUT_BYTES {
        return Err(format!(
            "source image exceeds {MAX_IMAGE_INPUT_BYTES} bytes limit ({} bytes)",
            src_meta.len()
        ));
    }
    if !opts.overwrite.unwrap_or(true) && dst.exists() {
        return Err("destination file already exists".into());
    }

    let dim_reader = ImageReader::open(&src)
        .map_err(|e| format!("failed to open source image: {e}"))?
        .with_guessed_format()
        .map_err(|e| format!("failed to detect source image format: {e}"))?;
    let src_format = dim_reader.format();
    let (orig_w, orig_h) = dim_reader
        .into_dimensions()
        .map_err(|e| format!("failed to read source image dimensions: {e}"))?;
    if orig_w == 0 || orig_h == 0 {
        return Err("source image has zero dimension".into());
    }
    if orig_w > MAX_IMAGE_DIM || orig_h > MAX_IMAGE_DIM {
        return Err(format!(
            "source image dimensions {orig_w}x{orig_h} exceed limit {MAX_IMAGE_DIM}"
        ));
    }
    if (orig_w as u64).saturating_mul(orig_h as u64) > MAX_IMAGE_PIXELS {
        return Err(format!(
            "source image pixel count exceeds limit {MAX_IMAGE_PIXELS}"
        ));
    }

    let mut reader = ImageReader::open(&src)
        .map_err(|e| format!("failed to reopen source image: {e}"))?
        .with_guessed_format()
        .map_err(|e| format!("failed to detect source image format: {e}"))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIM);
    limits.max_image_height = Some(MAX_IMAGE_DIM);
    reader.limits(limits);
    let mut img = reader
        .decode()
        .map_err(|e| format!("failed to decode source image: {e}"))?;

    // 1. Crop
    if let Some(c) = opts.crop {
        if c.width == 0 || c.height == 0 {
            return Err("crop width and height must be positive".into());
        }
        if c.x >= img.width() || c.y >= img.height() {
            return Err("crop origin is outside image bounds".into());
        }
        let cw = c.width.min(img.width() - c.x);
        let ch = c.height.min(img.height() - c.y);
        img = img.crop_imm(c.x, c.y, cw, ch);
    }

    // 2. Rotate
    if let Some(deg) = opts.rotate {
        img = match deg {
            0 => img,
            90 => img.rotate90(),
            180 => img.rotate180(),
            270 => img.rotate270(),
            other => {
                return Err(format!(
                    "unsupported rotate angle `{other}` (expected 0, 90, 180, or 270)"
                ));
            }
        };
    }

    // 3. Flip
    if let Some(flip) = opts.flip.as_deref() {
        img = match flip.trim().to_ascii_lowercase().as_str() {
            "" => img,
            "horizontal" | "h" => img.fliph(),
            "vertical" | "v" => img.flipv(),
            other => {
                return Err(format!(
                    "unsupported flip mode `{other}` (expected horizontal or vertical)"
                ));
            }
        };
    }

    // 4. Resize
    let cur_w = img.width();
    let cur_h = img.height();
    let target_dims = match (opts.width, opts.height) {
        (Some(w), Some(h)) => {
            if w == 0 || h == 0 {
                return Err("target width and height must be positive".into());
            }
            Some((w.min(MAX_IMAGE_DIM), h.min(MAX_IMAGE_DIM), true))
        }
        (Some(w), None) => {
            if w == 0 {
                return Err("target width must be positive".into());
            }
            let nw = w.min(MAX_IMAGE_DIM);
            let nh = ((cur_h as f64) * (nw as f64) / (cur_w as f64))
                .round()
                .clamp(1.0, MAX_IMAGE_DIM as f64) as u32;
            Some((nw, nh, true))
        }
        (None, Some(h)) => {
            if h == 0 {
                return Err("target height must be positive".into());
            }
            let nh = h.min(MAX_IMAGE_DIM);
            let nw = ((cur_w as f64) * (nh as f64) / (cur_h as f64))
                .round()
                .clamp(1.0, MAX_IMAGE_DIM as f64) as u32;
            Some((nw, nh, true))
        }
        (None, None) => match (opts.max_width, opts.max_height) {
            (None, None) => None,
            (mw_opt, mh_opt) => {
                let scale_w = mw_opt
                    .filter(|&mw| mw > 0)
                    .map_or(f64::INFINITY, |mw| mw as f64 / cur_w as f64);
                let scale_h = mh_opt
                    .filter(|&mh| mh > 0)
                    .map_or(f64::INFINITY, |mh| mh as f64 / cur_h as f64);
                let mut scale = scale_w.min(scale_h);
                if !scale.is_finite() {
                    scale = 1.0;
                }
                if opts.upscale != Some(true) {
                    scale = scale.min(1.0);
                }
                if (scale - 1.0).abs() > f64::EPSILON {
                    let nw = ((cur_w as f64) * scale)
                        .round()
                        .clamp(1.0, MAX_IMAGE_DIM as f64) as u32;
                    let nh = ((cur_h as f64) * scale)
                        .round()
                        .clamp(1.0, MAX_IMAGE_DIM as f64) as u32;
                    Some((nw, nh, false))
                } else {
                    None
                }
            }
        },
    };
    if let Some((nw, nh, exact)) = target_dims {
        if (nw as u64).saturating_mul(nh as u64) > MAX_IMAGE_PIXELS {
            return Err(format!(
                "target image dimensions {nw}x{nh} exceed pixel limit {MAX_IMAGE_PIXELS}"
            ));
        }
        img = if exact {
            img.resize_exact(nw, nh, FilterType::Lanczos3)
        } else {
            img.resize(nw, nh, FilterType::Lanczos3)
        };
    }

    // 5. Grayscale
    if opts.grayscale == Some(true) {
        img = img.grayscale();
    }

    // Resolve output format: explicit option -> destination extension -> source format
    let out_format = if let Some(raw_fmt) = opts.format.as_deref() {
        parse_format(raw_fmt)?
    } else if let Some(ext_fmt) = format_from_path(&dst) {
        ext_fmt
    } else if let Some(sf) = src_format {
        parse_format(format_name(sf))?
    } else {
        ImageFormat::Png
    };

    let mut buf = Vec::new();
    match out_format {
        ImageFormat::Jpeg => {
            let quality = opts.quality.unwrap_or(85).clamp(1, 100);
            let rgb = img.to_rgb8();
            let mut enc = JpegEncoder::new_with_quality(&mut buf, quality);
            enc.encode_image(&rgb)
                .map_err(|e| format!("failed to encode JPEG: {e}"))?;
        }
        ImageFormat::Png => {
            img.write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
                .map_err(|e| format!("failed to encode PNG: {e}"))?;
        }
        ImageFormat::WebP => {
            let enc = WebPEncoder::new_lossless(&mut buf);
            img.write_with_encoder(enc)
                .map_err(|e| format!("failed to encode WebP: {e}"))?;
        }
        ImageFormat::Gif => {
            img.write_to(&mut Cursor::new(&mut buf), ImageFormat::Gif)
                .map_err(|e| format!("failed to encode GIF: {e}"))?;
        }
        _ => return Err("unsupported output image format".into()),
    }

    crate::fs_ops::enforce_local_dir_quota(&dst, buf.len() as u64)?;
    crate::fs_ops::ensure_parent_dir(&dst)?;
    crate::fs_ops::write_atomic_bytes(&dst, &buf)?;

    Ok(ImageProcessResult {
        path: dst.to_string_lossy().into_owned(),
        width: img.width(),
        height: img.height(),
        format: format_name(out_format).to_owned(),
        bytes: buf.len() as u64,
    })
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanCodesOptions {
    #[serde(default)]
    pub formats: Vec<String>,
    pub try_harder: Option<bool>,
    pub multiple: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScannedCode {
    pub text: String,
    pub format: String,
    pub points: Vec<[f32; 2]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum CodeFormat {
    Qr,
    OneD(crate::barcode_1d::Barcode1dFormat),
}

fn parse_code_format(raw: &str) -> Result<CodeFormat, String> {
    use crate::barcode_1d::Barcode1dFormat;
    match raw
        .trim()
        .to_ascii_lowercase()
        .replace(['-', '_'], "")
        .as_str()
    {
        "qr" | "qrcode" => Ok(CodeFormat::Qr),
        "code128" => Ok(CodeFormat::OneD(Barcode1dFormat::Code128)),
        "ean13" => Ok(CodeFormat::OneD(Barcode1dFormat::Ean13)),
        "ean8" => Ok(CodeFormat::OneD(Barcode1dFormat::Ean8)),
        "upca" => Ok(CodeFormat::OneD(Barcode1dFormat::UpcA)),
        "code39" => Ok(CodeFormat::OneD(Barcode1dFormat::Code39)),
        other => Err(format!(
            "unsupported barcode format `{other}` (supported: QR_CODE, CODE_128, EAN_13, EAN_8, UPC_A, CODE_39)"
        )),
    }
}

fn to_luma_on_white(img: &image::DynamicImage) -> GrayImage {
    if !img.color().has_alpha() {
        return img.to_luma8();
    }
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    let mut out = GrayImage::new(w, h);
    for (dst, src) in out.pixels_mut().zip(rgba.pixels()) {
        let [r, g, b, a] = src.0;
        let alpha = u32::from(a);
        let inv = 255 - alpha;
        let blend = |c: u8| (u32::from(c) * alpha + 255 * inv + 127) / 255;
        let y = ((77 * blend(r) + 150 * blend(g) + 29 * blend(b) + 128) >> 8) as u8;
        dst.0[0] = y;
    }
    out
}

fn invert_luma(src: &GrayImage) -> GrayImage {
    let mut out = src.clone();
    for p in out.pixels_mut() {
        p.0[0] = 255 - p.0[0];
    }
    out
}

fn otsu_threshold(luma: &GrayImage) -> u8 {
    let mut hist = [0u64; 256];
    for p in luma.pixels() {
        hist[usize::from(p.0[0])] += 1;
    }
    let total = u64::from(luma.width()) * u64::from(luma.height());
    if total == 0 {
        return 128;
    }
    let mut sum_all = 0.0f64;
    for (i, &count) in hist.iter().enumerate() {
        sum_all += (i as f64) * (count as f64);
    }
    let mut sum_bg = 0.0f64;
    let mut weight_bg = 0.0f64;
    let mut best_var = 0.0f64;
    let mut best_t = 128u8;
    for (t, &count) in hist.iter().enumerate() {
        if count == 0 {
            continue;
        }
        weight_bg += count as f64;
        let weight_fg = total as f64 - weight_bg;
        if weight_fg <= 0.0 {
            break;
        }
        sum_bg += (t as f64) * (count as f64);
        let mean_bg = sum_bg / weight_bg;
        let mean_fg = (sum_all - sum_bg) / weight_fg;
        let diff = mean_bg - mean_fg;
        let var = weight_bg * weight_fg * diff * diff;
        if var > best_var {
            best_var = var;
            best_t = t as u8;
        }
    }
    if best_var <= 0.0 { 128 } else { best_t }
}

fn pad_luma_white(src: &GrayImage, pad: u32) -> GrayImage {
    let (w, h) = src.dimensions();
    let mut out = GrayImage::from_pixel(w + pad * 2, h + pad * 2, image::Luma([255u8]));
    image::imageops::overlay(&mut out, src, i64::from(pad), i64::from(pad));
    out
}

fn collect_qr_grids<G: rqrr::BitGrid>(
    grids: Vec<rqrr::Grid<G>>,
    pad: i32,
    scale: f32,
    multiple: bool,
) -> Vec<ScannedCode> {
    let mut out = Vec::new();
    for grid in grids {
        let mut raw = Vec::new();
        if grid.decode_to(&mut raw).is_ok() {
            let text = String::from_utf8(raw)
                .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
            let points = grid
                .bounds
                .iter()
                .map(|p| [(p.x - pad) as f32 / scale, (p.y - pad) as f32 / scale])
                .collect();
            out.push(ScannedCode {
                text,
                format: "QR_CODE".into(),
                points,
            });
            if !multiple {
                break;
            }
        }
    }
    out
}

fn scan_qr_once(luma: &GrayImage, inverted: bool, scale: f32, multiple: bool) -> Vec<ScannedCode> {
    let (w, h) = luma.dimensions();
    if w < 12 || h < 12 {
        return Vec::new();
    }
    let pad = (w.min(h) / 12).clamp(12, 48);
    let pad_u = pad as usize;
    let pw = w as usize + pad_u * 2;
    let ph = h as usize + pad_u * 2;
    let w_u = w as usize;
    let h_u = h as usize;
    let raw = luma.as_raw();
    let thresh = otsu_threshold(luma);

    // Pass 1: Global Otsu bitmap with white quiet-zone padding.
    // Crisp digital/screenshot QR codes often have pure-black finder bars wider than rqrr's
    // adaptive `w/8` window, which drives row_average to 0 (`0 < 0` is false -> hollowed bars).
    let mut prep_otsu = rqrr::PreparedImage::prepare_from_bitmap(pw, ph, |x, y| {
        if x < pad_u || y < pad_u || x >= pad_u + w_u || y >= pad_u + h_u {
            return false;
        }
        let px = raw[(y - pad_u) * w_u + (x - pad_u)];
        if inverted { px > thresh } else { px < thresh }
    });
    let hits = collect_qr_grids(prep_otsu.detect_grids(), pad as i32, scale, multiple);
    if !hits.is_empty() {
        return hits;
    }

    // Pass 2: Adaptive rqrr thresholding on white-padded grayscale (handles uneven lighting).
    let base = if inverted {
        invert_luma(luma)
    } else {
        luma.clone()
    };
    let padded = pad_luma_white(&base, pad);
    let mut prep_adapt = rqrr::PreparedImage::prepare(padded);
    collect_qr_grids(prep_adapt.detect_grids(), pad as i32, scale, multiple)
}

fn scan_qr(luma: &GrayImage, try_harder: bool, multiple: bool) -> Vec<ScannedCode> {
    let hits = scan_qr_once(luma, false, 1.0, multiple);
    if !hits.is_empty() || !try_harder {
        return hits;
    }
    let inv_hits = scan_qr_once(luma, true, 1.0, multiple);
    if !inv_hits.is_empty() {
        return inv_hits;
    }
    let (w, h) = luma.dimensions();
    let max_dim = w.max(h);
    let targets: &[u32] = if max_dim > 1600 {
        &[1200, 480]
    } else if max_dim > 640 {
        &[480]
    } else {
        &[]
    };
    for &target in targets {
        let scale = target as f32 / max_dim as f32;
        let nw = (w as f32 * scale).round().max(1.0) as u32;
        let nh = (h as f32 * scale).round().max(1.0) as u32;
        let small = image::imageops::resize(luma, nw, nh, FilterType::Triangle);
        let s_hits = scan_qr_once(&small, false, scale, multiple);
        if !s_hits.is_empty() {
            return s_hits;
        }
        let s_inv = scan_qr_once(&small, true, scale, multiple);
        if !s_inv.is_empty() {
            return s_inv;
        }
    }
    Vec::new()
}

fn scan_1d_codes(
    luma: &GrayImage,
    allowed: &[crate::barcode_1d::Barcode1dFormat],
    rotated_90: bool,
    multiple: bool,
) -> Vec<ScannedCode> {
    let w = luma.width() as f32;
    let mut out = Vec::new();
    for hit in crate::barcode_1d::scan_1d(luma, allowed) {
        let points = if rotated_90 {
            vec![[hit.y, w - hit.x_start], [hit.y, w - hit.x_end]]
        } else {
            vec![[hit.x_start, hit.y], [hit.x_end, hit.y]]
        };
        out.push(ScannedCode {
            text: hit.text,
            format: hit.format.as_str().to_owned(),
            points,
        });
        if !multiple {
            break;
        }
    }
    out
}

/// Scans an image file for QR codes (`rqrr`) and common 1D barcodes (`CODE_128`, `EAN_13`,
/// `EAN_8`, `UPC_A`, `CODE_39`) in pure Rust. Returns an empty vector when nothing is detected.
pub fn scan_codes(raw_path: &str, opts: &ScanCodesOptions) -> Result<Vec<ScannedCode>, String> {
    let path = crate::fs_ops::resolve_path(raw_path)?;
    crate::fs_ops::guard_not_protected_secret_path(&path)?;
    let meta = std::fs::metadata(&path).map_err(|e| format!("failed to stat image: {e}"))?;
    if !meta.is_file() {
        return Err("target path is not a regular file".into());
    }
    if meta.len() > MAX_IMAGE_INPUT_BYTES {
        return Err(format!(
            "image exceeds {MAX_IMAGE_INPUT_BYTES} bytes limit ({} bytes)",
            meta.len()
        ));
    }

    let mut want_qr = false;
    let mut allowed_1d = Vec::new();
    let mut has_filter = false;
    for raw_fmt in &opts.formats {
        if raw_fmt.trim().is_empty() {
            continue;
        }
        has_filter = true;
        match parse_code_format(raw_fmt)? {
            CodeFormat::Qr => want_qr = true,
            CodeFormat::OneD(f) => {
                if !allowed_1d.contains(&f) {
                    allowed_1d.push(f);
                }
            }
        }
    }
    let scan_qr_enabled = !has_filter || want_qr;
    let scan_1d_enabled = !has_filter || !allowed_1d.is_empty();

    let try_harder = opts.try_harder.unwrap_or(true);
    let multiple = opts.multiple.unwrap_or(true);

    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIM);
    limits.max_image_height = Some(MAX_IMAGE_DIM);
    limits.max_alloc = Some(MAX_IMAGE_PIXELS.saturating_mul(4));
    let mut reader = ImageReader::open(&path)
        .map_err(|e| format!("failed to open image: {e}"))?
        .with_guessed_format()
        .map_err(|e| format!("failed to detect image format: {e}"))?;
    reader.limits(limits);
    let img = reader
        .decode()
        .map_err(|e| format!("failed to decode image: {e}"))?;
    let luma = to_luma_on_white(&img);

    let mut candidates = Vec::new();

    if scan_qr_enabled {
        candidates.extend(scan_qr(&luma, try_harder, multiple));
    }

    if scan_1d_enabled && (multiple || candidates.is_empty()) {
        let mut bar_hits = scan_1d_codes(&luma, &allowed_1d, false, multiple);
        if bar_hits.is_empty() && try_harder {
            let rot = image::imageops::rotate90(&luma);
            bar_hits = scan_1d_codes(&rot, &allowed_1d, true, multiple);
        }
        if bar_hits.is_empty() && try_harder {
            let inv = invert_luma(&luma);
            bar_hits = scan_1d_codes(&inv, &allowed_1d, false, multiple);
        }
        candidates.extend(bar_hits);
    }

    let mut seen = HashMap::<(String, String), ()>::new();
    let mut out = Vec::with_capacity(candidates.len());
    for item in candidates {
        if seen
            .insert((item.format.clone(), item.text.clone()), ())
            .is_some()
        {
            continue;
        }
        out.push(item);
        if !multiple {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    #[test]
    fn info_and_process_transforms_and_formats() {
        let root = std::env::temp_dir().join(format!("mioclip_image_ops_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let src = root.join("src.png");
        let mut rgba = RgbaImage::new(40, 20);
        for (x, y, p) in rgba.enumerate_pixels_mut() {
            *p = Rgba([(x * 6) as u8, (y * 12) as u8, 128, 255]);
        }
        rgba.save(&src).unwrap();
        let src_s = src.to_string_lossy();

        let meta = info(&src_s).unwrap();
        assert_eq!(meta.width, 40);
        assert_eq!(meta.height, 20);
        assert_eq!(meta.format, "png");
        assert!(meta.bytes > 0);

        // Resize maxWidth + crop + rotate 90 + grayscale -> JPEG
        let jpg = root.join("out.jpg");
        let r_jpg = process(
            &src_s,
            &jpg.to_string_lossy(),
            &ImageProcessOptions {
                crop: Some(ImageCrop {
                    x: 4,
                    y: 2,
                    width: 30,
                    height: 16,
                }),
                rotate: Some(90),
                max_width: Some(10),
                quality: Some(80),
                grayscale: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r_jpg.format, "jpeg");
        assert_eq!(r_jpg.width, 10);
        assert!(r_jpg.height > 0 && r_jpg.bytes > 0);
        assert_eq!(info(&jpg.to_string_lossy()).unwrap().format, "jpeg");

        // PNG -> WebP lossless
        let webp = root.join("out.webp");
        let r_webp = process(
            &src_s,
            &webp.to_string_lossy(),
            &ImageProcessOptions {
                format: Some("webp".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r_webp.format, "webp");
        assert_eq!((r_webp.width, r_webp.height), (40, 20));
        assert_eq!(info(&webp.to_string_lossy()).unwrap().format, "webp");

        // PNG -> GIF
        let gif = root.join("out.gif");
        let r_gif = process(
            &src_s,
            &gif.to_string_lossy(),
            &ImageProcessOptions {
                format: Some("gif".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(r_gif.format, "gif");
        assert_eq!(info(&gif.to_string_lossy()).unwrap().format, "gif");

        // Invalid rotate rejected
        assert!(
            process(
                &src_s,
                &root.join("bad.png").to_string_lossy(),
                &ImageProcessOptions {
                    rotate: Some(45),
                    ..Default::default()
                }
            )
            .is_err()
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    fn save_qr_png(content: &str, path: &Path) {
        let code = qrcode::QrCode::new(content.as_bytes()).unwrap();
        let w = code.width() as u32;
        let (scale, quiet) = (4u32, 4u32);
        let mut img = GrayImage::from_pixel(
            (w + quiet * 2) * scale,
            (w + quiet * 2) * scale,
            image::Luma([255u8]),
        );
        for y in 0..w {
            for x in 0..w {
                if code[(x as usize, y as usize)] == qrcode::Color::Dark {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            img.put_pixel(
                                (x + quiet) * scale + dx,
                                (y + quiet) * scale + dy,
                                image::Luma([0u8]),
                            );
                        }
                    }
                }
            }
        }
        img.save(path).unwrap();
    }

    #[test]
    fn scan_codes_decodes_qr_code128_ean13_rotated_blank_and_format_filter() {
        let root = std::env::temp_dir().join(format!("mioclip_scan_codes_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        // 1. QR code with UTF-8 / URL text
        let qr_path = root.join("qr.png");
        save_qr_png("https://mioclip.github.io/?q=扫码", &qr_path);
        let qr_res = scan_codes(&qr_path.to_string_lossy(), &ScanCodesOptions::default()).unwrap();
        assert_eq!(qr_res.len(), 1);
        assert_eq!(qr_res[0].format, "QR_CODE");
        assert_eq!(qr_res[0].text, "https://mioclip.github.io/?q=扫码");

        // 2. Inverted QR code (white on dark)
        let inv_qr_path = root.join("qr_inv.png");
        invert_luma(&image::open(&qr_path).unwrap().to_luma8())
            .save(&inv_qr_path)
            .unwrap();
        let inv_res =
            scan_codes(&inv_qr_path.to_string_lossy(), &ScanCodesOptions::default()).unwrap();
        assert_eq!(inv_res.len(), 1);
        assert_eq!(inv_res[0].text, "https://mioclip.github.io/?q=扫码");

        // 3. Format filter excludes mismatch and accepts friendly alias
        let filtered_out = scan_codes(
            &qr_path.to_string_lossy(),
            &ScanCodesOptions {
                formats: vec!["EAN_13".into()],
                ..Default::default()
            },
        )
        .unwrap();
        assert!(filtered_out.is_empty());
        let filtered_in = scan_codes(
            &qr_path.to_string_lossy(),
            &ScanCodesOptions {
                formats: vec!["qr".into()],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(filtered_in.len(), 1);

        // 4. Code 128 barcode + 90-degree rotated Code 128 + EAN-13
        let c128_path = root.join("code128.png");
        let c128_img = crate::barcode_1d::tests::encode_code128_b("MIOCLIP-2026");
        c128_img.save(&c128_path).unwrap();
        let c128_res =
            scan_codes(&c128_path.to_string_lossy(), &ScanCodesOptions::default()).unwrap();
        assert_eq!(c128_res.len(), 1);
        assert_eq!(c128_res[0].format, "CODE_128");
        assert_eq!(c128_res[0].text, "MIOCLIP-2026");

        let rot_path = root.join("code128_rot90.png");
        image::imageops::rotate90(&c128_img)
            .save(&rot_path)
            .unwrap();
        let rot_res =
            scan_codes(&rot_path.to_string_lossy(), &ScanCodesOptions::default()).unwrap();
        assert_eq!(rot_res.len(), 1);
        assert_eq!(rot_res[0].format, "CODE_128");
        assert_eq!(rot_res[0].text, "MIOCLIP-2026");

        let ean_path = root.join("ean13.png");
        crate::barcode_1d::tests::encode_ean13("6901234567892")
            .save(&ean_path)
            .unwrap();
        let ean_res =
            scan_codes(&ean_path.to_string_lossy(), &ScanCodesOptions::default()).unwrap();
        assert_eq!(ean_res.len(), 1);
        assert_eq!(ean_res[0].format, "EAN_13");
        assert_eq!(ean_res[0].text, "6901234567892");

        // 5. Blank white image returns empty array
        let blank_path = root.join("blank.png");
        GrayImage::from_pixel(120, 120, image::Luma([255u8]))
            .save(&blank_path)
            .unwrap();
        let blank_res =
            scan_codes(&blank_path.to_string_lossy(), &ScanCodesOptions::default()).unwrap();
        assert!(blank_res.is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_codes_decodes_large_crisp_digital_and_zero_quiet_zone_qr() {
        let root = std::env::temp_dir().join(format!("mioclip_scan_crisp_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let payload = "https://mioclip.github.io/docs/qr-crisp-digital-test?id=440";
        let code = qrcode::QrCode::new(payload.as_bytes()).unwrap();
        let modules = code.width() as u32;

        // 1. Crisp 440x440 pure-black-on-white JPEG with tight quiet zone (reproduces rqrr w/8 bug).
        let scale = 14u32;
        let quiet = 1u32;
        let size = (modules + quiet * 2) * scale;
        let mut big = GrayImage::from_pixel(size, size, image::Luma([255u8]));
        for y in 0..modules {
            for x in 0..modules {
                if code[(x as usize, y as usize)] == qrcode::Color::Dark {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            big.put_pixel(
                                (x + quiet) * scale + dx,
                                (y + quiet) * scale + dy,
                                image::Luma([0u8]),
                            );
                        }
                    }
                }
            }
        }
        let jpg_path = root.join("crisp_440.jpg");
        image::imageops::resize(&big, 440, 440, FilterType::Nearest)
            .save(&jpg_path)
            .unwrap();
        let jpg_res =
            scan_codes(&jpg_path.to_string_lossy(), &ScanCodesOptions::default()).unwrap();
        assert_eq!(jpg_res.len(), 1, "expected crisp 440x440 QR JPEG to decode");
        assert_eq!(jpg_res[0].format, "QR_CODE");
        assert_eq!(jpg_res[0].text, payload);

        // 2. Zero quiet-zone cropped PNG.
        let crop_px = modules * 10;
        let mut tight = GrayImage::from_pixel(crop_px, crop_px, image::Luma([255u8]));
        for y in 0..modules {
            for x in 0..modules {
                if code[(x as usize, y as usize)] == qrcode::Color::Dark {
                    for dy in 0..10 {
                        for dx in 0..10 {
                            tight.put_pixel(x * 10 + dx, y * 10 + dy, image::Luma([0u8]));
                        }
                    }
                }
            }
        }
        let tight_path = root.join("zero_quiet.png");
        tight.save(&tight_path).unwrap();
        let tight_res =
            scan_codes(&tight_path.to_string_lossy(), &ScanCodesOptions::default()).unwrap();
        assert_eq!(tight_res.len(), 1, "expected zero-quiet-zone QR to decode");
        assert_eq!(tight_res[0].text, payload);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_codes_decodes_transparent_rgba_qr_png() {
        let root = std::env::temp_dir().join(format!("mioclip_scan_rgba_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let payload = "https://mioclip.github.io/alpha-qr";
        let code = qrcode::QrCode::new(payload.as_bytes()).unwrap();
        let modules = code.width() as u32;
        let (scale, quiet) = (6u32, 2u32);
        let size = (modules + quiet * 2) * scale;
        let mut rgba = RgbaImage::from_pixel(size, size, Rgba([0, 0, 0, 0]));
        for y in 0..modules {
            for x in 0..modules {
                if code[(x as usize, y as usize)] == qrcode::Color::Dark {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            rgba.put_pixel(
                                (x + quiet) * scale + dx,
                                (y + quiet) * scale + dy,
                                Rgba([0, 0, 0, 255]),
                            );
                        }
                    }
                }
            }
        }
        let path = root.join("transparent_qr.png");
        rgba.save(&path).unwrap();
        let res = scan_codes(&path.to_string_lossy(), &ScanCodesOptions::default()).unwrap();
        assert_eq!(res.len(), 1, "expected transparent RGBA QR PNG to decode");
        assert_eq!(res[0].format, "QR_CODE");
        assert_eq!(res[0].text, payload);

        let _ = std::fs::remove_dir_all(&root);
    }
}
