use std::sync::Arc;

use crate::image::Rgb;
use crate::pattern::{ratio_map, PatternLut, STEPS};
use crate::profile::{Bayer, Dither, Mapping, Palette, Quantize};

/// A [`Quantize`] setting prepared for use (tables precomputed).
pub(crate) enum QuantizeStage {
    Off,
    Nearest {
        lut: Arc<PaletteLut>,
    },
    Ordered {
        lut: Arc<PaletteLut>,
        size: usize,
        bias: Vec<i16>,
    },
    Pattern {
        lut: Arc<PatternLut>,
        size: usize,
        /// Per matrix position, the share (0..=255) above which the second colour of
        /// the pair shows.
        thresholds: Vec<u8>,
        /// Stored ratio -> share, shaped by the amount.
        ratios: [u8; STEPS as usize + 1],
    },
    Diffusion {
        lut: Arc<PaletteLut>,
        taps: &'static [(i8, u8, u8)],
        divisor: i32,
        /// Percent of the error passed on.
        amount: i32,
    },
}

impl QuantizeStage {
    /// Prepares `q`, reusing `previous`'s palette table if the palette is unchanged
    /// (building one costs 64 Ki nearest-colour searches; tweaking the amount or
    /// switching method shouldn't pay that).
    pub fn new(q: &Quantize, previous: Option<&QuantizeStage>) -> Self {
        let lut = || match previous.and_then(QuantizeStage::lut) {
            Some(lut) if lut.colors == q.palette.colors => lut.clone(),
            _ => Arc::new(PaletteLut::new(&q.palette)),
        };
        let amount = i32::from(q.amount.min(100));
        match q.method {
            Dither::Off => Self::Off,
            Dither::Nearest => Self::Nearest { lut: lut() },
            Dither::Ordered(matrix) => {
                let size = matrix.size();
                let n = (size * size) as i32;
                // Pattern strength. Colour mapping keeps the original full-range spread
                // (tuned for mono). Tone mapping spans one step of the dark-to-light
                // ramp, so the pattern blends neighbouring colours instead of smearing
                // across the whole palette.
                let range = match q.mapping {
                    Mapping::Colour => 255,
                    Mapping::Tone => 255 / (q.palette.colors.len() as i32 - 1).max(1),
                };
                let spread = amount * range / 100;
                // Map matrix entries 0..n to offsets centred on zero, scaled by spread.
                let bias = bayer(matrix)
                    .into_iter()
                    .map(|m| (((2 * m as i32 + 1 - n) * spread) / (2 * n)) as i16)
                    .collect();
                Self::Ordered {
                    lut: lut(),
                    size,
                    bias,
                }
            }
            Dither::Diffusion(kernel) => {
                let (taps, divisor) = kernel.taps();
                Self::Diffusion {
                    lut: lut(),
                    taps,
                    divisor: divisor.into(),
                    amount,
                }
            }
            Dither::Pattern(matrix) => {
                let lut = match previous {
                    Some(Self::Pattern { lut, .. }) if lut.colors == q.palette.colors => {
                        lut.clone()
                    }
                    _ => Arc::new(PatternLut::new(&q.palette)),
                };
                let n = (matrix.size() * matrix.size()) as u32;
                let thresholds = bayer(matrix)
                    .into_iter()
                    .map(|m| ((2 * m + 1) * 255 / (2 * n)) as u8)
                    .collect();
                Self::Pattern {
                    lut,
                    size: matrix.size(),
                    thresholds,
                    ratios: ratio_map(q.amount),
                }
            }
        }
    }

    fn lut(&self) -> Option<&Arc<PaletteLut>> {
        match self {
            Self::Off | Self::Pattern { .. } => None,
            Self::Nearest { lut } | Self::Ordered { lut, .. } | Self::Diffusion { lut, .. } => {
                Some(lut)
            }
        }
    }

    /// Whether a band's result depends on the rows above it (error diffusion carries
    /// error downward), so bands need lead-in rows to match a whole-image run.
    pub fn carries_error(&self) -> bool {
        matches!(self, Self::Diffusion { .. })
    }

