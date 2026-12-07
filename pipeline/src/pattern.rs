//! Two-colour pattern dithering, the pixel-art look: flat areas of palette colour,
//! with clean checkerboard-style patterns only where one colour blends into another.
//!
//! For every colour, a lookup table stores the palette pair and mix ratio that best
//! reproduce it (after T. Yliluoma's "arbitrary-palette positional dithering"). Mixing
//! far-apart colours is penalised, so patterns stay between neighbouring colours and
//! hues don't bleed (a warm subject stays warm on a cool background). At each pixel a
//! Bayer threshold then decides which of the two colours to show.

use crate::image::{rgb565_to_rgb888, rgb888_to_rgb565, Rgb};
use crate::profile::Palette;

/// Mix ratios are stored in steps of 1/`STEPS`.
pub(crate) const STEPS: u8 = 16;
/// Candidate pairs are drawn from this many palette colours nearest each colour.
const NEAREST: usize = 5;
/// How strongly mixing far-apart colours is discouraged (Yliluoma's 0.1).
const PAIR_PENALTY: f32 = 0.1;

/// Best palette pair and ratio for every RGB565 colour.
pub(crate) struct PatternLut {
    pub colors: Vec<Rgb>,
    /// Per RGB565 value: [first colour, second colour, share of the second in
    /// 0..=STEPS].
    mixes: Vec<[u8; 3]>,
}

impl PatternLut {
    pub fn new(palette: &Palette) -> Self {
        let colors = palette.colors.clone();
        assert!(
            !colors.is_empty() && colors.len() <= 256,
            "palette {:?}: 1..=256 colours",
            palette.name
        );
        let pal: Vec<[f32; 3]> = colors.iter().map(|&c| c.map(f32::from)).collect();
        let mut near: Vec<(f32, usize)> = Vec::with_capacity(pal.len());
        let mixes = (0..=u16::MAX)
            .map(|p| {
                let p = rgb565_to_rgb888(p).map(f32::from);
                near.clear();
                near.extend(pal.iter().enumerate().map(|(i, &c)| (distance(p, c), i)));
                let k = NEAREST.min(near.len());
                near.select_nth_unstable_by(k - 1, |a, b| a.0.total_cmp(&b.0));
                let candidates = &near[..k];
                // Start from the nearest single colour, then try every pair.
                let &(mut best_err, nearest) = candidates
                    .iter()
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .unwrap();
                let mut best = [nearest as u8, nearest as u8, 0];
                for (i, &(_, a)) in candidates.iter().enumerate() {
                    for &(_, b) in &candidates[i + 1..] {
                        let (a, b) = (a.min(b), a.max(b)); // canonical order
                        if let Some((err, ratio)) = best_mix(p, pal[a], pal[b]) {
                            if err < best_err {
                                best_err = err;
                                best = [a as u8, b as u8, ratio];
                            }
                        }
                    }
                }
                best
            })
            .collect();
        Self { colors, mixes }
    }

    /// The palette pair and the second colour's share (0..=STEPS) for `rgb`.
    #[inline]
    pub fn mix(&self, rgb: Rgb) -> [u8; 3] {
        self.mixes[usize::from(rgb888_to_rgb565(rgb))]
    }
}

/// Best ratio for mixing `a` and `b` to make `p`: (error including the pair penalty,
/// share of `b` in 0..=STEPS). None if `a` and `b` are the same colour.
fn best_mix(p: [f32; 3], a: [f32; 3], b: [f32; 3]) -> Option<(f32, u8)> {
    let d = sub(b, a);
    let span = dot(d, d);
    if span == 0.0 {
        return None;
    }
    let penalty = span * PAIR_PENALTY;
    // error(t) = |p - a - t d|^2 + penalty (|t - 1/2| + 1/2) is convex in t, so the
    // best step is next to the continuous minimum.
    let along = dot(sub(p, a), d);
    let t = if (along - penalty / 2.0) / span > 0.5 {
        (along - penalty / 2.0) / span
    } else if (along + penalty / 2.0) / span < 0.5 {
        (along + penalty / 2.0) / span
    } else {
        0.5
    };
    let steps = f32::from(STEPS);
    let t = (t * steps).clamp(0.0, steps);
    let error = |s: f32| {
        let t = s / steps;
        let mix = [0, 1, 2].map(|c| a[c] + t * d[c]);
        distance(p, mix) + penalty * ((t - 0.5).abs() + 0.5)
    };
    let (lo, hi) = (t.floor(), t.ceil());
    let (el, eh) = (error(lo), error(hi));
    Some(if el <= eh {
        (el, lo as u8)
    } else {
        (eh, hi as u8)
    })
}

