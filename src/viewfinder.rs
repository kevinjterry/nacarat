//! Live preview of the active profile.
//!
//! camera frame -> PPA (crop to the profile's aspect + scale to preview size)
//!              -> pipeline (colour, dither) -> nearest-neighbour zoom -> panel
//!
//! If the profile's output fits in the viewfinder, the preview runs at exactly the
//! output size and is shown at the largest whole-number zoom, so it matches the saved
//! photo pixel for pixel. Larger outputs are previewed at the largest size that fits.
//!
//! Frames overlap: while the helper core processes frame N, this core draws frame
//! N-1 and fetches frame N+1, then processes its own share of frame N. The share is
//! re-balanced every frame so both cores finish together.

use std::error::Error;

use esp_idf_svc::sys::EspError;
use nacarat_pipeline::{Helpers, Image, OutputSize, Pipeline, SplitTimes};

use crate::display::{Display, Rgb565};
use crate::scaler::FrameBuffer;
use embedded_graphics::geometry::OriginDimensions;

use crate::ui::{Canvas, Rect, VIEWFINDER};

pub struct Viewfinder {
    /// PPA outputs, preview-sized RGB565 (native order): `current` holds the frame to
    /// process next, the other is filled with the frame after it.
    scaled: [FrameBuffer; 2],
    /// Pipeline output for each: `current` is being processed, the other drawn.
    images: [Image; 2],
    current: usize,
    /// Whether `scaled[current]` holds a frame yet.
    have_frame: bool,
    /// Whether the image that isn't `current` holds a processed frame to draw.
    have_image: bool,
    balance: Balance,
    zoom: u16,
    /// On-screen area covered by the zoomed preview (inside VIEWFINDER).
    area: Rect,
}

/// What one [`Viewfinder::step`] spent its time on.
pub struct StepTimes {
    pub split: SplitTimes,
    /// Rows of the frame processed on this core (the helper did the rest).
    pub top_rows: usize,
    pub height: usize,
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
        let (w, h) = (u32::from(w), u32::from(h));
        Ok(Self {
            scaled: [FrameBuffer::new(w, h)?, FrameBuffer::new(w, h)?],
            images: [Image::new(w, h), Image::new(w, h)],
            current: 0,
            have_frame: false,
            have_image: false,
            balance: Balance::default(),
            zoom,
            area,
        })
    }

    /// Preview size in image pixels and its on-screen zoom factor.
    pub fn describe(&self) -> String {
        let image = &self.images[0];
        format!("{}x{} @ {}x", image.width(), image.height(), self.zoom)
    }

    /// Advances the preview by one frame: draws the last processed frame, fetches the
    /// next with `grab` (camera frame, cropped and scaled into the given buffer), and
    /// processes the current one, shared with `helpers`.
    pub fn step(
        &mut self,
        pipeline: &Pipeline,
        helpers: &Helpers,
        display: &mut Display,
        mut grab: impl FnMut(&mut FrameBuffer) -> Result<(), Box<dyn Error>>,
    ) -> Result<StepTimes, Box<dyn Error>> {
        let cur = self.current;
        if !self.have_frame {
            grab(&mut self.scaled[cur])?;
            self.have_frame = true;
        }
        let (area, zoom, have_image) = (self.area, self.zoom, self.have_image);
        let [s0, s1] = &mut self.scaled;
        let (scaled, next) = if cur == 0 { (s0, s1) } else { (s1, s0) };
        let [i0, i1] = &mut self.images;
        let (image, previous) = if cur == 0 { (i0, &*i1) } else { (i1, &*i0) };
        let height = image.height() as usize;
        let top_rows = self.balance.top_rows(height);

        let mut result = Ok(());
        let split = pipeline.process_rgb565_alongside(scaled, image, helpers, top_rows, || {
            if have_image {
                result = draw(previous, area, zoom, display).map_err(Into::into);
            }
            if result.is_ok() {
                result = grab(next);
            }
        });
        if let Err(e) = result {
            self.have_frame = false; // `next` may be half-filled
            return Err(e);
        }
        self.balance.update(&split, top_rows, height);
        self.current = 1 - cur;
        self.have_image = true;
        Ok(StepTimes {
            split,
            top_rows,
            height,
        })
    }
}

/// Draws `image`, zoomed, into `area`.
fn draw(image: &Image, area: Rect, zoom: u16, display: &mut Display) -> Result<(), EspError> {
    let (src_w, z) = (image.width() as usize, usize::from(zoom));
    let dst_w = usize::from(area.w);
    let pixels = image.pixels();
    display.draw_with(area.x, area.y, area.w, area.h, |first_row, band| {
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

/// Picks how many rows of each frame this core processes so that it finishes at the
/// same time as the helper, from smoothed per-row costs measured on recent frames.
#[derive(Default)]
struct Balance {
    /// Milliseconds per row on this core and on the helper.
    here_per_row: Option<f32>,
    helper_per_row: Option<f32>,
    /// Milliseconds of overlapped work (draw + next frame) on this core.
    alongside: f32,
}

impl Balance {
    /// Weight of the newest measurement in the running averages.
    const SMOOTHING: f32 = 0.25;

    fn top_rows(&self, height: usize) -> usize {
        let (Some(here), Some(helper)) = (self.here_per_row, self.helper_per_row) else {
            return height / 2;
        };
        // This core: alongside + here * rows. Helper: helper * (height - rows).
        let rows = (helper * height as f32 - self.alongside) / (here + helper);
        rows.clamp(0.0, height as f32).round() as usize
    }

    fn update(&mut self, times: &SplitTimes, top_rows: usize, height: usize) {
        let ms = |d: std::time::Duration| d.as_secs_f32() * 1000.0;
        let smooth = |avg: &mut f32, new: f32| *avg += (new - *avg) * Self::SMOOTHING;
        match self.here_per_row.or(self.helper_per_row) {
            Some(_) => smooth(&mut self.alongside, ms(times.alongside)),
            None => self.alongside = ms(times.alongside), // first frame
        }
        for (avg, time, rows) in [
            (&mut self.here_per_row, times.top, top_rows),
            (&mut self.helper_per_row, times.helper, height - top_rows),
        ] {
            if rows > 0 {
                let per_row = ms(time) / rows as f32;
                match avg {
                    Some(avg) => smooth(avg, per_row),
                    None => *avg = Some(per_row),
                }
            }
        }
    }
}

impl Viewfinder {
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
        sprite.draw_at(
            display,
            self.area.x + (self.area.w - w) / 2,
            self.area.y + (self.area.h - h) / 2,
        )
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
