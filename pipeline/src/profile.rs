use crate::image::Rgb;

/// The complete description of a photo's look. Plain data: easy to save, load, edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    /// Final image size. Its aspect ratio defines the crop.
    pub output: OutputSize,
    pub color: ColorAdjust,
    pub quantize: Quantize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutputSize {
    pub width: u32,
    pub height: u32,
}

/// Global tone/colour adjustments, each in -100..=100 (0 = unchanged).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ColorAdjust {
    pub brightness: i8,
    pub contrast: i8,
    pub saturation: i8,
}

/// Reduction to a limited palette. The variant picks the algorithm.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Quantize {
    /// Full colour.
    None,
    /// Snap each pixel to the nearest palette colour, no dithering.
    Nearest { palette: Palette },
    /// Ordered (Bayer matrix) dithering: a regular, crosshatch-like pattern.
    /// `spread` is the dither amplitude in 0..=255 levels; larger = more pattern.
    Ordered { palette: Palette, matrix: Bayer, spread: u8 },
}

/// Bayer threshold matrix size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bayer {
    X2,
    X4,
    X8,
}

impl Bayer {
    pub fn size(self) -> usize {
        match self {
            Bayer::X2 => 2,
            Bayer::X4 => 4,
            Bayer::X8 => 8,
        }
    }
}

/// A set of output colours.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    pub name: String,
    pub colors: Vec<Rgb>,
}

impl Palette {
    pub fn mono() -> Self {
        Self { name: "Mono".into(), colors: vec![[0, 0, 0], [255, 255, 255]] }
    }

    /// Four shades of green, like an early handheld LCD.
    pub fn four_green() -> Self {
        Self {
            name: "Four green".into(),
            colors: vec![[15, 56, 15], [48, 98, 48], [139, 172, 15], [155, 188, 15]],
        }
    }

    /// Every corner of the RGB cube: black, white, primaries, secondaries.
    pub fn rgb_cube() -> Self {
        let mut colors = Vec::with_capacity(8);
        for r in [0, 255] {
            for g in [0, 255] {
                for b in [0, 255] {
                    colors.push([r, g, b]);
                }
            }
        }
        Self { name: "RGB cube".into(), colors }
    }
}

impl Profile {
    /// Built-in profiles.
    pub fn presets() -> Vec<Profile> {
        vec![
            Profile {
                name: "Mono Bayer".into(),
                output: OutputSize { width: 320, height: 240 },
                color: ColorAdjust { contrast: 20, ..Default::default() },
                quantize: Quantize::Ordered { palette: Palette::mono(), matrix: Bayer::X4, spread: 160 },
            },
            Profile {
                name: "Pocket".into(),
                // Small enough to preview at exactly 2x in the 416x256 viewfinder.
                output: OutputSize { width: 128, height: 112 },
                color: ColorAdjust { contrast: 30, ..Default::default() },
                quantize: Quantize::Ordered { palette: Palette::four_green(), matrix: Bayer::X4, spread: 64 },
            },
            Profile {
                name: "Natural".into(),
                output: OutputSize { width: 640, height: 480 },
                color: ColorAdjust::default(),
                quantize: Quantize::None,
            },
        ]
    }
}
