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
    /// How pixels are matched to palette colours. Ignored by `Off`.
    pub mapping: Mapping,
    /// Effect strength, 0..=100. Ordered: pattern amplitude. Error diffusion: share of
    /// the error passed on. Ignored by `Off` and `Nearest`.
    pub amount: u8,
}

/// How pixel colours are matched to palette colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mapping {
    /// The palette colour closest to the pixel's own colour. Faithful, but palette
    /// colours unlike anything in the photo go unused.
    Colour,
    /// By brightness only: the palette is sorted dark to light and spread across the
    /// photo's tones (a gradient map), so every colour is used.
    Tone,
}

impl Mapping {
    /// All mappings, in UI order.
    pub const ALL: [Mapping; 2] = [Mapping::Colour, Mapping::Tone];

    pub fn label(self) -> &'static str {
        match self {
            Mapping::Colour => "Colour",
            Mapping::Tone => "Tone",
        }
    }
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
    /// Two-colour pattern dithering: flat colour areas with clean patterns only where
    /// colours meet (the pixel-art look).
    Pattern(Bayer),
}

impl Dither {
    /// All methods, in UI order.
    pub const ALL: [Dither; 10] = [
        Dither::Off,
        Dither::Nearest,
        Dither::Pattern(Bayer::X2),
        Dither::Pattern(Bayer::X4),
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
            Dither::Pattern(Bayer::X2) => "Pattern2",
            Dither::Pattern(Bayer::X4) => "Pattern4",
            Dither::Pattern(Bayer::X8) => "Pattern8",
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
            Kernel::Atkinson => (
                &[
                    (1, 0, 1),
                    (2, 0, 1),
                    (-1, 1, 1),
                    (0, 1, 1),
                    (1, 1, 1),
                    (0, 2, 1),
                ],
                8,
            ),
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

/// Built-in palettes, in UI order: (name, colours).
const BUILTINS: &[(&str, &[Rgb])] = &[
    ("Mono", &[[0, 0, 0], [255, 255, 255]]),
    // Four evenly spaced greys.
    (
        "Grey4",
        &[[0, 0, 0], [85, 85, 85], [170, 170, 170], [255, 255, 255]],
    ),
    // Four shades of green, like an early handheld LCD.
    (
        "Green4",
        &[[15, 56, 15], [48, 98, 48], [139, 172, 15], [155, 188, 15]],
    ),
    // Warm brown-to-cream ramp.
    (
        "Sepia4",
        &[[38, 22, 12], [112, 72, 44], [190, 146, 98], [244, 226, 196]],
    ),
    // Black, cyan, magenta, white: a loud early-PC look.
    (
        "CMW",
        &[[0, 0, 0], [85, 255, 255], [255, 85, 255], [255, 255, 255]],
    ),
    // Every corner of the RGB cube: black, primaries, secondaries, white.
    (
        "RGB8",
        &[
            [0, 0, 0],
            [0, 0, 255],
            [0, 255, 0],
            [0, 255, 255],
            [255, 0, 0],
            [255, 0, 255],
            [255, 255, 0],
            [255, 255, 255],
        ],
    ),
    // Manga page: ink, screentone grey, off-white paper. Best with Bayer (reads as tone dots).
    ("Ink", &[[20, 18, 24], [120, 118, 124], [242, 238, 226]]),
    // Two-ink print: fluoro pink and blue on cream, navy where they overlap.
    (
        "Riso",
        &[[30, 28, 60], [0, 120, 191], [255, 72, 140], [245, 238, 220]],
    ),
    // Night-city synthwave: deep purple, violet, hot pink, cyan, warm white.
    (
        "Neon",
        &[
            [20, 12, 40],
            [120, 40, 140],
            [255, 60, 160],
            [60, 230, 230],
            [255, 240, 200],
        ],
    ),
    // The project's namesake orange-red, with a dark plum and cream.
    (
        "Nacarat",
        &[[24, 10, 16], [140, 30, 40], [255, 108, 82], [255, 230, 196]],
    ),
    // General pixel-art set: greys, warm and cool ramps, skin, greens.
    (
        "Pixel16",
        &[
            [16, 14, 22],
            [62, 58, 78],
            [128, 124, 140],
            [222, 220, 226],
            [96, 40, 48],
            [196, 52, 52],
            [244, 140, 64],
            [252, 220, 96],
            [124, 76, 44],
            [228, 176, 140],
            [40, 92, 56],
            [104, 176, 72],
            [36, 52, 112],
            [64, 120, 208],
            [120, 208, 232],
            [255, 255, 248],
        ],
    ),
    // Dusk: cool and warm ramps sharing a plum shadow and a cream highlight, so
    // pattern dithering keeps warm subjects warm on cool backgrounds.
    (
        "Dusk",
        &[
            [54, 45, 58],    // plum
            [57, 78, 91],    // slate
            [95, 129, 132],  // teal
            [159, 182, 169], // sage
            [237, 223, 189], // cream
            [235, 186, 103], // yellow
            [193, 114, 74],  // orange
            [139, 62, 61],   // rust
        ],
    ),
];

impl Palette {
    /// Number of built-in palettes.
    pub const BUILTIN_COUNT: usize = BUILTINS.len();

    /// Built-in palette by name. Panics on an unknown name (built-ins are fixed).
    pub fn builtin(name: &str) -> Self {
        let (name, colors) = BUILTINS
            .iter()
            .find(|(n, _)| *n == name)
            .expect("unknown built-in palette");
        Self {
            name: (*name).into(),
            colors: colors.to_vec(),
        }
    }

    /// All built-in palettes, in UI order.
    pub fn builtins() -> Vec<Palette> {
        BUILTINS
            .iter()
            .map(|(n, c)| Self {
                name: (*n).into(),
                colors: c.to_vec(),
            })
            .collect()
    }

    pub fn mono() -> Self {
        Self::builtin("Mono")
    }

    pub fn grey4() -> Self {
        Self::builtin("Grey4")
    }

    pub fn four_green() -> Self {
        Self::builtin("Green4")
    }

    pub fn sepia4() -> Self {
        Self::builtin("Sepia4")
    }

    pub fn rgb_cube() -> Self {
        Self::builtin("RGB8")
    }
}

impl OutputSize {
    /// Sizes the resolution control steps through. All 4:3 (the camera's shape), and
    /// small on purpose: the look comes from visible pixels. Each previews at about
    /// 320x240 on screen (3x, 2x, 1x), so only the pixel size changes.
    pub const CHOICES: [OutputSize; 3] = [
        OutputSize {
            width: 108,
            height: 81,
        },
        OutputSize {
            width: 160,
            height: 120,
        },
        OutputSize {
            width: 320,
            height: 240,
        },
    ];

    /// Approximate width of saved photos (see [`save_scale`](Self::save_scale)).
    pub const SAVE_WIDTH: u32 = 960;

    /// Whole-number factor photos are enlarged by when saved, with hard pixel edges,
    /// so they come out about [`SAVE_WIDTH`](Self::SAVE_WIDTH) wide and viewers can't
    /// blur the pixels.
    pub fn save_scale(self) -> u32 {
        ((Self::SAVE_WIDTH + self.width / 2) / self.width.max(1)).max(1)
    }

    /// The next larger choice, wrapping to the smallest after the largest.
    pub fn next(self) -> OutputSize {
        let pixels = |s: &OutputSize| s.width * s.height;
        Self::CHOICES
            .iter()
            .copied()
            .find(|c| pixels(c) > pixels(&self))
            .unwrap_or(Self::CHOICES[0])
    }
}

impl Profile {
    /// Built-in profiles.
    pub fn presets() -> Vec<Profile> {
        let quantize = |method, palette, amount| Quantize {
            method,
            palette,
            mapping: Mapping::Colour,
            amount,
        };
        vec![
            Profile {
                name: "Mono Bayer".into(),
                output: OutputSize {
                    width: 320,
                    height: 240,
                },
                color: ColorAdjust {
                    contrast: 20,
                    ..Default::default()
                },
                quantize: quantize(Dither::Ordered(Bayer::X4), Palette::mono(), 63),
            },
            Profile {
                name: "Atkinson".into(),
                output: OutputSize {
                    width: 320,
                    height: 240,
                },
                color: ColorAdjust {
                    contrast: 10,
                    ..Default::default()
                },
                quantize: quantize(Dither::Diffusion(Kernel::Atkinson), Palette::mono(), 100),
            },
            Profile {
                name: "Sepia".into(),
                output: OutputSize {
                    width: 320,
                    height: 240,
                },
                color: ColorAdjust {
                    contrast: 15,
                    ..Default::default()
                },
                quantize: quantize(
                    Dither::Diffusion(Kernel::FloydSteinberg),
                    Palette::sepia4(),
                    80,
                ),
            },
            Profile {
                name: "Pocket".into(),
                output: OutputSize {
                    width: 108,
                    height: 81,
                },
                color: ColorAdjust {
                    contrast: 30,
                    ..Default::default()
                },
                quantize: quantize(Dither::Ordered(Bayer::X4), Palette::four_green(), 25),
            },
            Profile {
                name: "Dusk".into(),
                output: OutputSize {
                    width: 108,
                    height: 81,
                },
                color: ColorAdjust {
                    contrast: 30,
                    ..Default::default()
                },
                quantize: quantize(Dither::Pattern(Bayer::X4), Palette::builtin("Dusk"), 70),
            },
            Profile {
                name: "Natural".into(),
                output: OutputSize {
                    width: 320,
                    height: 240,
                },
                color: ColorAdjust::default(),
                quantize: quantize(Dither::Off, Palette::rgb_cube(), 50),
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_size_cycles_through_choices() {
        let mut size = OutputSize {
            width: 64,
            height: 48,
        }; // off-list, smaller than all
        let mut seen = Vec::new();
        for _ in 0..OutputSize::CHOICES.len() {
            size = size.next();
            seen.push(size);
        }
        assert_eq!(seen, OutputSize::CHOICES);
        assert_eq!(
            size.next(),
            OutputSize::CHOICES[0],
            "wraps after the largest"
        );
    }

    #[test]
    fn saved_photos_are_about_960_wide() {
        let saved: Vec<_> = OutputSize::CHOICES
            .iter()
            .map(|s| (s.width * s.save_scale(), s.height * s.save_scale()))
            .collect();
        assert_eq!(saved, vec![(972, 729), (960, 720), (960, 720)]);
        assert_eq!(
            OutputSize {
                width: 2000,
                height: 1500
            }
            .save_scale(),
            1
        );
    }

    #[test]
    fn presets_use_listed_sizes() {
        for p in Profile::presets() {
            assert!(OutputSize::CHOICES.contains(&p.output), "{}", p.name);
        }
    }

    #[test]
    fn builtin_palettes_fit_indexed_png() {
        for p in Palette::builtins() {
            assert!((2..=256).contains(&p.colors.len()), "{}", p.name);
        }
    }
}
