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

/// Reduction to a limited palette. All three parts are always present so a UI can
/// switch method without losing the palette or amount.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quantize {
    pub method: Dither,
    pub palette: Palette,
    /// Effect strength, 0..=100. Ordered: pattern amplitude. Error diffusion: share of
    /// the error passed on. Ignored by `Off` and `Nearest`.
    pub amount: u8,
}

/// How pixels are mapped onto the palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dither {
    /// Full colour; palette unused.
    Off,
    /// Snap to the nearest palette colour (posterise), no dithering.
    Nearest,
    /// Ordered (Bayer matrix) dithering: a regular crosshatch pattern.
    Ordered(Bayer),
    /// Error diffusion: organic, grain-like texture.
    Diffusion(Kernel),
}

impl Dither {
    /// All methods, in UI order.
    pub const ALL: [Dither; 8] = [
        Dither::Off,
        Dither::Nearest,
        Dither::Ordered(Bayer::X2),
        Dither::Ordered(Bayer::X4),
        Dither::Ordered(Bayer::X8),
        Dither::Diffusion(Kernel::FloydSteinberg),
        Dither::Diffusion(Kernel::Atkinson),
        Dither::Diffusion(Kernel::SierraLite),
    ];

    /// Short display name.
    pub fn label(self) -> &'static str {
        match self {
            Dither::Off => "Off",
            Dither::Nearest => "Nearest",
            Dither::Ordered(Bayer::X2) => "Bayer2",
            Dither::Ordered(Bayer::X4) => "Bayer4",
            Dither::Ordered(Bayer::X8) => "Bayer8",
            Dither::Diffusion(Kernel::FloydSteinberg) => "Floyd",
            Dither::Diffusion(Kernel::Atkinson) => "Atkinson",
            Dither::Diffusion(Kernel::SierraLite) => "Sierra",
        }
    }
}

/// Error-diffusion kernel: where a pixel's quantisation error is pushed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kernel {
    /// Classic, smooth; error spread to 4 neighbours.
    FloydSteinberg,
    /// Only 3/4 of the error is diffused: higher contrast, blown highlights/shadows.
    Atkinson,
    /// Cheap 3-tap approximation; slightly coarser.
    SierraLite,
}

impl Kernel {
    /// (dx, dy, weight) taps and the divisor the weights are over.
    pub fn taps(self) -> (&'static [(i8, u8, u8)], u8) {
        match self {
            Kernel::FloydSteinberg => (&[(1, 0, 7), (-1, 1, 3), (0, 1, 5), (1, 1, 1)], 16),
            Kernel::Atkinson => (&[(1, 0, 1), (2, 0, 1), (-1, 1, 1), (0, 1, 1), (1, 1, 1), (0, 2, 1)], 8),
            Kernel::SierraLite => (&[(1, 0, 2), (-1, 1, 1), (0, 1, 1)], 4),
        }
    }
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
    fn new(name: &str, colors: &[Rgb]) -> Self {
        Self { name: name.into(), colors: colors.to_vec() }
    }

    pub fn mono() -> Self {
        Self::new("Mono", &[[0, 0, 0], [255, 255, 255]])
    }

    /// Four evenly spaced greys.
    pub fn grey4() -> Self {
        Self::new("Grey4", &[[0, 0, 0], [85, 85, 85], [170, 170, 170], [255, 255, 255]])
    }

    /// Four shades of green, like an early handheld LCD.
    pub fn four_green() -> Self {
        Self::new("Green4", &[[15, 56, 15], [48, 98, 48], [139, 172, 15], [155, 188, 15]])
    }

    /// Warm brown-to-cream ramp.
    pub fn sepia4() -> Self {
        Self::new("Sepia4", &[[38, 22, 12], [112, 72, 44], [190, 146, 98], [244, 226, 196]])
    }

    /// Black, cyan, magenta, white: a loud early-PC look.
    pub fn cyan_magenta() -> Self {
        Self::new("CMW", &[[0, 0, 0], [85, 255, 255], [255, 85, 255], [255, 255, 255]])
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
        Self { name: "RGB8".into(), colors }
    }

    /// All built-in palettes, in UI order.
    pub fn builtins() -> Vec<Palette> {
        vec![
            Self::mono(),
            Self::grey4(),
            Self::four_green(),
            Self::sepia4(),
            Self::cyan_magenta(),
            Self::rgb_cube(),
        ]
    }
}

impl Profile {
    /// Built-in profiles.
    pub fn presets() -> Vec<Profile> {
        let quantize = |method, palette, amount| Quantize { method, palette, amount };
        vec![
            Profile {
                name: "Mono Bayer".into(),
                output: OutputSize { width: 320, height: 240 },
                color: ColorAdjust { contrast: 20, ..Default::default() },
                quantize: quantize(Dither::Ordered(Bayer::X4), Palette::mono(), 63),
            },
            Profile {
                name: "Atkinson".into(),
                output: OutputSize { width: 320, height: 240 },
                color: ColorAdjust { contrast: 10, ..Default::default() },
                quantize: quantize(Dither::Diffusion(Kernel::Atkinson), Palette::mono(), 100),
            },
            Profile {
                name: "Sepia".into(),
                output: OutputSize { width: 320, height: 240 },
                color: ColorAdjust { contrast: 15, ..Default::default() },
                quantize: quantize(Dither::Diffusion(Kernel::FloydSteinberg), Palette::sepia4(), 80),
            },
            Profile {
                name: "Pocket".into(),
                // Small enough to preview at exactly 2x in the 416x256 viewfinder.
                output: OutputSize { width: 128, height: 112 },
                color: ColorAdjust { contrast: 30, ..Default::default() },
                quantize: quantize(Dither::Ordered(Bayer::X4), Palette::four_green(), 25),
            },
            Profile {
                name: "Natural".into(),
                output: OutputSize { width: 640, height: 480 },
                color: ColorAdjust::default(),
                quantize: quantize(Dither::Off, Palette::rgb_cube(), 50),
            },
        ]
    }
}
