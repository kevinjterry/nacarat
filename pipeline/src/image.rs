/// An 8-bit-per-channel RGB pixel.
pub type Rgb = [u8; 3];

/// A working image: row-major RGB888.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    width: u32,
    height: u32,
    pixels: Vec<Rgb>,
}

impl Image {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![[0; 3]; width as usize * height as usize],
        }
    }

    pub fn from_pixels(width: u32, height: u32, pixels: Vec<Rgb>) -> Self {
        assert_eq!(
            pixels.len(),
            width as usize * height as usize,
            "pixel count != width * height"
        );
        Self {
            width,
            height,
            pixels,
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn pixels(&self) -> &[Rgb] {
        &self.pixels
    }

    pub fn pixels_mut(&mut self) -> &mut [Rgb] {
        &mut self.pixels
    }

    /// Overwrites this image from packed RGB565 (native-endian `u16`s) of the same size.
    pub fn load_rgb565(&mut self, src: &[u16]) {
        assert_eq!(src.len(), self.pixels.len(), "source size mismatch");
        for (dst, &p) in self.pixels.iter_mut().zip(src) {
            *dst = rgb565_to_rgb888(p);
        }
    }
}

/// Expands packed RGB565 to RGB888, replicating high bits so white stays 255.
pub fn rgb565_to_rgb888(p: u16) -> Rgb {
    let r = (p >> 11) as u8 & 0x1F;
    let g = (p >> 5) as u8 & 0x3F;
    let b = p as u8 & 0x1F;
    [
        (r << 3) | (r >> 2),
        (g << 2) | (g >> 4),
        (b << 3) | (b >> 2),
    ]
}

/// Packs RGB888 to RGB565 (truncating).
pub fn rgb888_to_rgb565([r, g, b]: Rgb) -> u16 {
    (u16::from(r) & 0xF8) << 8 | (u16::from(g) & 0xFC) << 3 | u16::from(b) >> 3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb565_round_trip_extremes() {
        assert_eq!(rgb565_to_rgb888(0xFFFF), [255, 255, 255]);
        assert_eq!(rgb565_to_rgb888(0x0000), [0, 0, 0]);
        assert_eq!(rgb888_to_rgb565([255, 0, 0]), 0xF800);
        for p in [0x0000, 0xF800, 0x07E0, 0x001F, 0xFFFF, 0x1234] {
            assert_eq!(rgb888_to_rgb565(rgb565_to_rgb888(p)), p);
        }
    }
}
