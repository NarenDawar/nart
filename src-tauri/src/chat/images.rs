//! Picture attachments: turning a picture file into a small JPEG for the
//! model, its token cost and a thumbnail.

use crate::error::{AppError, Result};
use crate::store::conversations::Picture;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use image::imageops::FilterType;
use image::{DynamicImage, ImageError, Limits, Rgb, RgbImage};

/// Most pixels a scaled picture may have.
pub const MAX_PIXELS: u64 = 1_048_576;
/// Widest or tallest side accepted before scaling.
pub const MAX_SIDE: u32 = 12_000;
/// Longest side of a thumbnail.
pub const THUMB_SIDE: u32 = 160;
/// One token per 32x32 block.
pub const TOKEN_BLOCK: u32 = 32;
/// Start and end markers for each picture.
pub const TOKEN_OVERHEAD: u32 = 4;
/// JPEG quality for pictures sent to the model.
pub const JPEG_QUALITY: u8 = 88;
/// JPEG quality for thumbnails.
pub const THUMB_QUALITY: u8 = 80;
/// Shown when a picture cannot be decoded.
pub const MSG_NOT_PICTURE: &str =
    "This picture couldn't be opened. Nart can read PNG, JPEG, WebP, GIF and BMP pictures.";
/// Shown when a picture exceeds the side limit.
pub const MSG_TOO_LARGE: &str =
    "This picture is too large to open. Pictures up to 12,000 pixels on a side work.";
/// File extensions that name a picture.
pub const EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "webp", "gif", "bmp"];

fn invalid(message: &str) -> AppError {
    AppError::Invalid(message.to_string())
}

/// True when `bytes` start like a PNG, JPEG, WebP, GIF or BMP file (magic bytes, not the name).
pub fn is_picture(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || bytes.starts_with(b"BM")
        || (bytes.starts_with(b"RIFF") && bytes.len() >= 12 && &bytes[8..12] == b"WEBP")
}

/// True when the file name ends in one of EXTENSIONS (case-insensitive).
pub fn has_picture_extension(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| EXTENSIONS.iter().any(|e| ext.eq_ignore_ascii_case(e)))
}

/// ceil(w/32) * ceil(h/32) + 4, saturating. 0x0 gives 4.
pub fn estimate_tokens(width: u32, height: u32) -> u32 {
    width
        .div_ceil(TOKEN_BLOCK)
        .saturating_mul(height.div_ceil(TOKEN_BLOCK))
        .saturating_add(TOKEN_OVERHEAD)
}

/// The (width, height) to scale to: unchanged if w*h <= MAX_PIXELS, otherwise
/// scaled by sqrt(MAX_PIXELS / (w*h)) keeping the aspect ratio, each side floored,
/// at least 1, and the result's w*h never above MAX_PIXELS. Never scales up.
pub fn fit(width: u32, height: u32) -> (u32, u32) {
    let area = u64::from(width) * u64::from(height);
    if area <= MAX_PIXELS {
        return (width, height);
    }
    let scale = (MAX_PIXELS as f64 / area as f64).sqrt();
    let mut w = ((width as f64 * scale).floor() as u32).max(1);
    let mut h = ((height as f64 * scale).floor() as u32).max(1);
    while u64::from(w) * u64::from(h) > MAX_PIXELS {
        if w >= h && w > 1 {
            w -= 1;
        } else if h > 1 {
            h -= 1;
        } else {
            break;
        }
    }
    (w, h)
}

fn decode(bytes: &[u8]) -> Result<DynamicImage> {
    if !is_picture(bytes) {
        return Err(invalid(MSG_NOT_PICTURE));
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| invalid(MSG_NOT_PICTURE))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    match reader.decode() {
        Ok(img) => Ok(img),
        Err(ImageError::Limits(_)) => Err(invalid(MSG_TOO_LARGE)),
        Err(_) => Err(invalid(MSG_NOT_PICTURE)),
    }
}

fn encode_jpeg(img: &DynamicImage, quality: u8) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality);
    encoder
        .encode_image(img)
        .map_err(|_| invalid(MSG_NOT_PICTURE))?;
    Ok(buf)
}

/// Decode, flatten transparency onto white, scale down with `fit` (Lanczos3),
/// encode as JPEG at JPEG_QUALITY. tokens = estimate_tokens of the final size.
pub fn process(bytes: &[u8]) -> Result<Picture> {
    let img = decode(bytes)?;
    let rgba = img.to_rgba8();
    let (src_w, src_h) = rgba.dimensions();
    let rgb = RgbImage::from_fn(src_w, src_h, |x, y| {
        let p = rgba.get_pixel(x, y);
        let a = u32::from(p[3]);
        let blend = |c: u8| {
            let c = u32::from(c);
            ((c * a / 255) + (255 * (255 - a) / 255)) as u8
        };
        Rgb([blend(p[0]), blend(p[1]), blend(p[2])])
    });
    let (width, height) = fit(src_w, src_h);
    let rgb = if (width, height) != (src_w, src_h) {
        image::imageops::resize(&rgb, width, height, FilterType::Lanczos3)
    } else {
        rgb
    };
    let jpeg = encode_jpeg(&DynamicImage::ImageRgb8(rgb), JPEG_QUALITY)?;
    Ok(Picture {
        jpeg,
        tokens: estimate_tokens(width, height),
        width,
        height,
    })
}

