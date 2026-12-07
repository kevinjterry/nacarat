//! Nacarat image pipeline.
//!
//! A [`Profile`] describes the look of a photo as a fixed sequence of stages:
//!
//! ```text
//! sensor -> crop + downsample (to `output` size) -> colour -> [tone map] -> quantise/dither -> output
//! ```
//!
//! Crop/downsample happen before this crate (on the camera hardware's scaler, or in
//! the host example); the crate receives an [`Image`] already at the working size and
//! applies the rest. Each stage's settings select its algorithm as well as tune it.
//!
//! The crate has no platform dependencies so it can be unit-tested and previewed on a
//! desktop: `cargo run -p nacarat-pipeline --example process --target <host> -- in.jpg out.png`.

mod color;
mod helpers;
mod image;
pub mod palettes;
pub mod params;
mod pattern;
mod profile;
mod quantize;
mod tone;

pub use helpers::Helpers;
pub use image::{rgb565_to_rgb888, rgb888_to_rgb565, Image, Rgb};
pub use params::Param;
pub use profile::{
    Bayer, ColorAdjust, Dither, Kernel, Mapping, OutputSize, Palette, Profile, Quantize,
};

use std::time::{Duration, Instant};

use color::ColorStage;
use quantize::QuantizeStage;
use tone::ToneStage;

/// A profile prepared for repeated use: lookup tables etc. are built once here and
/// rebuilt only when the profile changes.
pub struct Pipeline {
    profile: Profile,
    color: ColorStage,
    quantize: QuantizeStage,
    /// Present when the profile quantises with `Mapping::Tone`.
    tone: Option<ToneStage>,
}

impl Pipeline {
    pub fn new(profile: Profile) -> Self {
        Self {
            color: ColorStage::new(&profile.color),
            quantize: QuantizeStage::new(&profile.quantize, None),
            tone: tone_stage(&profile.quantize),
            profile,
        }
    }

    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    /// Replaces the profile, rebuilding only what changed.
    pub fn set_profile(&mut self, profile: Profile) {
        if profile.color != self.profile.color {
            self.color = ColorStage::new(&profile.color);
        }
        if profile.quantize != self.profile.quantize {
            self.quantize = QuantizeStage::new(&profile.quantize, Some(&self.quantize));
            self.tone = tone_stage(&profile.quantize);
        }
        self.profile = profile;
    }

    /// Applies colour and quantisation to `image` in place.
    pub fn process(&self, image: &mut Image) {
        let width = image.width() as usize;
        self.process_band(Band {
            width,
            first_row: 0,
            lead_in: Vec::new(),
            source: &[],
            pixels: image.pixels_mut(),
        });
    }

    /// Like [`process`](Self::process), but splits `image` into horizontal bands and
    /// processes them at the same time, one on the calling thread and one per helper.
    /// Gives the same result, except that error diffusion restarts at each band edge
    /// (smoothed over by [`LEAD_IN_ROWS`]).
    pub fn process_parallel(&self, image: &mut Image, helpers: &Helpers) {
        self.run_parallel(&[], image, helpers);
    }

    /// Loads `source` (packed RGB565, same size as `image`) into `image` and processes
    /// it, split across `helpers`. The conversion is split too, so it's faster than
    /// [`Image::load_rgb565`] followed by [`process_parallel`](Self::process_parallel).
    pub fn process_rgb565(&self, source: &[u16], image: &mut Image, helpers: &Helpers) {
        assert_eq!(source.len(), image.pixels().len(), "source size mismatch");
        self.run_parallel(source, image, helpers);
    }