    /// Quantises `pixels` (whole rows of `width`, starting at image row `first_row`).
    /// `lead_in` holds the rows just above, for error diffusion to run over first so
    /// the band starts with realistic carried-in error; they're overwritten.
    pub fn apply(&self, width: usize, first_row: usize, lead_in: &mut [Rgb], pixels: &mut [Rgb]) {
        match self {
            Self::Off => {}
            Self::Nearest { lut } => {
                for px in pixels {
                    *px = lut.nearest(*px);
                }
            }
            Self::Ordered { lut, size, bias } => {
                // Matrix sizes are powers of two, so wrap with a mask (no division).
                let mask = size - 1;
                for (y, row) in pixels.chunks_exact_mut(width).enumerate() {
                    let bias_row = &bias[((first_row + y) & mask) * size..][..*size];
                    for (x, px) in row.iter_mut().enumerate() {
                        let b = bias_row[x & mask];
                        let biased = px.map(|c| (i16::from(c) + b).clamp(0, 255) as u8);
                        *px = lut.nearest(biased);
                    }
                }
            }
            Self::Pattern {
                lut,
                size,
                thresholds,
                ratios,
            } => {
                let mask = size - 1;
                for (y, row) in pixels.chunks_exact_mut(width).enumerate() {
                    let row_thresholds = &thresholds[((first_row + y) & mask) * size..][..*size];
                    for (x, px) in row.iter_mut().enumerate() {
                        let [a, b, r] = lut.mix(*px);
                        let pick = if ratios[usize::from(r)] > row_thresholds[x & mask] {
                            b
                        } else {
                            a
                        };
                        *px = lut.colors[usize::from(pick)];
                    }
                }
            }
            Self::Diffusion {
                lut,
                taps,
                divisor,
                amount,
            } => {
                let mut diffuser = Diffuser::new(lut, taps, *divisor, *amount, width);
                let lead_rows = lead_in.len() / width;
                let rows = lead_in
                    .chunks_exact_mut(width)
                    .chain(pixels.chunks_exact_mut(width));
                for (y, row) in (first_row - lead_rows..).zip(rows) {
                    diffuser.row(row, y);
                }
            }
        }
    }
}

/// Error diffusion with a serpentine scan (alternate rows run right-to-left, with the
/// kernel mirrored) to avoid directional streaks. Fed one row at a time, top to bottom.
struct Diffuser<'a> {
    lut: &'a PaletteLut,
    taps: &'a [(i8, u8, u8)],
    divisor: i32,
    amount: i32,
    /// Accumulated error for the current row and the next two (kernels reach dy <= 2),
    /// padded so taps past the edges land harmlessly.
    rows: [Vec<[i32; 3]>; 3],
}

impl<'a> Diffuser<'a> {
    /// Kernels reach at most 2 pixels sideways.
    const PAD: usize = 2;

    fn new(
        lut: &'a PaletteLut,
        taps: &'a [(i8, u8, u8)],
        divisor: i32,
        amount: i32,
        width: usize,
    ) -> Self {
        let rows = [(); 3].map(|_| vec![[0i32; 3]; width + 2 * Self::PAD]);
        Self {
            lut,
            taps,
            divisor,
            amount,
            rows,
        }
    }

    /// Quantises image row `y` in place, spreading its error to the rows below.
    fn row(&mut self, row: &mut [Rgb], y: usize) {
        let (w, pad) = (row.len(), Self::PAD);
        let forward = y.is_multiple_of(2);
        for i in 0..w {
            let x = if forward { i } else { w - 1 - i };
            let err_in = self.rows[0][x + pad];
            let wanted: [i32; 3] =
                std::array::from_fn(|c| (i32::from(row[x][c]) + err_in[c]).clamp(0, 255));
            let got = self.lut.nearest(wanted.map(|v| v as u8));
            row[x] = got;
            let err: [i32; 3] =
                std::array::from_fn(|c| (wanted[c] - i32::from(got[c])) * self.amount / 100);
            for &(dx, dy, weight) in self.taps {
                let dx = if forward {
                    isize::from(dx)
                } else {
                    -isize::from(dx)
                };
                let tx = (x + pad).wrapping_add_signed(dx);
                let cell = &mut self.rows[usize::from(dy)][tx];
                for c in 0..3 {
                    cell[c] += err[c] * i32::from(weight) / self.divisor;
                }
            }
        }
        self.rows.rotate_left(1);
        self.rows[2].fill([0; 3]);
    }
}

/// Nearest-palette-colour lookup over a 5:6:5-bit RGB grid (64 Ki entries), so the
/// per-pixel cost is one table read regardless of palette size.
pub(crate) struct PaletteLut {
    colors: Vec<Rgb>,
    index: Vec<u8>,
}

impl PaletteLut {
    fn new(palette: &Palette) -> Self {
        let colors = palette.colors.clone();
        assert!(
            !colors.is_empty(),
            "palette {:?} has no colours",
            palette.name
        );
        assert!(
            colors.len() <= 256,
            "palette {:?} has more than 256 colours",
            palette.name
        );
        let index = (0..=u16::MAX)
            .map(|p| nearest_index(&colors, crate::image::rgb565_to_rgb888(p)) as u8)
            .collect();
        Self { colors, index }
    }

    fn nearest(&self, rgb: Rgb) -> Rgb {
        self.colors[usize::from(self.index[usize::from(crate::image::rgb888_to_rgb565(rgb))])]
    }
}

/// Index of the closest palette colour by squared RGB distance.
fn nearest_index(colors: &[Rgb], [r, g, b]: Rgb) -> usize {
    let dist = |c: &Rgb| {
        let d = |a: u8, b: u8| (i32::from(a) - i32::from(b)).pow(2);
        d(c[0], r) + d(c[1], g) + d(c[2], b)
    };
    (0..colors.len())
        .min_by_key(|&i| dist(&colors[i]))
        .expect("palette checked non-empty")
}

