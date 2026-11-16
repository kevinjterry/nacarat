//! microSD storage: mounting and saving photos.

use std::ffi::CStr;
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use esp_idf_svc::sys::{self, esp, EspError};
use nacarat_pipeline::{Dither, Image, Profile};

const MOUNT_POINT: &CStr = c"/sdcard";
/// On-chip LDO channel that powers the card slot on this board.
const SD_LDO_CHANNEL: i32 = 4;
const PHOTO_DIR: &str = "/sdcard/NACARAT";

pub struct Storage {
    card: *mut sys::sdmmc_card_t,
    next_number: u32,
}

// SAFETY: the card handle is only used on unmount (Drop); FATFS serialises file access.
unsafe impl Send for Storage {}

impl Storage {
    /// Mounts the card (never formats it) and finds the next free photo number.
    pub fn mount() -> Result<Self, EspError> {
        let mut card = core::ptr::null_mut();
        // SAFETY: NUL-terminated path; `card` receives the handle on success.
        esp!(unsafe { sys::nacarat_sd_mount(MOUNT_POINT.as_ptr(), SD_LDO_CHANNEL, &mut card) })?;
        let storage = Self { card, next_number: next_free_number(Path::new(PHOTO_DIR)) };
        // SAFETY: card is valid after a successful mount.
        let c = unsafe { &*card };
        let mb = c.csd.capacity.max(0) as u64 * c.csd.sector_size.max(0) as u64 / (1024 * 1024);
        log::info!("microSD mounted: {mb} MB, next photo #{}", storage.next_number);
        Ok(storage)
    }

    /// Saves `image` as the next `IMG_####.png`. Profiles that quantise to a palette
    /// are written as palette-indexed PNGs (much smaller).
    pub fn save_photo(&mut self, image: &Image, profile: &Profile) -> std::io::Result<PathBuf> {
        fs::create_dir_all(PHOTO_DIR)?;
        let path = Path::new(PHOTO_DIR).join(format!("IMG_{:04}.png", self.next_number));
        let palette = match profile.quantize.method {
            Dither::Off => None,
            _ => Some(profile.quantize.palette.colors.as_slice()),
        };
        write_png(&path, image, palette)?;
        self.next_number += 1;
        Ok(path)
    }
}

impl Drop for Storage {
    fn drop(&mut self) {
        // SAFETY: mounted by us with this handle.
        unsafe { sys::nacarat_sd_unmount(MOUNT_POINT.as_ptr(), self.card) };
    }
}

/// One past the highest existing `IMG_####.png` number (1 for an empty folder).
fn next_free_number(dir: &Path) -> u32 {
    let Ok(entries) = fs::read_dir(dir) else { return 1 };
    entries
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|name| {
            let upper = name.to_ascii_uppercase();
            upper.strip_prefix("IMG_")?.strip_suffix(".PNG")?.parse::<u32>().ok()
        })
        .max()
        .map_or(1, |n| n + 1)
}

fn write_png(path: &Path, image: &Image, palette: Option<&[[u8; 3]]>) -> std::io::Result<()> {
    let file = BufWriter::with_capacity(16 * 1024, File::create(path)?);
    let mut encoder = png::Encoder::new(file, image.width(), image.height());
    encoder.set_compression(png::Compression::Fast);
    let data: Vec<u8> = match palette {
        // Every pixel is a palette colour after quantisation; store indices.
        Some(colors) if colors.len() <= 256 => {
            encoder.set_color(png::ColorType::Indexed);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_palette(colors.iter().flatten().copied().collect::<Vec<u8>>());
            image
                .pixels()
                .iter()
                .map(|px| colors.iter().position(|c| c == px).unwrap_or(0) as u8)
                .collect()
        }
        _ => {
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            image.pixels().iter().flatten().copied().collect()
        }
    };
    let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
    writer.write_image_data(&data).map_err(std::io::Error::other)?;
    writer.finish().map_err(std::io::Error::other)
}