/// Perceptual colour difference: channel differences weighted like the eye's
/// sensitivity, plus extra weight on brightness differences.
fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = sub(a, b);
    dot(d, d)
}

/// The quadratic form behind [`distance`]: 0.75 x weighted RGB + luma^2.
fn dot(x: [f32; 3], y: [f32; 3]) -> f32 {
    const W: [f32; 3] = [0.299, 0.587, 0.114];
    let lx = W[0] * x[0] + W[1] * x[1] + W[2] * x[2];
    let ly = W[0] * y[0] + W[1] * y[1] + W[2] * y[2];
    0.75 * (W[0] * x[0] * y[0] + W[1] * x[1] * y[1] + W[2] * x[2] * y[2]) + lx * ly
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Maps a stored ratio (0..=STEPS) to a 0..=255 share, given the profile's amount.
/// Lower amounts widen a dead zone at each end, so near-pure colours snap to flat
/// colour and only real transitions get a pattern (0 = no patterns at all).
pub(crate) fn ratio_map(amount: u8) -> [u8; STEPS as usize + 1] {
    let dead = f32::from(100 - amount.min(100)) / 200.0; // 0..=0.5 at each end
    std::array::from_fn(|s| {
        let t = s as f32 / f32::from(STEPS);
        let span = 1.0 - 2.0 * dead;
        let t = if span <= 0.0 {
            if t < 0.5 {
                0.0
            } else {
                1.0
            }
        } else {
            ((t - dead) / span).clamp(0.0, 1.0)
        };
        (t * 255.0).round() as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bw() -> Palette {
        Palette {
            name: "bw".into(),
            colors: vec![[0, 0, 0], [255, 255, 255]],
        }
    }

    #[test]
    fn palette_colours_map_to_themselves() {
        let palette = Palette::builtin("Dusk");
        let lut = PatternLut::new(&palette);
        for (i, &c) in palette.colors.iter().enumerate() {
            let [a, b, r] = lut.mix(c);
            let shown = if r == 0 {
                a
            } else if r == STEPS {
                b
            } else {
                panic!("{c:?} mixed: {a} {b} {r}")
            };
            // 565 rounding can land on a near-identical colour; it must still be this one.
            assert_eq!(shown as usize, i, "{c:?}");
        }
    }

    #[test]
    fn mid_grey_is_an_even_black_white_mix() {
        let lut = PatternLut::new(&bw());
        let [a, b, r] = lut.mix([128, 128, 128]);
        assert_eq!((a, b), (0, 1));
        assert!((7..=9).contains(&r), "{r}");
    }

    #[test]
    fn hues_stay_apart() {
        // A warm orange on the Dusk palette must mix only warm colours (or cream/plum),
        // never the cool ramp.
        let palette = Palette::builtin("Dusk");
        let lut = PatternLut::new(&palette);
        let cool = [1, 2, 3]; // slate, teal, sage
        for orange in [[220, 140, 70], [200, 110, 60], [235, 175, 95]] {
            let [a, b, r] = lut.mix(orange);
            let used: Vec<u8> = [(a, r < STEPS), (b, r > 0)]
                .iter()
                .filter(|u| u.1)
                .map(|u| u.0)
                .collect();
            assert!(
                used.iter().all(|i| !cool.contains(i)),
                "{orange:?} -> {a} {b} {r}"
            );
        }
    }

    #[test]
    fn amount_widens_flat_areas() {
        assert_eq!(
            ratio_map(100),
            std::array::from_fn(|s| (s as f32 * 255.0 / 16.0).round() as u8)
        );
        let half = ratio_map(50);
        assert_eq!(
            (half[0], half[4], half[8], half[12], half[16]),
            (0, 0, 128, 255, 255)
        );
        assert!(ratio_map(0).iter().all(|&v| v == 0 || v == 255));
    }
}
