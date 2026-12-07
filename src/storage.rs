//! microSD storage: mounting and saving photos.

use std::ffi::CStr;
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use esp_idf_svc::sys::{self, esp, EspError};
use nacarat_pipeline::{palettes, Dither, Image, Palette, Profile};

const MOUNT_POINT: &CStr = c"/sdcard";
/// On-chip LDO channel that powers the card slot on this board.
const SD_LDO_CHANNEL: i32 = 4;
const PHOTO_DIR: &str = "/sdcard/NACARAT";
/// Palette files (.hex, .gpl, .txt) dropped here show up in the PAL list.
const PALETTE_DIR: &str = "/sdcard/NACARAT/PALETTES";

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
        let storage = Self {
            card,
            next_number: next_free_number(Path::new(PHOTO_DIR)),
        };
        // SAFETY: card is valid after a successful mount.
        let c = unsafe { &*card };
        let mb = c.csd.capacity.max(0) as u64 * c.csd.sector_size.max(0) as u64 / (1024 * 1024);
        log::info!(
            "microSD mounted: {mb} MB, next photo #{}",
            storage.next_number
        );
        Ok(storage)
    }

    /// Reads every palette file in [`PALETTE_DIR`], sorted by name. Bad files are
    /// logged and skipped. Creates the folder if it's missing, so it's easy to find.
    pub fn load_palettes(&self) -> Vec<Palette> {
        if let Err(e) = fs::create_dir_all(PALETTE_DIR) {
            log::warn!("can't create {PALETTE_DIR}: {e}");
            return Vec::new();
        }
        let Ok(entries) = fs::read_dir(PALETTE_DIR) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .collect();
        log::info!("{PALETTE_DIR}: {} file(s)", names.len());
        names.sort_by_key(|n| n.to_ascii_lowercase());
        let mut loaded = Vec::new();
        for name in names {
            // Skip macOS metadata files (._name) and anything that isn't a palette.
            let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
            if name.starts_with('.') {
                continue;
            }
            if !matches!(ext.as_deref(), Some("hex" | "gpl" | "txt")) {
                log::info!("palette folder: ignoring {name} (not .hex/.gpl/.txt)");
                continue;
            }
            let parsed = fs::read_to_string(Path::new(PALETTE_DIR).join(&name))
                .map_err(|e| e.to_string())
                .and_then(|text| palettes::parse(&name, &text));
            match parsed {
                Ok(p) => {
                    log::info!("palette {}: {} colours", p.name, p.colors.len());
                    loaded.push(p);
                }
                Err(e) => log::warn!("palette {name} skipped: {e}"),
            }
        }
        loaded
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
        write_png(&path, image, palette, profile.output.save_scale())?;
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
    let Ok(entries) = fs::read_dir(dir) else {
        return 1;
    };
    entries
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|name| {
            let upper = name.to_ascii_uppercase();
            upper
                .strip_prefix("IMG_")?
                .strip_suffix(".PNG")?
                .parse::<u32>()
                .ok()
        })
        .max()
        .map_or(1, |n| n + 1)
}

/// Writes `image` enlarged `scale` times, each pixel a solid block. (The enlarged
/// data, up to ~2 MB, goes in PSRAM; png's streaming writer needs more stack than the
/// main task has.)
fn write_png(
    path: &Path,
    image: &Image,
    palette: Option<&[[u8; 3]]>,
    scale: u32,
) -> std::io::Result<()> {
    let file = BufWriter::with_capacity(16 * 1024, File::create(path)?);
    let mut encoder = png::Encoder::new(file, image.width() * scale, image.height() * scale);
    encoder.set_compression(png::Compression::Fast);
    encoder.set_depth(png::BitDepth::Eight);
    // Every pixel is a palette colour after quantisation; store indices.
    let palette = palette.filter(|colors| colors.len() <= 256);
    let channels = match palette {
        Some(colors) => {
            encoder.set_color(png::ColorType::Indexed);
            encoder.set_palette(colors.iter().flatten().copied().collect::<Vec<u8>>());
            1
        }
        None => {
            encoder.set_color(png::ColorType::Rgb);
            3
        }
    };
    let scale = scale as usize;
    let out_row = image.width() as usize * scale * channels;
    let mut data = Vec::with_capacity(out_row * image.height() as usize * scale);
    for src in image.pixels().chunks_exact(image.width() as usize) {
        let start = data.len();
        for px in src {
            match palette {
                Some(colors) => {
                    let index = colors.iter().position(|c| c == px).unwrap_or(0) as u8;
                    data.extend(std::iter::repeat_n(index, scale));
                }
                None => (0..scale).for_each(|_| data.extend_from_slice(px)),
            }
        }
        for _ in 1..scale {
            data.extend_from_within(start..start + out_row);
        }
    }
    let mut writer = encoder.write_header().map_err(std::io::Error::other)?;
    writer
        .write_image_data(&data)
        .map_err(std::io::Error::other)?;
    writer.finish().map_err(std::io::Error::other)
}