    /// Loads and processes `source` like [`process_rgb565`](Self::process_rgb565), but
    /// split in two at row `top_rows`, with other work overlapped: the calling thread
    /// runs `alongside`, then processes the top rows, while one helper processes the
    /// rest. (With no helpers, the caller does it all.) Returns how long each part took,
    /// so the caller can move the split to balance the two threads.
    pub fn process_rgb565_alongside(
        &self,
        source: &[u16],
        image: &mut Image,
        helpers: &Helpers,
        top_rows: usize,
        alongside: impl FnOnce(),
    ) -> SplitTimes {
        assert_eq!(source.len(), image.pixels().len(), "source size mismatch");
        let height = image.height() as usize;
        let lead = if self.quantize.carries_error() {
            LEAD_IN_ROWS
        } else {
            0
        };
        let mut bands = self
            .bands(source, image, &[0, top_rows.min(height), height], lead)
            .into_iter();
        let (Some(top), Some(bottom)) = (bands.next(), bands.next()) else {
            unreachable!("two bands")
        };
        let mut times = SplitTimes::default();
        let mut helper_time = Duration::ZERO;
        let helper_job = {
            let helper_time = &mut helper_time;
            Box::new(move || {
                let start = Instant::now();
                self.process_band(bottom);
                *helper_time = start.elapsed();
            }) as Box<dyn FnOnce() + Send + '_>
        };
        helpers.run(vec![helper_job], || {
            let start = Instant::now();
            alongside();
            times.alongside = start.elapsed();
            let start = Instant::now();
            self.process_band(top);
            times.top = start.elapsed();
        });
        times.helper = helper_time;
        times
    }

    /// `source` is empty if `image` already holds the input.
    fn run_parallel(&self, source: &[u16], image: &mut Image, helpers: &Helpers) {
        let mut bands = self.split(source, image, helpers.parallelism()).into_iter();
        let Some(first) = bands.next() else { return };
        let jobs = bands
            .map(|band| Box::new(move || self.process_band(band)) as Box<dyn FnOnce() + Send + '_>)
            .collect();
        helpers.run(jobs, || self.process_band(first));
    }

    /// Splits `image` into up to `parts` bands of whole rows, sized so each takes about
    /// the same work (later bands also run over their lead-in rows).
    fn split<'a>(&self, source: &'a [u16], image: &'a mut Image, parts: usize) -> Vec<Band<'a>> {
        let height = image.height() as usize;
        let parts = parts.clamp(1, height.max(1));
        let lead = if self.quantize.carries_error() {
            LEAD_IN_ROWS.min(height / parts)
        } else {
            0
        };
        // Rows per band so that rows + lead-in is even across bands.
        let share = (height + (parts - 1) * lead) / parts;
        let mut starts: Vec<usize> = (0..parts)
            .map(|i| {
                if i == 0 {
                    0
                } else {
                    share + (i - 1) * (share - lead)
                }
            })
            .collect();
        starts.push(height);
        self.bands(source, image, &starts, lead)
    }

    /// Splits `image` into bands at `starts` (ascending row numbers, first 0, last the
    /// height), each with up to `lead` lead-in rows.
    fn bands<'a>(
        &self,
        source: &'a [u16],
        image: &'a mut Image,
        starts: &[usize],
        lead: usize,
    ) -> Vec<Band<'a>> {
        let width = image.width() as usize;
        let parts = starts.len() - 1;
        // Lead-in rows must be copied before any band is processed.
        let lead_ins: Vec<Vec<Rgb>> = starts
            .windows(2)
            .map(|band| {
                let (start, end) = (band[0], band[1]);
                let lead = if end > start { lead } else { 0 }; // empty band: nothing to lead into
                let rows = start.saturating_sub(lead) * width..start * width;
                match source {
                    [] => image.pixels()[rows].to_vec(),
                    _ => source[rows].iter().map(|&p| rgb565_to_rgb888(p)).collect(),
                }
            })
            .collect();
        let mut rest = image.pixels_mut();
        let mut bands = Vec::with_capacity(parts);
        for (i, lead_in) in lead_ins.into_iter().enumerate() {
            let (pixels, tail) =
                std::mem::take(&mut rest).split_at_mut((starts[i + 1] - starts[i]) * width);
            rest = tail;
            let source = source
                .get(starts[i] * width..starts[i + 1] * width)
                .unwrap_or(&[]);
            bands.push(Band {
                width,
                first_row: starts[i],
                lead_in,
                source,
                pixels,
            });
        }
        bands
    }

    fn process_band(&self, band: Band) {
        let Band {
            width,
            first_row,
            mut lead_in,
            source,
            pixels,
        } = band;
        for (dst, &p) in pixels.iter_mut().zip(source) {
            *dst = rgb565_to_rgb888(p);
        }
        for part in [&mut lead_in[..], &mut pixels[..]] {
            self.color.apply(part);
            if let Some(tone) = &self.tone {
                tone.apply(part);
            }
        }
        self.quantize.apply(width, first_row, &mut lead_in, pixels);
    }
}

