#[cfg(test)]
use crate::image::Image;
use crate::image::Rgb;
use crate::profile::ColorAdjust;

/// Brightness/contrast as a per-channel lookup table, saturation as a per-pixel mix
/// with luma. Built once per [`ColorAdjust`].
pub(crate) struct ColorStage {
    lut: [u8; 256],
    /// Saturation multiplier in percent (100 = unchanged).
    saturation: i32,
    identity: bool,
}

impl ColorStage {
    pub fn new(adjust: &ColorAdjust) -> Self {
        // Brightness: up to +/-64 levels. Contrast: 0x..2x around mid-grey.
        let offset = i32::from(adjust.brightness) * 64 / 100;
        let contrast = 100 + i32::from(adjust.contrast);
        let mut lut = [0u8; 256];
        for (v, out) in lut.iter_mut().enumerate() {
            let x = (v as i32 - 128) * contrast / 100 + 128 + offset;
            *out = x.clamp(0, 255) as u8;
        }
        Self {
            lut,
            saturation: 100 + i32::from(adjust.saturation),
            identity: *adjust == ColorAdjust::default(),
        }
    }

    pub fn apply(&self, pixels: &mut [Rgb]) {
        if self.identity {
            return;
        }
        let s = self.saturation;
        for px in pixels {
            let [r, g, b] = px.map(|c| i32::from(self.lut[usize::from(c)]));
            if s == 100 {
                *px = [r as u8, g as u8, b as u8];
                continue;
            }
            // Rec. 601 luma, then push each channel away from (or toward) it.
            let luma = (77 * r + 150 * g + 29 * b) >> 8;
            *px = [r, g, b].map(|c| (luma + (c - luma) * s / 100).clamp(0, 255) as u8);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(adjust: ColorAdjust, px: [u8; 3]) -> [u8; 3] {
        let mut img = Image::from_pixels(1, 1, vec![px]);
        ColorStage::new(&adjust).apply(img.pixels_mut());
        img.pixels()[0]
    }

    #[test]
    fn zero_adjustment_is_identity() {
        assert_eq!(run(ColorAdjust::default(), [12, 200, 77]), [12, 200, 77]);
    }

    #[test]
    fn brightness_shifts_and_clamps() {
        let up = ColorAdjust {
            brightness: 100,
            ..Default::default()
        };
        assert_eq!(run(up, [100, 100, 100]), [164, 164, 164]);
        assert_eq!(run(up, [250, 250, 250]), [255, 255, 255]);
    }

    #[test]
    fn full_desaturation_gives_grey() {
        let grey = ColorAdjust {
            saturation: -100,
            ..Default::default()
        };
        let [r, g, b] = run(grey, [255, 0, 0]);
        assert!(r == g && g == b, "expected grey, got {r},{g},{b}");
    }

    #[test]
    fn min_contrast_flattens_to_mid_grey() {
        let flat = ColorAdjust {
            contrast: -100,
            ..Default::default()
        };
        assert_eq!(run(flat, [0, 128, 255]), [128, 128, 128]);
    }
}
