//! The palette library (built-ins plus any loaded from files) and palette file
//! parsing.
//!
//! Supported file formats, as exported by e.g. lospec.com:
//! - `.hex`: one `RRGGBB` colour per line (a leading `#` is fine).
//! - `.gpl`: GIMP palette (`R G B [name]` lines; `Name:` sets the palette name).
//! - `.txt`: Paint.NET palette (`AARRGGBB` per line, `;` comments).

use std::sync::OnceLock;

use crate::image::Rgb;
use crate::profile::Palette;

/// Most colours a palette may have (saved photos use 8-bit indexed PNG).
pub const MAX_COLORS: usize = 256;

static LIBRARY: OnceLock<Vec<Palette>> = OnceLock::new();

/// All palettes: the built-ins, then any installed with [`install`].
pub fn library() -> &'static [Palette] {
    LIBRARY.get_or_init(Palette::builtins)
}

/// Adds `extra` palettes after the built-ins. Call once at startup, before anything
/// uses the library; returns `false` (and changes nothing) if it was already set.
pub fn install(extra: Vec<Palette>) -> bool {
    let mut all = Palette::builtins();
    all.extend(extra);
    LIBRARY.set(all).is_ok()
}

/// Parses a palette file. `file_name` picks the format (by extension) and gives the
/// palette its name (the file stem), unless the file names itself.
pub fn parse(file_name: &str, text: &str) -> Result<Palette, String> {
    let (stem, ext) = match file_name.rsplit_once('.') {
        Some((stem, ext)) => (stem, ext.to_ascii_lowercase()),
        None => (file_name, String::new()),
    };
    let mut name = stem.to_string();
    let colors = match ext.as_str() {
        "hex" => parse_hex(text)?,
        "gpl" => parse_gpl(text, &mut name)?,
        "txt" => parse_paint_net(text)?,
        _ => return Err(format!("unknown palette format '.{ext}'")),
    };
    match colors.len() {
        0 | 1 => Err("needs at least 2 colours".into()),
        n if n > MAX_COLORS => Err(format!("{n} colours (max {MAX_COLORS})")),
        _ => Ok(Palette { name, colors }),
    }
}

fn parse_hex(text: &str) -> Result<Vec<Rgb>, String> {
    lines(text, '#')
        .map(|line| {
            hex_rgb(line.trim_start_matches('#')).ok_or_else(|| format!("bad colour '{line}'"))
        })
        .collect()
}

fn parse_paint_net(text: &str) -> Result<Vec<Rgb>, String> {
    lines(text, ';')
        .map(|line| {
            match line.len() {
                8 => hex_rgb(&line[2..]), // AARRGGBB: drop alpha
                _ => hex_rgb(line),
            }
            .ok_or_else(|| format!("bad colour '{line}'"))
        })
        .collect()
}

fn parse_gpl(text: &str, name: &mut String) -> Result<Vec<Rgb>, String> {
    let mut colors = Vec::new();
    for line in lines(text, '#') {
        if line.eq_ignore_ascii_case("GIMP Palette") || line.starts_with("Columns:") {
            continue;
        }
        if let Some(n) = line.strip_prefix("Name:") {
            *name = n.trim().to_string();
            continue;
        }
        let mut parts = line.split_whitespace().map(str::parse::<u8>);
        match (parts.next(), parts.next(), parts.next()) {
            (Some(Ok(r)), Some(Ok(g)), Some(Ok(b))) => colors.push([r, g, b]),
            _ => return Err(format!("bad colour line '{line}'")),
        }
    }
    Ok(colors)
}

/// Non-empty, trimmed lines with full-line `comment` lines removed. (A `#` line in a
/// .hex file is a colour, so only lines that aren't valid hex count as comments.)
fn lines(text: &str, comment: char) -> impl Iterator<Item = &str> {
    text.lines().map(str::trim).filter(move |l| {
        !l.is_empty() && !(l.starts_with(comment) && (comment != '#' || hex_rgb(&l[1..]).is_none()))
    })
}

fn hex_rgb(s: &str) -> Option<Rgb> {
    if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex() {
        let p = parse("my-pal.hex", "ff0044\n#00FF00\n\n0000ff\n").unwrap();
        assert_eq!(p.name, "my-pal");
        assert_eq!(p.colors, vec![[255, 0, 68], [0, 255, 0], [0, 0, 255]]);
    }

    #[test]
    fn parses_gpl_with_name_and_comments() {
        let text =
            "GIMP Palette\nName: Sunset\nColumns: 4\n# a comment\n255 0 0\tRed\n  0 128 255\n";
        let p = parse("whatever.GPL", text).unwrap();
        assert_eq!(p.name, "Sunset");
        assert_eq!(p.colors, vec![[255, 0, 0], [0, 128, 255]]);
    }

    #[test]
    fn parses_paint_net() {
        let p = parse(
            "pdn.txt",
            ";paint.net Palette File\n;Colors: 2\nFF102030\nFFFFFFFF\n",
        )
        .unwrap();
        assert_eq!(p.colors, vec![[16, 32, 48], [255, 255, 255]]);
    }

    #[test]
    fn rejects_bad_files() {
        assert!(parse("a.hex", "ff0000\nnope\n").is_err());
        assert!(parse("a.hex", "ff0000\n").is_err(), "one colour");
        assert!(
            parse("a.png", "ff0000\n00ff00\n").is_err(),
            "unknown extension"
        );
        let too_many: String = (0..300).map(|i| format!("{:06x}\n", i)).collect();
        assert!(parse("a.hex", &too_many).is_err());
    }

    #[test]
    fn library_defaults_to_builtins() {
        assert!(library().len() >= Palette::BUILTIN_COUNT);
    }
}
