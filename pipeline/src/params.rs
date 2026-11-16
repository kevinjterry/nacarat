//! Adjustable profile settings, described as data so UIs can list, draw and edit them
//! without knowing the profile structure. Adding a slider = adding a [`Param`] here.

use crate::profile::{Dither, Palette, Profile};

/// One adjustable setting on a [`Profile`].
#[derive(Clone, Copy)]
pub struct Param {
    pub label: &'static str,
    pub min: i32,
    pub max: i32,
    /// Value restored by "reset".
    pub default: i32,
    /// For settings that pick from a list: the option names, indexed by value.
    /// Empty for plain numeric settings.
    pub options: fn() -> Vec<&'static str>,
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

    /// Human-readable value: the option name for list settings, else the number.
    pub fn display(&self, value: i32) -> String {
        let options = (self.options)();
        match usize::try_from(value).ok().and_then(|i| options.get(i)) {
            Some(name) => (*name).to_string(),
            None => value.to_string(),
        }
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
        options: Vec::new,
        get: |p| Some(p.color.brightness.into()),
        set: |p, v| p.color.brightness = v as i8,
    },
    Param {
        label: "CON",
        min: -100,
        max: 100,
        default: 0,
        options: Vec::new,
        get: |p| Some(p.color.contrast.into()),
        set: |p, v| p.color.contrast = v as i8,
    },
    Param {
        label: "SAT",
        min: -100,
        max: 100,
        default: 0,
        options: Vec::new,
        get: |p| Some(p.color.saturation.into()),
        set: |p, v| p.color.saturation = v as i8,
    },
];

/// Effect settings (the quantise stage).
pub const EFFECT: &[Param] = &[
    Param {
        label: "ALGO",
        min: 0,
        max: Dither::ALL.len() as i32 - 1,
        default: 0,
        options: || Dither::ALL.iter().map(|d| d.label()).collect(),
        get: |p| Dither::ALL.iter().position(|d| *d == p.quantize.method).map(|i| i as i32),
        set: |p, v| p.quantize.method = Dither::ALL[v as usize],
    },
    Param {
        label: "PAL",
        min: 0,
        max: 5, // Palette::builtins().len() - 1; checked by a test
        default: 0,
        options: || vec!["Mono", "Grey4", "Green4", "Sepia4", "CMW", "RGB8"],
        // n/a when not quantising, or when the profile has a non-built-in palette.
        get: |p| match p.quantize.method {
            Dither::Off => None,
            _ => Palette::builtins().iter().position(|b| b.colors == p.quantize.palette.colors).map(|i| i as i32),
        },
        set: |p, v| p.quantize.palette = Palette::builtins().swap_remove(v as usize),
    },
    Param {
        label: "AMT",
        min: 0,
        max: 100,
        default: 50,
        options: Vec::new,
        // Only ordered and diffusion dithers have a strength.
        get: |p| match p.quantize.method {
            Dither::Ordered(_) | Dither::Diffusion(_) => Some(p.quantize.amount.into()),
            Dither::Off | Dither::Nearest => None,
        },
        set: |p, v| p.quantize.amount = v as u8,
    },
];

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
    fn amount_only_applies_to_dithering_methods() {
        let amount = &EFFECT[2];
        let mut natural = preset("Natural");
        assert_eq!(amount.get(&natural), None);
        assert!(!amount.set(&mut natural, 50));

        let mut mono = preset("Mono Bayer");
        assert!(amount.set(&mut mono, 50));
        assert_eq!(amount.get(&mono), Some(50));
    }

    #[test]
    fn algo_switch_enables_palette_and_amount() {
        let (algo, pal, amount) = (&EFFECT[0], &EFFECT[1], &EFFECT[2]);
        let mut p = preset("Natural");
        assert_eq!(pal.get(&p), None);
        let atkinson = Dither::ALL.iter().position(|d| d.label() == "Atkinson").unwrap() as i32;
        assert!(algo.set(&mut p, atkinson));
        assert_eq!(algo.display(atkinson), "Atkinson");
        assert!(pal.get(&p).is_some());
        assert!(amount.get(&p).is_some());
    }

    #[test]
    fn palette_options_match_builtins() {
        let pal = &EFFECT[1];
        let names: Vec<String> = Palette::builtins().into_iter().map(|p| p.name).collect();
        assert_eq!((pal.options)(), names);
        assert_eq!(pal.max as usize, names.len() - 1);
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
