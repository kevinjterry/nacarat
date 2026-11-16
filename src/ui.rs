//! Screen layout and the controls drawn around the viewfinder.
//!
//! UI is drawn with `embedded-graphics` into a full-screen [`Canvas`] in RAM, then only
//! the regions that changed are copied to the panel. The viewfinder region is never
//! drawn by the UI; the camera loop owns it.

use core::convert::Infallible;

use embedded_graphics::mono_font::ascii::{FONT_6X10, FONT_7X13_BOLD};
use embedded_graphics::mono_font::MonoTextStyle;
use embedded_graphics::pixelcolor::raw::RawU16;
use embedded_graphics::pixelcolor::Rgb565 as EgRgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{PrimitiveStyle, PrimitiveStyleBuilder, Rectangle, RoundedRectangle};
use embedded_graphics::text::{Alignment, Text};
use esp_idf_svc::sys::EspError;

use nacarat_pipeline::{Param, Profile};

use crate::display::{Display, Rgb565};

/// A screen-space rectangle in display pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl Rect {
    pub fn contains(&self, x: u16, y: u16) -> bool {
        (self.x..self.x + self.w).contains(&x) && (self.y..self.y + self.h).contains(&y)
    }
}

pub const SCREEN: Rect = Rect { x: 0, y: 0, w: 480, h: 320 };
const SIDEBAR_W: u16 = 64;
const BOTTOM_H: u16 = 64;

/// Left column, full height: menu icons.
pub const SIDEBAR: Rect = Rect { x: 0, y: 0, w: SIDEBAR_W, h: SCREEN.h };
/// Bottom strip right of the sidebar: image adjustments.
pub const BOTTOM_BAR: Rect = Rect { x: SIDEBAR_W, y: SCREEN.h - BOTTOM_H, w: SCREEN.w - SIDEBAR_W, h: BOTTOM_H };
/// Live camera view, top right.
pub const VIEWFINDER: Rect = Rect { x: SIDEBAR_W, y: 0, w: SCREEN.w - SIDEBAR_W, h: SCREEN.h - BOTTOM_H };

const BG: EgRgb565 = EgRgb565::new(3, 6, 3); // near-black
const PANEL: EgRgb565 = EgRgb565::new(5, 11, 5); // dark grey
const OUTLINE: EgRgb565 = EgRgb565::new(14, 28, 14); // mid grey
const TEXT: EgRgb565 = EgRgb565::WHITE;
const ACCENT: EgRgb565 = EgRgb565::new(28, 20, 4); // amber

/// A full-screen RGB565 image in RAM that `embedded-graphics` can draw into.
pub struct Canvas {
    pixels: Vec<Rgb565>,
}

impl Canvas {
    pub fn new() -> Self {
        Self { pixels: vec![Rgb565::BLACK; usize::from(SCREEN.w) * usize::from(SCREEN.h)] }
    }

    /// Copies `rect` of the canvas to the same place on the display.
    pub fn flush(&self, display: &mut Display, rect: Rect) -> Result<(), EspError> {
        let stride = usize::from(SCREEN.w);
        let (x, w) = (usize::from(rect.x), usize::from(rect.w));
        display.draw_with(rect.x, rect.y, rect.w, rect.h, |first_row, band| {
            for (i, dst_row) in band.chunks_exact_mut(w).enumerate() {
                let y = usize::from(rect.y + first_row) + i;
                dst_row.copy_from_slice(&self.pixels[y * stride + x..][..w]);
            }
        })
    }
}

impl OriginDimensions for Canvas {
    fn size(&self) -> Size {
        Size::new(SCREEN.w.into(), SCREEN.h.into())
    }
}

impl DrawTarget for Canvas {
    type Color = EgRgb565;
    type Error = Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Infallible>
    where
        I: IntoIterator<Item = Pixel<EgRgb565>>,
    {
        let (w, h) = (i32::from(SCREEN.w), i32::from(SCREEN.h));
        for Pixel(p, color) in pixels {
            if (0..w).contains(&p.x) && (0..h).contains(&p.y) {
                self.pixels[(p.y * w + p.x) as usize] = Rgb565::from_rgb565(RawU16::from(color).into_inner());
            }
        }
        Ok(())
    }
}

/// Placeholder menu entries for the sidebar.
const MENU: [&str; 4] = ["PRO", "FX", "IMG", "SET"];

/// Width of the profile-name area at the left of the bottom bar.
const PROFILE_NAME_W: i32 = 100;

/// Draws everything into `canvas`. The viewfinder region is left as background (it
/// serves as the letterbox around previews smaller than the viewfinder).
pub fn draw_chrome(canvas: &mut Canvas, selected: Option<usize>, profile: &Profile, group: &[Param]) {
    let _ = canvas.clear(BG);
    draw_sidebar(canvas, selected);
    draw_bottom_bar(canvas, profile, group, None);
}

/// Sidebar menu entry under screen point (`x`, `y`), if any.
pub fn sidebar_hit(x: u16, y: u16) -> Option<usize> {
    if !SIDEBAR.contains(x, y) {
        return None;
    }
    let pitch = SIDEBAR.h / MENU.len() as u16;
    Some(usize::from((y - SIDEBAR.y) / pitch).min(MENU.len() - 1))
}

pub fn menu_name(index: usize) -> &'static str {
    MENU[index]
}

