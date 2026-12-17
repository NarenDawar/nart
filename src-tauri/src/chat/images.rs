//! Picture attachments: turning a picture file into a small JPEG for the
//! model, its token cost and a thumbnail.

use crate::error::{AppError, Result};
use crate::store::conversations::Picture;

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
pub const MSG_NOT_PICTURE: &str = "This picture couldn't be opened. Nart can read PNG, JPEG, WebP, GIF and BMP pictures.";
/// Shown when a picture exceeds the side limit.
pub const MSG_TOO_LARGE: &str = "This picture is too large to open. Pictures up to 12,000 pixels on a side work.";
/// File extensions that name a picture.
pub const EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "webp", "gif", "bmp"];

/// True when `bytes` start like a PNG, JPEG, WebP, GIF or BMP file (magic bytes, not the name).
pub fn is_picture(_bytes: &[u8]) -> bool {
    todo!()
}

/// True when the file name ends in one of EXTENSIONS (case-insensitive).
pub fn has_picture_extension(_name: &str) -> bool {
    todo!()
}

/// ceil(w/32) * ceil(h/32) + 4, saturating. 0x0 gives 4.
pub fn estimate_tokens(_width: u32, _height: u32) -> u32 {
    todo!()
}

/// The (width, height) to scale to: unchanged if w*h <= MAX_PIXELS, otherwise
/// scaled by sqrt(MAX_PIXELS / (w*h)) keeping the aspect ratio, each side floored,
/// at least 1, and the result's w*h never above MAX_PIXELS. Never scales up.
pub fn fit(_width: u32, _height: u32) -> (u32, u32) {
    todo!()
}

/// Decode, flatten transparency onto white, scale down with `fit` (Lanczos3),
/// encode as JPEG at JPEG_QUALITY. tokens = estimate_tokens of the final size.
pub fn process(_bytes: &[u8]) -> Result<Picture> {
    todo!()
}

/// A JPEG at most THUMB_SIDE on its long side (never scaled up), THUMB_QUALITY, from a stored picture's JPEG.
pub fn thumbnail(_jpeg: &[u8]) -> Result<Vec<u8>> {
    todo!()
}

/// "data:image/jpeg;base64,<STANDARD base64 of jpeg>"
pub fn data_url(_jpeg: &[u8]) -> String {
    todo!()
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
        assert_eq!(estimate_tokens(33, 1), 2 * 1 + 4);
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