/// A JPEG at most THUMB_SIDE on its long side (never scaled up), THUMB_QUALITY, from a stored picture's JPEG.
pub fn thumbnail(jpeg: &[u8]) -> Result<Vec<u8>> {
    let img = decode(jpeg)?;
    let rgb = img.to_rgb8();
    let (src_w, src_h) = rgb.dimensions();
    let long = src_w.max(src_h);
    let (width, height) = if long > THUMB_SIDE {
        let scale = f64::from(THUMB_SIDE) / f64::from(long);
        let w = ((f64::from(src_w) * scale).round() as u32).clamp(1, THUMB_SIDE);
        let h = ((f64::from(src_h) * scale).round() as u32).clamp(1, THUMB_SIDE);
        (w, h)
    } else {
        (src_w, src_h)
    };
    let rgb = if (width, height) != (src_w, src_h) {
        image::imageops::resize(&rgb, width, height, FilterType::Triangle)
    } else {
        rgb
    };
    encode_jpeg(&DynamicImage::ImageRgb8(rgb), THUMB_QUALITY)
}

/// "data:image/jpeg;base64,<STANDARD base64 of jpeg>"
pub fn data_url(jpeg: &[u8]) -> String {
    format!("data:image/jpeg;base64,{}", STANDARD.encode(jpeg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageBuffer, ImageFormat, Rgb, Rgba};

    fn encode(img: &DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        img.write_to(&mut buf, format).unwrap();
        buf.into_inner()
    }

    fn rgb_png(w: u32, h: u32) -> Vec<u8> {
        let img: ImageBuffer<Rgb<u8>, Vec<u8>> =
            ImageBuffer::from_fn(w, h, |x, y| Rgb([(x % 256) as u8, (y % 256) as u8, 128]));
        encode(&DynamicImage::ImageRgb8(img), ImageFormat::Png)
    }

    #[test]
    fn magic_bytes_name_pictures() {
        let tiny = ImageBuffer::from_pixel(2, 2, Rgb([10u8, 20, 30]));
        let img = DynamicImage::ImageRgb8(tiny);
        assert!(is_picture(&encode(&img, ImageFormat::Png)));
        assert!(is_picture(&encode(&img, ImageFormat::Jpeg)));
        assert!(is_picture(&encode(&img, ImageFormat::Gif)));
        assert!(is_picture(&encode(&img, ImageFormat::Bmp)));
        assert!(is_picture(b"RIFF\0\0\0\0WEBPVP8 "));
        assert!(!is_picture(b"hello"));
        assert!(!is_picture(b"%PDF-1.7"));
        assert!(!is_picture(b""));
    }

    #[test]
    fn extensions_are_case_insensitive() {
        assert!(has_picture_extension("Shot.PNG"));
        assert!(has_picture_extension("a.jpeg"));
        assert!(!has_picture_extension("notes.txt"));
        assert!(!has_picture_extension("png"));
    }

    #[test]
    fn tokens_count_blocks() {
        assert_eq!(estimate_tokens(1600, 900), 50 * 29 + 4);
        assert_eq!(estimate_tokens(32, 32), 5);
        assert_eq!(estimate_tokens(33, 1), 2 + 4);
        assert_eq!(estimate_tokens(0, 0), 4);
    }

    #[test]
    fn fit_scales_down_to_the_pixel_budget() {
        assert_eq!(fit(800, 600), (800, 600));
        let (w, h) = fit(1600, 900);
        assert!((w as u64) * (h as u64) <= MAX_PIXELS);
        let before = 1600.0 / 900.0;
        let after = w as f64 / h as f64;
        assert!((after - before).abs() / before < 0.01);
        assert!(w >= 1300);
        let (_, h) = fit(20_000, 1);
        assert_eq!(h, 1);
        assert_eq!(fit(1, 1), (1, 1));
    }

    #[test]
    fn processes_a_large_png() {
        let p = process(&rgb_png(1600, 900)).unwrap();
        assert!((p.width as u64) * (p.height as u64) <= MAX_PIXELS);
        assert_eq!(&p.jpeg[..2], &[0xFF, 0xD8]);
        assert_eq!(p.tokens, estimate_tokens(p.width, p.height));
    }

    #[test]
    fn transparency_flattens_onto_white() {
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> =
            ImageBuffer::from_pixel(64, 64, Rgba([0, 0, 0, 0]));
        let png = encode(&DynamicImage::ImageRgba8(img), ImageFormat::Png);
        let p = process(&png).unwrap();
        let decoded = image::load_from_memory(&p.jpeg).unwrap().to_rgb8();
        let px = decoded.get_pixel(0, 0);
        assert!(px[0] >= 250 && px[1] >= 250 && px[2] >= 250, "{px:?}");
    }

    #[test]
    fn refuses_things_that_are_not_pictures() {
        let err = process(b"not a picture").unwrap_err();
        assert!(matches!(err, AppError::Invalid(ref m) if m == MSG_NOT_PICTURE));
    }

    #[test]
    fn refuses_a_picture_too_wide() {
        let img = DynamicImage::ImageRgb8(ImageBuffer::from_pixel(13_000, 10, Rgb([1u8, 2, 3])));
        let png = encode(&img, ImageFormat::Png);
        let err = process(&png).unwrap_err();
        assert!(matches!(err, AppError::Invalid(ref m) if m == MSG_TOO_LARGE));
    }

    #[test]
    fn thumbnails_keep_the_aspect() {
        let p = process(&rgb_png(1600, 900)).unwrap();
        let t = thumbnail(&p.jpeg).unwrap();
        let decoded = image::load_from_memory(&t).unwrap();
        assert!(decoded.width().abs_diff(160) <= 1, "{}", decoded.width());
        assert!(decoded.height().abs_diff(90) <= 1, "{}", decoded.height());
    }

    #[test]
    fn data_url_is_base64_jpeg() {
        assert_eq!(data_url(&[1, 2, 3]), "data:image/jpeg;base64,AQID");
    }
}