/// Rows above a band that error diffusion runs over (and discards) before the band
/// itself, so the band doesn't start with zero carried-in error. Without this, flat
/// areas show a visible line where each band begins.
pub const LEAD_IN_ROWS: usize = 8;

/// How long each part of [`Pipeline::process_rgb565_alongside`] took.
#[derive(Clone, Copy, Debug, Default)]
pub struct SplitTimes {
    /// The overlapped work, on the calling thread.
    pub alongside: Duration,
    /// The top band, on the calling thread.
    pub top: Duration,
    /// The bottom band, on the helper.
    pub helper: Duration,
}

/// Whole rows of an image, processed independently of the others.
struct Band<'a> {
    width: usize,
    /// Image row of `pixels[0]`.
    first_row: usize,
    /// Unprocessed copies of the rows just above the band (empty if not needed).
    lead_in: Vec<Rgb>,
    /// RGB565 input to load into `pixels` first (empty if already loaded).
    source: &'a [u16],
    pixels: &'a mut [Rgb],
}

fn tone_stage(q: &Quantize) -> Option<ToneStage> {
    (q.mapping == Mapping::Tone && q.method != Dither::Off).then(|| ToneStage::new(&q.palette))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A smooth test image: horizontal and vertical gradients in different channels.
    fn gradient(w: u32, h: u32) -> Image {
        let pixels = (0..h)
            .flat_map(|y| {
                (0..w).map(move |x| {
                    [
                        (x * 255 / w) as u8,
                        (y * 255 / h) as u8,
                        ((x + y) * 127 / (w + h)) as u8,
                    ]
                })
            })
            .collect();
        Image::from_pixels(w, h, pixels)
    }

    fn profile(method: Dither, palette: Palette, mapping: Mapping) -> Profile {
        Profile {
            name: "t".into(),
            output: OutputSize {
                width: 61,
                height: 47,
            },
            color: ColorAdjust {
                contrast: 20,
                saturation: 30,
                ..Default::default()
            },
            quantize: Quantize {
                method,
                palette,
                mapping,
                amount: 70,
            },
        }
    }

    #[test]
    fn parallel_matches_single_thread_without_diffusion() {
        for (method, mapping) in [
            (Dither::Off, Mapping::Colour),
            (Dither::Nearest, Mapping::Tone),
            (Dither::Ordered(Bayer::X8), Mapping::Colour),
            (Dither::Ordered(Bayer::X4), Mapping::Tone),
        ] {
            let pipeline = Pipeline::new(profile(method, Palette::sepia4(), mapping));
            let mut whole = gradient(61, 47);
            let mut split = whole.clone();
            pipeline.process(&mut whole);
            for helpers in [1, 2, 46, 99] {
                let mut split = split.clone();
                pipeline.process_parallel(&mut split, &Helpers::spawn(helpers).unwrap());
                assert_eq!(split, whole, "{method:?} {mapping:?} +{helpers}");
            }
            pipeline.process_parallel(&mut split, &Helpers::none());
            assert_eq!(split, whole);
        }
    }

    #[test]
    fn parallel_diffusion_stays_close_to_single_thread() {
        let palette = Palette::sepia4();
        let pipeline = Pipeline::new(profile(
            Dither::Diffusion(Kernel::FloydSteinberg),
            palette.clone(),
            Mapping::Tone,
        ));
        let mut whole = gradient(64, 64);
        let mut split = whole.clone();
        pipeline.process(&mut whole);
        pipeline.process_parallel(&mut split, &Helpers::spawn(1).unwrap());
        // Identical above the split; below it only palette colours, and the same
        // overall brightness.
        assert_eq!(whole.pixels()[..64 * 30], split.pixels()[..64 * 30]);
        assert!(split.pixels().iter().all(|p| palette.colors.contains(p)));
        let brightness = |img: &Image| {
            img.pixels()
                .iter()
                .map(|&p| u32::from(tone::luma(p)))
                .sum::<u32>() as f32
        };
        let ratio = brightness(&split) / brightness(&whole);
        assert!((0.98..1.02).contains(&ratio), "{ratio}");
    }

    #[test]
    fn rgb565_input_matches_loading_first() {
        let pipeline = Pipeline::new(profile(
            Dither::Diffusion(Kernel::Atkinson),
            Palette::sepia4(),
            Mapping::Tone,
        ));
        let source: Vec<u16> = gradient(61, 47)
            .pixels()
            .iter()
            .map(|&p| rgb888_to_rgb565(p))
            .collect();
        let mut loaded = Image::new(61, 47);
        loaded.load_rgb565(&source);
        let helpers = Helpers::spawn(2).unwrap();
        pipeline.process_parallel(&mut loaded, &helpers);
        let mut direct = Image::new(61, 47);
        pipeline.process_rgb565(&source, &mut direct, &helpers);
        assert_eq!(direct, loaded);
    }

    #[test]
    fn alongside_matches_any_split() {
        let source: Vec<u16> = gradient(61, 47)
            .pixels()
            .iter()
            .map(|&p| rgb888_to_rgb565(p))
            .collect();
        let helpers = Helpers::spawn(1).unwrap();
        let pipeline = Pipeline::new(profile(
            Dither::Ordered(Bayer::X4),
            Palette::sepia4(),
            Mapping::Tone,
        ));
        let mut expected = Image::new(61, 47);
        pipeline.process_rgb565(&source, &mut expected, &Helpers::none());
        for top_rows in [0, 1, 20, 46, 47, 100] {
            let mut image = Image::new(61, 47);
            let mut ran = false;
            pipeline
                .process_rgb565_alongside(&source, &mut image, &helpers, top_rows, || ran = true);
            assert!(ran);
            assert_eq!(image, expected, "top_rows={top_rows}");
        }
        // Diffusion: every split still yields palette colours only.
        let pipeline = Pipeline::new(profile(
            Dither::Diffusion(Kernel::Atkinson),
            Palette::sepia4(),
            Mapping::Tone,
        ));
        for top_rows in [0, 3, 47] {
            let mut image = Image::new(61, 47);
            pipeline.process_rgb565_alongside(&source, &mut image, &helpers, top_rows, || {});
            assert!(image
                .pixels()
                .iter()
                .all(|p| Palette::sepia4().colors.contains(p)));
        }
    }

    #[test]
    fn split_covers_every_row_once() {
        let pipeline = Pipeline::new(profile(
            Dither::Diffusion(Kernel::Atkinson),
            Palette::mono(),
            Mapping::Colour,
        ));
        for (h, parts) in [(47, 2), (47, 3), (5, 4), (1, 2), (256, 2)] {
            let mut img = gradient(7, h);
            let bands = pipeline.split(&[], &mut img, parts);
            let mut next = 0;
            for band in &bands {
                assert_eq!(band.first_row, next);
                assert_eq!(
                    band.lead_in.len(),
                    band.first_row
                        .min(LEAD_IN_ROWS.min(h as usize / bands.len()))
                        * 7
                );
                next += band.pixels.len() / 7;
            }
            assert_eq!(next, h as usize, "h={h} parts={parts}");
        }
    }
}
