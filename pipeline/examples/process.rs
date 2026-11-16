//! Desktop preview: runs every preset profile on a photo and writes one PNG each.
//!
//! cargo run -p nacarat-pipeline --example process --target aarch64-apple-darwin -- photo.jpg out/
//!
//! Crop + downsample here use a high-quality CPU resize, standing in for the camera's
//! hardware scaler, so results are close to (not bit-identical with) the device.

use std::path::PathBuf;

use image::imageops::FilterType;
use image::{RgbImage, imageops};
use nacarat_pipeline::{Image, Pipeline, Profile};

/// Each output pixel becomes a ZOOM x ZOOM block so dither patterns stay visible.
const ZOOM: u32 = 3;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(input), Some(out_dir)) = (args.next(), args.next()) else {
        eprintln!("usage: process <input image> <output dir>");
        std::process::exit(2);
    };
    let out_dir = PathBuf::from(out_dir);
    std::fs::create_dir_all(&out_dir)?;
    let photo = image::open(&input)?.to_rgb8();

    for profile in Profile::presets() {
        let (w, h) = (profile.output.width, profile.output.height);
        let scaled = cover(&photo, w, h);
        let mut img = Image::from_pixels(w, h, scaled.pixels().map(|p| p.0).collect());
        Pipeline::new(profile.clone()).process(&mut img);

        let flat: Vec<u8> = img.pixels().iter().flatten().copied().collect();
        let result = RgbImage::from_raw(w, h, flat).expect("size matches");
        let zoomed = imageops::resize(&result, w * ZOOM, h * ZOOM, FilterType::Nearest);
        let path = out_dir.join(format!("{}.png", profile.name.to_lowercase().replace(' ', "-")));
        zoomed.save(&path)?;
        println!("{:<12} {w}x{h} -> {}", profile.name, path.display());
    }
    Ok(())
}

/// Centre-crops to the target aspect ratio, then resizes to exactly w x h.
fn cover(src: &RgbImage, w: u32, h: u32) -> RgbImage {
    let (sw, sh) = src.dimensions();
    let (cw, ch) = if u64::from(sw) * u64::from(h) > u64::from(sh) * u64::from(w) {
        ((u64::from(sh) * u64::from(w) / u64::from(h)) as u32, sh)
    } else {
        (sw, (u64::from(sw) * u64::from(h) / u64::from(w)) as u32)
    };
    let crop = imageops::crop_imm(src, (sw - cw) / 2, (sh - ch) / 2, cw, ch).to_image();
    imageops::resize(&crop, w, h, FilterType::Triangle)
}
