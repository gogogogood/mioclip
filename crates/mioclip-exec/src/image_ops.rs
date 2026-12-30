//! Lightweight local image inspection and processing for JS extensions (`mioclip.image`).
//!
//! Reuses the workspace `image` crate (`png`, `jpeg`, `webp`, `gif`) with zero extra dependencies.

use std::io::Cursor;
use std::path::Path;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::webp::WebPEncoder;
use image::imageops::FilterType;
use image::{ImageFormat, ImageReader, Limits};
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
}
