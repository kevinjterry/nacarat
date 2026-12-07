//! Adjustable profile settings, described as data so UIs can list, draw and edit them
//! without knowing the profile structure. Adding a slider = adding a [`Param`] here.

use crate::palettes;
use crate::profile::{Dither, Mapping, Profile};

/// One adjustable setting on a [`Profile`].
#[derive(Clone, Copy)]
pub struct Param {
    pub label: &'static str,
    pub min: i32,
    /// Upper bound; a function because some ranges (e.g. palettes) are only known at
    /// run time.
    max: fn() -> i32,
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

    /// Largest allowed value.
    pub fn max(&self) -> i32 {
        (self.max)()
    }

    /// Sets the value (clamped to range). Returns whether the profile changed.
    pub fn set(&self, profile: &mut Profile, value: i32) -> bool {
        let value = value.clamp(self.min, self.max());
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
        (value - self.min) as f32 / (self.max() - self.min).max(1) as f32
    }

    /// Value at `fraction` (0.0..=1.0) of the range, rounded.
    pub fn at_fraction(&self, fraction: f32) -> i32 {
        let f = fraction.clamp(0.0, 1.0);
        self.min + (f * (self.max() - self.min) as f32).round() as i32
    }
}

/// Tone and colour (the colour stage).
pub const TONE: &[Param] = &[
    Param {
        label: "BRI",
        min: -100,
        max: || 100,
        default: 0,
        options: Vec::new,
        get: |p| Some(p.color.brightness.into()),
        set: |p, v| p.color.brightness = v as i8,
    },
    Param {
        label: "CON",
        min: -100,
        max: || 100,
        default: 0,
        options: Vec::new,
        get: |p| Some(p.color.contrast.into()),
        set: |p, v| p.color.contrast = v as i8,
    },
    Param {
        label: "SAT",
        min: -100,
        max: || 100,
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
        max: || Dither::ALL.len() as i32 - 1,
        default: 0,
        options: || Dither::ALL.iter().map(|d| d.label()).collect(),
        get: |p| {
            Dither::ALL
                .iter()
                .position(|d| *d == p.quantize.method)
                .map(|i| i as i32)
        },
        set: |p, v| p.quantize.method = Dither::ALL[v as usize],
    },
    Param {
        label: "PAL",
        min: 0,
        max: || palettes::library().len() as i32 - 1,
        default: 0,
        options: || {
            palettes::library()
                .iter()
                .map(|p| p.name.as_str())
                .collect()
        },
        // n/a when not quantising, or when the profile's palette isn't in the library.
        get: |p| match p.quantize.method {
            Dither::Off => None,
            _ => palettes::library()
                .iter()
                .position(|b| b.colors == p.quantize.palette.colors)
                .map(|i| i as i32),
        },
        set: |p, v| p.quantize.palette = palettes::library()[v as usize].clone(),
    },
    Param {
        label: "MAP",
        min: 0,
        max: || Mapping::ALL.len() as i32 - 1,
        default: 0,
        options: || Mapping::ALL.iter().map(|m| m.label()).collect(),
        get: |p| match p.quantize.method {
            Dither::Off => None,
            _ => Mapping::ALL
                .iter()
                .position(|m| *m == p.quantize.mapping)
                .map(|i| i as i32),
        },
        set: |p, v| p.quantize.mapping = Mapping::ALL[v as usize],
    },
    Param {
        label: "AMT",
        min: 0,
        max: || 100,
        default: 50,
        options: Vec::new,
        // Only ordered, diffusion and pattern dithers have a strength. (For patterns
        // it's how much blending is patterned rather than snapped to flat colour.)
        get: |p| match p.quantize.method {
            Dither::Ordered(_) | Dither::Diffusion(_) | Dither::Pattern(_) => {
                Some(p.quantize.amount.into())
            }
            Dither::Off | Dither::Nearest => None,
        },
        set: |p, v| p.quantize.amount = v as u8,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    fn effect(label: &str) -> &'static Param {
        EFFECT.iter().find(|p| p.label == label).unwrap()
    }

    #[test]
    fn map_switches_mapping_and_is_na_without_palette() {
        let map = effect("MAP");
        let mut p = preset("Natural");
        assert_eq!(map.get(&p), None);
        let mut mono = preset("Mono Bayer");
        assert_eq!(map.display(map.get(&mono).unwrap()), "Colour");
        assert!(map.set(&mut mono, 1));
        assert_eq!(mono.quantize.mapping, Mapping::Tone);
        p.quantize.method = Dither::Nearest;
        assert!(map.get(&p).is_some());
    }

    fn preset(name: &str) -> Profile {
        Profile::presets()
            .into_iter()
            .find(|p| p.name == name)
            .unwrap()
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
        let amount = effect("AMT");
        let mut natural = preset("Natural");
        assert_eq!(amount.get(&natural), None);
        assert!(!amount.set(&mut natural, 50));

        let mut mono = preset("Mono Bayer");
        assert!(amount.set(&mut mono, 50));
        assert_eq!(amount.get(&mono), Some(50));
    }

    #[test]
    fn algo_switch_enables_palette_and_amount() {
        let (algo, pal, amount) = (effect("ALGO"), effect("PAL"), effect("AMT"));
        let mut p = preset("Natural");
        assert_eq!(pal.get(&p), None);
        let atkinson = Dither::ALL
            .iter()
            .position(|d| d.label() == "Atkinson")
            .unwrap() as i32;
        assert!(algo.set(&mut p, atkinson));
        assert_eq!(algo.display(atkinson), "Atkinson");
        assert!(pal.get(&p).is_some());
        assert!(amount.get(&p).is_some());
    }

    #[test]
    fn palette_options_match_library() {
        let pal = effect("PAL");
        let names: Vec<&str> = palettes::library()
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        assert_eq!((pal.options)(), names);
        assert_eq!(pal.max() as usize, names.len() - 1);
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
