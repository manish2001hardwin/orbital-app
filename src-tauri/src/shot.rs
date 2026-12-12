//! Screenshot → small JPEG for a vision model. Capture is Windows-only (xcap);
//! the downscale/encode path is portable and unit-tested.

use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::{imageops::FilterType, DynamicImage, RgbaImage};
use std::time::Instant;

/// Long-edge limit. Vision models downscale beyond ~1.5k px anyway, so larger images
/// only add upload time.
pub const MAX_SIDE: u32 = 1568;
pub const JPEG_QUALITY: u8 = 85;

pub struct Shot {
    pub jpeg_b64: String,
    pub width: u32,
    pub height: u32,
    pub jpeg_bytes: usize,
    pub encode_ms: u128,
}

#[cfg(windows)]
pub fn capture_primary() -> Result<RgbaImage, String> {
    let monitors = xcap::Monitor::all().map_err(|e| format!("Could not list screens: {e}"))?;
    let chosen = monitors
        .iter()
        .find(|m| m.is_primary().unwrap_or(false))
        .or_else(|| monitors.first())
        .ok_or("No screen found.")?;
    chosen.capture_image().map_err(|e| format!("Could not capture the screen: {e}"))
}

#[cfg(not(windows))]
pub fn capture_primary() -> Result<RgbaImage, String> {
    Err("Screenshots work on Windows only.".into())
}

pub fn encode(img: &RgbaImage, max_side: u32, quality: u8) -> Result<Shot, String> {
    let started = Instant::now();
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return Err("The screenshot was empty.".into());
    }
    let long = w.max(h);
    let rgb = if long > max_side {
        let scale = max_side as f64 / long as f64;
        let nw = ((w as f64 * scale).round() as u32).max(1);
        let nh = ((h as f64 * scale).round() as u32).max(1);
        DynamicImage::ImageRgba8(image::imageops::resize(img, nw, nh, FilterType::Triangle)).to_rgb8()
    } else {
        DynamicImage::ImageRgba8(img.clone()).to_rgb8()
    };
    let (ow, oh) = (rgb.width(), rgb.height());
    let mut buf: Vec<u8> = Vec::with_capacity(256 * 1024);
    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality);
    rgb.write_with_encoder(enc).map_err(|e| format!("Could not encode the screenshot: {e}"))?;
    Ok(Shot {
        jpeg_bytes: buf.len(),
        jpeg_b64: STANDARD.encode(&buf),
        width: ow,
        height: oh,
        encode_ms: started.elapsed().as_millis(),
    })
}

/// Grab the primary screen and prepare it for a vision model.
pub fn grab() -> Result<Shot, String> {
    let img = capture_primary()?;
    encode(&img, MAX_SIDE, JPEG_QUALITY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn synthetic(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| Rgba([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8, 255]))
    }

    #[test]
    fn large_screens_are_downscaled_and_valid() {
        let img = synthetic(3840, 2160);
        let shot = encode(&img, MAX_SIDE, JPEG_QUALITY).unwrap();
        assert_eq!(shot.width, 1568);
        assert_eq!(shot.height, 882);
        let bytes = STANDARD.decode(&shot.jpeg_b64).unwrap();
        assert_eq!(bytes.len(), shot.jpeg_bytes);
        assert_eq!(&bytes[..3], &[0xFF, 0xD8, 0xFF], "JPEG magic");
        let back = image::load_from_memory(&bytes).unwrap();
        assert_eq!((back.width(), back.height()), (1568, 882));
        eprintln!("4K encode: {} ms, {} KB", shot.encode_ms, shot.jpeg_bytes / 1024);
    }

    #[test]
    fn small_screens_keep_their_size() {
        let shot = encode(&synthetic(1280, 720), MAX_SIDE, JPEG_QUALITY).unwrap();
        assert_eq!((shot.width, shot.height), (1280, 720));
    }

    #[test]
    fn portrait_and_empty() {
        let shot = encode(&synthetic(1000, 3000), MAX_SIDE, 80).unwrap();
        assert_eq!(shot.height, 1568);
        assert!(shot.width >= 522 && shot.width <= 523);
        assert!(encode(&RgbaImage::new(0, 0), MAX_SIDE, 80).is_err());
    }
}
