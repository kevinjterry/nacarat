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
mod image;
pub mod params;
pub mod palettes;
mod profile;
mod quantize;
mod tone;

pub use image::{rgb565_to_rgb888, rgb888_to_rgb565, Image, Rgb};
pub use params::Param;
pub use profile::{Bayer, ColorAdjust, Dither, Kernel, Mapping, OutputSize, Palette, Profile, Quantize};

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
        self.color.apply(image);
        if let Some(tone) = &self.tone {
            tone.apply(image);
        }
        self.quantize.apply(image);
    }
}

fn tone_stage(q: &Quantize) -> Option<ToneStage> {
    (q.mapping == Mapping::Tone && q.method != Dither::Off).then(|| ToneStage::new(&q.palette))
}
