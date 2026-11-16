//! Adjustable profile settings, described as data so UIs can list, draw and edit them
//! without knowing the profile structure. Adding a slider = adding a [`Param`] here.

use crate::profile::{Profile, Quantize};

/// One adjustable setting on a [`Profile`].
#[derive(Clone, Copy)]
pub struct Param {
    pub label: &'static str,
    pub min: i32,
    pub max: i32,
    /// Value restored by "reset".
    pub default: i32,
    get: fn(&Profile) -> Option<i32>,
    set: fn(&mut Profile, i32),
}

impl Param {
    /// Current value, or `None` if this setting doesn't apply to the profile
    /// (e.g. dither strength when the profile doesn't dither).
    pub fn get(&self, profile: &Profile) -> Option<i32> {
        (self.get)(profile)
    }

    /// Sets the value (clamped to range). Returns whether the profile changed.
    pub fn set(&self, profile: &mut Profile, value: i32) -> bool {
        let value = value.clamp(self.min, self.max);
        if self.get(profile).is_none_or(|v| v == value) {
            return false;
        }
        (self.set)(profile, value);
        true
    }

    /// Where `value` sits in the range, 0.0..=1.0.
    pub fn fraction(&self, value: i32) -> f32 {
        (value - self.min) as f32 / (self.max - self.min) as f32
    }

    /// Value at `fraction` (0.0..=1.0) of the range, rounded.
    pub fn at_fraction(&self, fraction: f32) -> i32 {
        let f = fraction.clamp(0.0, 1.0);
        self.min + (f * (self.max - self.min) as f32).round() as i32
    }
}

/// Tone and colour (the colour stage).
pub const TONE: &[Param] = &[
    Param {
        label: "BRI",
        min: -100,
        max: 100,
        default: 0,
        get: |p| Some(p.color.brightness.into()),
        set: |p, v| p.color.brightness = v as i8,
    },
    Param {
        label: "CON",
        min: -100,
        max: 100,
        default: 0,
        get: |p| Some(p.color.contrast.into()),
        set: |p, v| p.color.contrast = v as i8,
    },
    Param {
        label: "SAT",
        min: -100,
        max: 100,
        default: 0,
        get: |p| Some(p.color.saturation.into()),
        set: |p, v| p.color.saturation = v as i8,
    },
];

/// Effect settings (the quantise stage).
pub const EFFECT: &[Param] = &[Param {
    label: "DITHER",
    min: 0,
    max: 255,
    default: 128,
    get: |p| match p.quantize {
        Quantize::Ordered { spread, .. } => Some(spread.into()),
        _ => None,
    },
    set: |p, v| {
        if let Quantize::Ordered { spread, .. } = &mut p.quantize {
            *spread = v as u8;
        }
    },
}];

#[cfg(test)]
mod tests {
    use super::*;

    fn preset(name: &str) -> Profile {
        Profile::presets().into_iter().find(|p| p.name == name).unwrap()
    }

    #[test]
    fn set_clamps_and_reports_change() {
        let mut p = preset("Natural");
        let bri = &TONE[0];
        assert!(bri.set(&mut p, 500));
        assert_eq!(bri.get(&p), Some(100));
        assert!(!bri.set(&mut p, 100), "same value is not a change");
    }

    #[test]
    fn dither_only_applies_to_dithering_profiles() {
        let dither = &EFFECT[0];
        let mut natural = preset("Natural");
        assert_eq!(dither.get(&natural), None);
        assert!(!dither.set(&mut natural, 50));

        let mut mono = preset("Mono Bayer");
        assert!(dither.set(&mut mono, 50));
        assert_eq!(dither.get(&mono), Some(50));
    }

    #[test]
    fn fraction_round_trips() {
        let p = &TONE[0];
        assert_eq!(p.at_fraction(0.0), -100);
        assert_eq!(p.at_fraction(0.5), 0);
        assert_eq!(p.at_fraction(1.0), 100);
        assert_eq!(p.at_fraction(p.fraction(37)), 37);
    }
}
