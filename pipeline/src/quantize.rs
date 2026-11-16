use std::sync::Arc;

use crate::image::{Image, Rgb};
use crate::profile::{Bayer, Palette, Quantize};

/// A [`Quantize`] setting prepared for use (threshold tables precomputed).
pub(crate) enum QuantizeStage {
    None,
    Nearest { lut: Arc<PaletteLut> },
    Ordered { lut: Arc<PaletteLut>, size: usize, bias: Vec<i16> },
}

impl QuantizeStage {
    /// Prepares `q`, reusing `previous`'s palette table if the palette is unchanged
    /// (building one costs 64 Ki nearest-colour searches; tweaking dither strength
    /// shouldn't pay that).
    pub fn new(q: &Quantize, previous: Option<&QuantizeStage>) -> Self {
        let reuse = |palette: &Palette| match previous {
            Some(Self::Nearest { lut } | Self::Ordered { lut, .. }) if lut.colors == palette.colors => lut.clone(),
            _ => Arc::new(PaletteLut::new(palette)),
        };
        match q {
            Quantize::None => Self::None,
            Quantize::Nearest { palette } => Self::Nearest { lut: reuse(palette) },
            Quantize::Ordered { palette, matrix, spread } => {
                let size = matrix.size();
                let n = (size * size) as i32;
                // Map matrix entries 0..n to offsets centred on zero, scaled by spread.
                let bias = bayer(*matrix)
                    .into_iter()
                    .map(|m| (((2 * m as i32 + 1 - n) * i32::from(*spread)) / (2 * n)) as i16)
                    .collect();
                Self::Ordered { lut: reuse(palette), size, bias }
            }
        }
    }

    pub fn apply(&self, image: &mut Image) {
        match self {
            Self::None => {}
            Self::Nearest { lut } => {
                for px in image.pixels_mut() {
                    *px = lut.nearest(*px);
                }
            }
            Self::Ordered { lut, size, bias } => {
                // Matrix sizes are powers of two, so wrap with a mask (no division).
                let mask = size - 1;
                let w = image.width() as usize;
                for (y, row) in image.pixels_mut().chunks_exact_mut(w).enumerate() {
                    let bias_row = &bias[(y & mask) * size..][..*size];
                    for (x, px) in row.iter_mut().enumerate() {
                        let b = bias_row[x & mask];
                        let biased = px.map(|c| (i16::from(c) + b).clamp(0, 255) as u8);
                        *px = lut.nearest(biased);
                    }
                }
            }
        }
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
        assert!(!colors.is_empty(), "palette {:?} has no colours", palette.name);
        assert!(colors.len() <= 256, "palette {:?} has more than 256 colours", palette.name);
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
    (0..colors.len()).min_by_key(|&i| dist(&colors[i])).expect("palette checked non-empty")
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
    fn mid_grey_dithers_to_half_white() {
        let stage = QuantizeStage::new(&Quantize::Ordered {
            palette: Palette::mono(),
            matrix: Bayer::X4,
            spread: 255,
        }, None);
        let mut img = Image::from_pixels(8, 8, vec![[128, 128, 128]; 64]);
        stage.apply(&mut img);
        let white = img.pixels().iter().filter(|p| **p == [255, 255, 255]).count();
        assert_eq!(white, 32, "expected 50% white");
        assert!(img.pixels().iter().all(|p| *p == [0, 0, 0] || *p == [255, 255, 255]));
    }

    #[test]
    fn nearest_snaps_to_palette() {
        let stage = QuantizeStage::new(&Quantize::Nearest { palette: Palette::rgb_cube() }, None);
        let mut img = Image::from_pixels(1, 1, vec![[200, 30, 220]]);
        stage.apply(&mut img);
        assert_eq!(img.pixels()[0], [255, 0, 255]);
    }

    #[test]
    fn palette_table_is_reused_when_only_spread_changes() {
        let q = |spread| Quantize::Ordered { palette: Palette::mono(), matrix: Bayer::X4, spread };
        let first = QuantizeStage::new(&q(100), None);
        let second = QuantizeStage::new(&q(50), Some(&first));
        let lut = |s: &QuantizeStage| match s {
            QuantizeStage::Ordered { lut, .. } => lut.clone(),
            _ => unreachable!(),
        };
        assert!(Arc::ptr_eq(&lut(&first), &lut(&second)));
    }
}
