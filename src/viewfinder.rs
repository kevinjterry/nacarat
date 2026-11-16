//! Live preview of the active profile.
//!
//! camera frame -> PPA (crop to the profile's aspect + scale to preview size)
//!              -> pipeline (colour, dither) -> nearest-neighbour zoom -> panel
//!
//! If the profile's output fits in the viewfinder, the preview runs at exactly the
//! output size and is shown at the largest whole-number zoom, so it matches the saved
//! photo pixel for pixel. Larger outputs are previewed at the largest size that fits.

use esp_idf_svc::sys::EspError;
use nacarat_pipeline::{Image, OutputSize, Pipeline};

use crate::display::{Display, Rgb565};
use crate::scaler::{FrameBuffer, Scaler, Transform};
use embedded_graphics::geometry::OriginDimensions;

use crate::ui::{Canvas, Rect, VIEWFINDER};

pub struct Viewfinder {
    /// PPA output: preview-sized RGB565 (native order).
    scaled: FrameBuffer,
    /// Pipeline working image, same size.
    image: Image,
    zoom: u16,
    /// On-screen area covered by the zoomed preview (inside VIEWFINDER).
    area: Rect,
}

impl Viewfinder {
    pub fn new(output: OutputSize) -> Result<Self, EspError> {
        let (w, h, zoom) = layout(output);
        let area = Rect {
            x: VIEWFINDER.x + (VIEWFINDER.w - w * zoom) / 2,
            y: VIEWFINDER.y + (VIEWFINDER.h - h * zoom) / 2,
            w: w * zoom,
            h: h * zoom,
        };
        Ok(Self {
            scaled: FrameBuffer::new(w.into(), h.into())?,
            image: Image::new(w.into(), h.into()),
            zoom,
            area,
        })
    }

    /// Preview size in image pixels and its on-screen zoom factor.
    pub fn describe(&self) -> String {
        format!("{}x{} @ {}x", self.image.width(), self.image.height(), self.zoom)
    }

    /// Crops and scales a camera frame (RGB565, native order) into the preview buffer.
    pub fn scale(&mut self, scaler: &mut Scaler, frame: &[u8], w: u32, h: u32, transform: Transform) -> Result<(), EspError> {
        scaler.cover(frame, w, h, &mut self.scaled, transform)
    }

    /// Runs the pipeline on the last scaled frame.
    pub fn process(&mut self, pipeline: &Pipeline) {
        self.image.load_rgb565(&self.scaled);
        pipeline.process(&mut self.image);
    }

    /// Draws the processed preview, zoomed, centred in the viewfinder.
    pub fn draw(&self, display: &mut Display) -> Result<(), EspError> {
        let (src_w, z) = (self.image.width() as usize, usize::from(self.zoom));
        let dst_w = usize::from(self.area.w);
        let pixels = self.image.pixels();
        display.draw_with(self.area.x, self.area.y, self.area.w, self.area.h, |first_row, band| {
            for (i, dst_row) in band.chunks_exact_mut(dst_w).enumerate() {
                let sy = (usize::from(first_row) + i) / z;
                let src_row = &pixels[sy * src_w..][..src_w];
                for (dx, dst) in dst_row.iter_mut().enumerate() {
                    let [r, g, b] = src_row[dx / z];
                    *dst = Rgb565::new(r, g, b);
                }
            }
        })
    }
}

impl Viewfinder {
    /// Shows `image` (any size, e.g. a saved photo) in the preview area, nearest-
    /// neighbour scaled to fit it, with a thin `border` around it.
    pub fn show_still(&self, image: &Image, display: &mut Display, border: Rgb565) -> Result<(), EspError> {
        let a = self.area;
        let (src_w, src_h) = (image.width() as usize, image.height() as usize);
        let (dst_w, dst_h) = (usize::from(a.w), usize::from(a.h));
        let pixels = image.pixels();
        display.draw_with(a.x, a.y, a.w, a.h, |first_row, band| {
            for (i, dst_row) in band.chunks_exact_mut(dst_w).enumerate() {
                let sy = (usize::from(first_row) + i) * src_h / dst_h;
                let src_row = &pixels[sy * src_w..][..src_w];
                for (dx, dst) in dst_row.iter_mut().enumerate() {
                    let [r, g, b] = src_row[dx * src_w / dst_w];
                    *dst = Rgb565::new(r, g, b);
                }
            }
        })?;
        // 2 px frame just outside the image, clipped to the viewfinder.
        let (x0, y0) = (a.x.saturating_sub(2).max(VIEWFINDER.x), a.y.saturating_sub(2).max(VIEWFINDER.y));
        let x1 = (a.x + a.w + 2).min(VIEWFINDER.x + VIEWFINDER.w);
        let y1 = (a.y + a.h + 2).min(VIEWFINDER.y + VIEWFINDER.h);
        for (x, y, w, h) in [
            (x0, y0, x1 - x0, a.y - y0),
            (x0, a.y + a.h, x1 - x0, y1 - (a.y + a.h)),
            (x0, a.y, a.x - x0, a.h),
            (a.x + a.w, a.y, x1 - (a.x + a.w), a.h),
        ] {
            if w > 0 && h > 0 {
                display.fill_rect(x, y, w, h, border)?;
            }
        }
        Ok(())
    }

    /// Fills the preview area with one colour.
    pub fn fill(&self, display: &mut Display, color: Rgb565) -> Result<(), EspError> {
        display.fill_rect(self.area.x, self.area.y, self.area.w, self.area.h, color)
    }

    /// Draws `sprite` centred in the preview area (if it fits).
    pub fn draw_centred(&self, display: &mut Display, sprite: &Canvas) -> Result<(), EspError> {
        let size = sprite.size();
        let (w, h) = (size.width as u16, size.height as u16);
        if w > self.area.w || h > self.area.h {
            return Ok(());
        }
        sprite.draw_at(display, self.area.x + (self.area.w - w) / 2, self.area.y + (self.area.h - h) / 2)
    }
}

/// Preview (width, height, zoom) for an output size, within the viewfinder.
fn layout(output: OutputSize) -> (u16, u16, u16) {
    let (vw, vh) = (u32::from(VIEWFINDER.w), u32::from(VIEWFINDER.h));
    let (w, h) = (output.width.max(1), output.height.max(1));
    if w <= vw && h <= vh {
        let zoom = (vw / w).min(vh / h);
        (w as u16, h as u16, zoom as u16)
    } else if w * vh > h * vw {
        (vw as u16, (h * vw / w) as u16, 1) // wider than the viewfinder: fit width
    } else {
        ((w * vh / h) as u16, vh as u16, 1) // taller: fit height
    }
}