/// Row-major Bayer index matrix of the given size, values 0..size².
fn bayer(matrix: Bayer) -> Vec<u32> {
    let mut m = vec![0u32];
    let mut size = 1;
    while size < matrix.size() {
        let next = size * 2;
        let mut grown = vec![0u32; next * next];
        for y in 0..next {
            for x in 0..next {
                let base = 4 * m[(y % size) * size + x % size];
                // Quadrant offsets 0, 2, 3, 1 (top-left, top-right, bottom-left, bottom-right).
                let quad = [[0, 2], [3, 1]][y / size][x / size];
                grown[y * next + x] = base + quad;
            }
        }
        m = grown;
        size = next;
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::Image;
    use crate::profile::Kernel;

    fn q(method: Dither, palette: Palette, amount: u8) -> Quantize {
        Quantize {
            method,
            palette,
            mapping: Mapping::Colour,
            amount,
        }
    }

    fn run(quantize: &Quantize, img: &mut Image) {
        let w = img.width() as usize;
        QuantizeStage::new(quantize, None).apply(w, 0, &mut [], img.pixels_mut());
    }

    fn white_share(img: &Image) -> f32 {
        img.pixels()
            .iter()
            .filter(|p| **p == [255, 255, 255])
            .count() as f32
            / img.pixels().len() as f32
    }

    #[test]
    fn bayer_matrices_are_permutations() {
        for b in [Bayer::X2, Bayer::X4, Bayer::X8] {
            let mut m = bayer(b);
            m.sort_unstable();
            assert_eq!(m, (0..(b.size() * b.size()) as u32).collect::<Vec<_>>());
        }
        assert_eq!(bayer(Bayer::X2), vec![0, 2, 3, 1]);
    }

    #[test]
    fn ordered_mid_grey_is_half_white() {
        let mut img = Image::from_pixels(8, 8, vec![[128, 128, 128]; 64]);
        run(
            &q(Dither::Ordered(Bayer::X4), Palette::mono(), 100),
            &mut img,
        );
        assert_eq!(white_share(&img), 0.5);
        assert!(img
            .pixels()
            .iter()
            .all(|p| *p == [0, 0, 0] || *p == [255, 255, 255]));
    }

    #[test]
    fn diffusion_preserves_average_brightness() {
        for kernel in [Kernel::FloydSteinberg, Kernel::SierraLite] {
            let mut img = Image::from_pixels(32, 32, vec![[64, 64, 64]; 1024]);
            run(
                &q(Dither::Diffusion(kernel), Palette::mono(), 100),
                &mut img,
            );
            let share = white_share(&img);
            // 64/255 ~ 25% white.
            assert!((0.20..0.30).contains(&share), "{kernel:?}: {share}");
        }
    }

    #[test]
    fn atkinson_loses_some_error_by_design() {
        // Atkinson diffuses only 6/8 of the error, so light greys wash out to white
        // more than Floyd-Steinberg does.
        let grey = vec![[200, 200, 200]; 1024];
        let mut fs = Image::from_pixels(32, 32, grey.clone());
        let mut atk = Image::from_pixels(32, 32, grey);
        run(
            &q(
                Dither::Diffusion(Kernel::FloydSteinberg),
                Palette::mono(),
                100,
            ),
            &mut fs,
        );
        run(
            &q(Dither::Diffusion(Kernel::Atkinson), Palette::mono(), 100),
            &mut atk,
        );
        assert!(white_share(&atk) > white_share(&fs));
    }

    #[test]
    fn zero_amount_diffusion_is_nearest() {
        let src = Image::from_pixels(
            4,
            1,
            vec![
                [10, 10, 10],
                [100, 100, 100],
                [160, 160, 160],
                [250, 250, 250],
            ],
        );
        let (mut a, mut b) = (src.clone(), src);
        run(
            &q(
                Dither::Diffusion(Kernel::FloydSteinberg),
                Palette::mono(),
                0,
            ),
            &mut a,
        );
        run(&q(Dither::Nearest, Palette::mono(), 0), &mut b);
        assert_eq!(a, b);
    }

    #[test]
    fn off_leaves_image_unchanged() {
        let src = Image::from_pixels(2, 1, vec![[1, 2, 3], [200, 100, 50]]);
        let mut img = src.clone();
        run(&q(Dither::Off, Palette::mono(), 50), &mut img);
        assert_eq!(img, src);
    }

    #[test]
    fn nearest_snaps_to_palette() {
        let mut img = Image::from_pixels(1, 1, vec![[200, 30, 220]]);
        run(&q(Dither::Nearest, Palette::rgb_cube(), 0), &mut img);
        assert_eq!(img.pixels()[0], [255, 0, 255]);
    }

    #[test]
    fn palette_table_is_reused_across_method_and_amount_changes() {
        let first = QuantizeStage::new(&q(Dither::Ordered(Bayer::X4), Palette::mono(), 60), None);
        let second = QuantizeStage::new(
            &q(Dither::Diffusion(Kernel::Atkinson), Palette::mono(), 30),
            Some(&first),
        );
        assert!(Arc::ptr_eq(first.lut().unwrap(), second.lut().unwrap()));
        let third = QuantizeStage::new(&q(Dither::Nearest, Palette::grey4(), 30), Some(&second));
        assert!(!Arc::ptr_eq(second.lut().unwrap(), third.lut().unwrap()));
    }
}
