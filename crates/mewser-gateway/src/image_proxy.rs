use std::io::Cursor;
use std::time::Duration;

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{ImageFormat, ImageReader, Limits, RgbImage};
use mewser_proto::{ApiError, ErrorCode};

pub const IMAGE_FETCH_TIMEOUT: Duration = Duration::from_secs(10);
pub const MAX_IMAGE_RAW_BYTES: usize = 5 * 1024 * 1024;
pub const MAX_DECODED_PIXELS: u64 = 16_000_000;

/// Matte background matching Mewser's Warm Minimal Gray dark theme (`#181A1B`).
const MATTE_RGB: [u8; 3] = [0x18, 0x1A, 0x1B];

/// Decodes PNG/JPEG/WebP/GIF with strict pixel limits, composites alpha onto `#181A1B`,
/// downscales if wider than `max_width`, and encodes as compact baseline JPEG.
pub fn transcode_to_jpeg(raw: &[u8], max_width: u32, quality: u8) -> Result<Vec<u8>, ApiError> {
    let format = image::guess_format(raw).map_err(|_| ApiError {
        code: ErrorCode::UpstreamFailed,
        message: "unsupported or invalid image data".into(),
    })?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif
    ) {
        return Err(ApiError {
            code: ErrorCode::UpstreamFailed,
            message: format!("unsupported image format: {format:?}"),
        });
    }

    let mut reader = ImageReader::with_format(Cursor::new(raw), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);

    let (w, h) = reader.into_dimensions().map_err(|_| ApiError {
        code: ErrorCode::UpstreamFailed,
        message: "failed to read image dimensions".into(),
    })?;
    if u64::from(w).saturating_mul(u64::from(h)) > MAX_DECODED_PIXELS {
        return Err(ApiError {
            code: ErrorCode::PayloadTooLarge,
            message: "image dimensions exceed pixel limit".into(),
        });
    }

    let mut reader = ImageReader::with_format(Cursor::new(raw), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);

    let img = reader.decode().map_err(|_| ApiError {
        code: ErrorCode::UpstreamFailed,
        message: "failed to decode image".into(),
    })?;

    let resized = if img.width() > max_width && max_width > 0 {
        let new_h = ((u64::from(img.height()) * u64::from(max_width)) / u64::from(img.width()))
            .max(1) as u32;
        img.resize_exact(max_width, new_h, FilterType::Triangle)
    } else {
        img
    };

    let rgba = resized.to_rgba8();
    let (rw, rh) = rgba.dimensions();
    let mut rgb = RgbImage::new(rw, rh);
    for (x, y, px) in rgba.enumerate_pixels() {
        let a = u16::from(px[3]);
        let inv = 255 - a;
        let r = ((u16::from(px[0]) * a + u16::from(MATTE_RGB[0]) * inv) / 255) as u8;
        let g = ((u16::from(px[1]) * a + u16::from(MATTE_RGB[1]) * inv) / 255) as u8;
        let b = ((u16::from(px[2]) * a + u16::from(MATTE_RGB[2]) * inv) / 255) as u8;
        rgb.put_pixel(x, y, image::Rgb([r, g, b]));
    }

    let mut out = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut out, quality);
    encoder.encode_image(&rgb).map_err(|_| ApiError {
        code: ErrorCode::Internal,
        message: "failed to encode JPEG".into(),
    })?;
    Ok(out)
}
