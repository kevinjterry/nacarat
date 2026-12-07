//! Tone mapping (gradient map): replaces each pixel with the colour at its brightness
//! on a dark-to-light ramp through the palette. Runs before quantisation, which then
//! snaps (and dithers) between neighbouring ramp colours, so every palette colour
//! gets used no matter how far it is from the photo's own colours.

use crate::image::Rgb;
use crate::profile::Palette;

pub(crate) struct ToneStage {
    /// Ramp colour for each brightness 0..=255.
    ramp: Box<[Rgb; 256]>,
}

impl ToneStage {
    pub fn new(palette: &Palette) -> Self {
        let mut sorted = palette.colors.clone();
        sorted.sort_by_key(|&c| luma(c));
        let last = sorted.len().saturating_sub(1);
        let ramp = Box::new(std::array::from_fn(|l| {
            if last == 0 {
                return sorted.first().copied().unwrap_or([0; 3]);
            }
            // Position along the ramp in 1/255ths of a step between colours.
            let pos = l * last;
            let (i, frac) = (pos / 255, (pos % 255) as i32);
            let (a, b) = (sorted[i], sorted[(i + 1).min(last)]);
            std::array::from_fn(|c| {
                (i32::from(a[c]) + (i32::from(b[c]) - i32::from(a[c])) * frac / 255) as u8
            })
        }));
        Self { ramp }
    }

    pub fn apply(&self, pixels: &mut [Rgb]) {
        for px in pixels {
            *px = self.ramp[usize::from(luma(*px))];
        }
    }
}

/// Perceived brightness, 0..=255 (Rec. 601 weights).
pub(crate) fn luma([r, g, b]: Rgb) -> u8 {
    ((77 * u32::from(r) + 150 * u32::from(g) + 29 * u32::from(b)) >> 8) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ramp_runs_dark_to_light_through_every_colour() {
        // Deliberately unsorted.
        let palette = Palette {
            name: "t".into(),
            colors: vec![[255, 255, 255], [0, 0, 0], [200, 0, 0]],
        };
        let tone = ToneStage::new(&palette);
        assert_eq!(tone.ramp[0], [0, 0, 0]);
        assert_eq!(tone.ramp[255], [255, 255, 255]);
        // Middle of a 3-colour ramp is (within rounding) the middle colour.
        let close = |a: Rgb, b: Rgb| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 2);
        assert!(close(tone.ramp[128], [200, 0, 0]), "{:?}", tone.ramp[128]);
    }
}