/// Redraws the sidebar with `selected` highlighted.
pub fn draw_sidebar(canvas: &mut Canvas, selected: Option<usize>) {
    let _ = to_eg(SIDEBAR).into_styled(PrimitiveStyle::with_fill(PANEL)).draw(canvas);
    let label = MonoTextStyle::new(&FONT_7X13_BOLD, TEXT);
    let button = PrimitiveStyleBuilder::new().stroke_color(OUTLINE).stroke_width(2).build();
    let selected_button = PrimitiveStyleBuilder::new()
        .stroke_color(ACCENT)
        .stroke_width(3)
        .fill_color(EgRgb565::new(10, 8, 2))
        .build();
    let pitch = i32::from(SIDEBAR.h) / MENU.len() as i32;
    for (i, name) in MENU.iter().enumerate() {
        let center = Point::new(i32::from(SIDEBAR.w) / 2, pitch * i as i32 + pitch / 2);
        let _ = RoundedRectangle::with_equal_corners(
            Rectangle::with_center(center, Size::new(48, 48)),
            Size::new(8, 8),
        )
        .into_styled(if selected == Some(i) { selected_button } else { button })
        .draw(canvas);
        let _ = Text::with_alignment(name, center + Point::new(0, 4), label, Alignment::Center).draw(canvas);
    }
}

/// Redraws the bottom bar: active profile name, then a slider per setting in `group`.
/// `active` highlights the slider being dragged.
pub fn draw_bottom_bar(canvas: &mut Canvas, profile: &Profile, group: &[Param], active: Option<usize>) {
    let _ = to_eg(BOTTOM_BAR).into_styled(PrimitiveStyle::with_fill(PANEL)).draw(canvas);
    let label = MonoTextStyle::new(&FONT_6X10, TEXT);
    let dimmed = MonoTextStyle::new(&FONT_6X10, OUTLINE);
    let title = MonoTextStyle::new(&FONT_7X13_BOLD, ACCENT);
    let top = i32::from(BOTTOM_BAR.y);

    let name_left = i32::from(BOTTOM_BAR.x) + 10;
    let _ = Text::new(&profile.name, Point::new(name_left, top + 26), title).draw(canvas);
    let size = format!("{}x{}", profile.output.width, profile.output.height);
    let _ = Text::new(&size, Point::new(name_left, top + 42), label).draw(canvas);

    for (i, param) in group.iter().enumerate().take(SLIDER_SLOTS) {
        let track = slider_track(i);
        let Some(value) = param.get(profile) else {
            // Not applicable to this profile (e.g. dither strength on a full-colour profile).
            let _ = Text::new(&format!("{} n/a", param.label), Point::new(track.x, top + 22), dimmed).draw(canvas);
            continue;
        };
        let style = if active == Some(i) { title } else { label };
        let _ = Text::new(&format!("{} {value}", param.label), Point::new(track.x, top + 22), style).draw(canvas);
        let _ = track.into_styled(PrimitiveStyle::with_fill(OUTLINE)).draw(canvas);
        // Fill from the neutral point (0, or the minimum for all-positive ranges) to the value.
        let x_at = |v: i32| track.x + (param.fraction(v) * track.w as f32) as i32;
        let (a, b) = (x_at(0.max(param.min)), x_at(value));
        let fill = Rectangle::new(Point::new(a.min(b), track.y), Size::new((a - b).unsigned_abs().max(2), track.h));
        let _ = fill.into_styled(PrimitiveStyle::with_fill(ACCENT)).draw(canvas);
        if active == Some(i) {
            let knob = Rectangle::with_center(Point::new(b, track.y + 3), Size::new(6, 16));
            let _ = knob.into_styled(PrimitiveStyle::with_fill(TEXT)).draw(canvas);
        }
    }
}

/// Number of sliders that fit in the bottom bar.
pub const SLIDER_SLOTS: usize = 3;

/// The visible track of slider slot `i`.
fn slider_track(i: usize) -> SliderTrack {
    let slot_w = (i32::from(BOTTOM_BAR.w) - PROFILE_NAME_W) / SLIDER_SLOTS as i32;
    let x = i32::from(BOTTOM_BAR.x) + PROFILE_NAME_W + slot_w * i as i32 + 8;
    SliderTrack { x, y: i32::from(BOTTOM_BAR.y) + 36, w: (slot_w - 16) as u32, h: 6 }
}

#[derive(Clone, Copy)]
struct SliderTrack {
    x: i32,
    y: i32,
    w: u32,
    h: u32,
}

impl SliderTrack {
    fn into_styled(self, style: PrimitiveStyle<EgRgb565>) -> impl Drawable<Color = EgRgb565> {
        Rectangle::new(Point::new(self.x, self.y), Size::new(self.w, self.h)).into_styled(style)
    }
}

/// Slider slot under a touch at (`x`, `y`), if any. The whole slot column of the
/// bottom bar (label and track) counts, so it's easy to grab.
pub fn slider_hit(x: u16, y: u16, group_len: usize) -> Option<usize> {
    if !BOTTOM_BAR.contains(x, y) {
        return None;
    }
    (0..group_len.min(SLIDER_SLOTS)).find(|&i| {
        let t = slider_track(i);
        (t.x - 8..t.x + t.w as i32 + 8).contains(&i32::from(x))
    })
}

/// Position of screen `x` along slider `i`'s track, 0.0..=1.0 (clamped, so dragging
/// past either end pins the value).
pub fn slider_fraction(i: usize, x: u16) -> f32 {
    let t = slider_track(i);
    ((i32::from(x) - t.x) as f32 / t.w as f32).clamp(0.0, 1.0)
}

fn to_eg(r: Rect) -> Rectangle {
    Rectangle::new(Point::new(r.x.into(), r.y.into()), Size::new(r.w.into(), r.h.into()))
}
