mod camera;
// Parts of the display API (draw, other orientations) have no callers yet.
#[allow(dead_code)]
mod display;
mod i2c;
mod scaler;
mod shutter;
mod storage;
mod touch;
mod ui;
mod viewfinder;

use std::error::Error;
use std::time::{Duration, Instant};

use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::sys::EspError;

use camera::Camera;
use display::{Display, DisplayPins, Orientation, Rgb565};
use nacarat_pipeline::{params, Image, Param, Pipeline, Profile};
use i2c::I2cBus;
use touch::Touch;
use scaler::{FrameBuffer, Rotation, Scaler, Transform};
use shutter::Shutter;
use storage::Storage;
use ui::Canvas;
use viewfinder::Viewfinder;

/// Maps the sensor's image onto the landscape display. The OV5647 is mounted 90° off
/// from the panel on this board. No mirror: the camera faces away from the viewer
/// (verified with printed text). If you ever add a mirror, rotation direction flips,
/// so change both together.
const VIEW_TRANSFORM: Transform = Transform {
    rotation: Rotation::Ccw90,
    mirror_x: false,
};
/// Sidebar entries (see `ui::MENU`).
const MENU_PROFILE: usize = 0;
const MENU_EFFECT: usize = 1;
const MENU_IMAGE: usize = 2;
const MENU_SETTINGS: usize = 3;
/// How long a just-taken photo stays on screen in `Feedback::Review`.
const REVIEW_TIME: Duration = Duration::from_millis(1000);
/// How long a status message replaces the profile name in the bottom bar.
const STATUS_TIME: Duration = Duration::from_millis(1500);
/// Minimum time the Blink feedback (black + logo) stays up, even if capture is faster.
const BLINK_MIN: Duration = Duration::from_millis(300);
/// Amber, matching the UI accent.
const REVIEW_BORDER: Rgb565 = Rgb565::new(224, 160, 32);

/// What the viewfinder does when a photo is taken. SET switches between them;
/// Blink is the default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Feedback {
    /// Freeze the saved photo on screen briefly, framed in amber.
    Review,
    /// Black out the viewfinder (with the logo in the centre) while capturing.
    Blink,
}

/// A press shorter than this counts as a tap (not a drag).
const TAP_MAX: Duration = Duration::from_millis(250);
/// Two taps on the same slider within this window reset it to its default.
const DOUBLE_TAP: Duration = Duration::from_millis(400);
/// How often to log viewfinder timing.
const STATS_INTERVAL: Duration = Duration::from_secs(2);

fn main() -> Result<(), Box<dyn Error>> {
    // It is necessary to call this function once. Otherwise, some patches to the runtime
    // implemented by esp-idf-sys might not link properly. See https://github.com/esp-rs/esp-idf-template/issues/71
    esp_idf_svc::sys::link_patches();

    // Bind the log crate to the ESP Logging facilities
    esp_idf_svc::log::EspLogger::initialize_default();

    let p = Peripherals::take()?;

    // Waveshare ESP32-P4-WIFI6-Touch-LCD-3.5 display wiring (from Waveshare BSP v2.0.2).
    let mut display = Display::new(
        p.spi2,
        DisplayPins {
            sclk: p.pins.gpio21,
            mosi: p.pins.gpio20,
            cs: p.pins.gpio23,
            dc: p.pins.gpio26,
            reset: p.pins.gpio27,
            backlight: p.pins.gpio28,
        },
        p.ledc.channel0,
        p.ledc.timer0,
        Orientation::Landscape,
    )?;
    log::info!("Display initialised: {}x{}", display.width(), display.height());

    // Test pattern doubles as a splash screen while the camera starts.
    draw_color_bars(&mut display)?;
    display.set_brightness(100)?;

    // Shared I2C bus (SDA GPIO7, SCL GPIO8): camera SCCB + touch controller.
    let i2c = I2cBus::new(p.i2c0, p.pins.gpio7, p.pins.gpio8)?;
    let mut touch = Touch::new(&i2c, p.pins.gpio29)?;
    let mut shutter = Shutter::new(&i2c, p.pins.gpio35)?;
    let mut camera = Camera::new(&i2c)?;
    // Photos need a card; the viewfinder works without one.
    let mut storage = Storage::mount()
        .inspect_err(|e| log::warn!("microSD not mounted ({e}); photos can't be saved"))
        .ok();
    log::info!("Camera streaming: {}x{} RGB565", camera.width(), camera.height());

    // Working copies of the presets; slider edits persist while cycling profiles.
    let mut presets = Profile::presets();
    let mut profile_index = 0;
    let mut pipeline = Pipeline::new(presets[profile_index].clone());
    let mut viewfinder = Viewfinder::new(pipeline.profile().output)?;
    log::info!("Profile: {} (preview {})", pipeline.profile().name, viewfinder.describe());

    let mut canvas = Canvas::new();
    let mut selected = Some(MENU_IMAGE);
    let mut group: &[Param] = params::TONE;
    ui::draw_chrome(&mut canvas, selected, pipeline.profile(), group);
    canvas.flush(&mut display, ui::SCREEN)?;

    let mut scaler = Scaler::new()?;
    let mut stats = Stats::default();
    let mut feedback = Feedback::Blink;
    let logo = ui::logo();
    let mut review_until: Option<Instant> = None;
    let mut status: Option<([String; 2], Instant)> = None;
    let mut was_touching = false;
    let mut dragging: Option<usize> = None;
    let mut press_start = Instant::now();
    // Slider and release time of the last short tap, for double-tap detection.
    let mut last_tap: Option<(usize, Instant)> = None;
    loop {
        let point = touch.read().unwrap_or_else(|e| {
            log::warn!("touch read failed: {e}");
            None
        });
        let mut redraw_bar = false;
        match (point, was_touching) {
            // New press.
            (Some(pt), false) => {
                if let Some(hit) = ui::sidebar_hit(pt.x, pt.y) {
                    match hit {
                        MENU_PROFILE => {
                            profile_index = (profile_index + 1) % presets.len();
                            pipeline.set_profile(presets[profile_index].clone());
                            viewfinder = Viewfinder::new(pipeline.profile().output)?;
                            log::info!("Profile: {} (preview {})", pipeline.profile().name, viewfinder.describe());
                            canvas.flush(&mut display, ui::VIEWFINDER)?; // clear the old letterbox
                        }
                        MENU_EFFECT | MENU_IMAGE => {
                            group = if hit == MENU_EFFECT { params::EFFECT } else { params::TONE };
                            selected = Some(hit);
                            ui::draw_sidebar(&mut canvas, selected);
                            canvas.flush(&mut display, ui::SIDEBAR)?;
                        }
                        MENU_SETTINGS => {
                            feedback = match feedback {
                                Feedback::Review => Feedback::Blink,
                                Feedback::Blink => Feedback::Review,
                            };
                            log::info!("shutter feedback: {feedback:?}");
                            status = Some((["Shutter".into(), format!("{feedback:?}")], Instant::now()));
                        }
                        _ => log::info!("menu: {} (not implemented)", ui::menu_name(hit)),
                    }
                    redraw_bar = true;
                } else if let Some(i) = ui::slider_hit(pt.x, pt.y, group.len()) {
                    let param = &group[i];
                    let profile = &mut presets[profile_index];
                    if param.get(profile).is_some() {
                        let now = Instant::now();
                        if last_tap.is_some_and(|(j, t)| j == i && now - t < DOUBLE_TAP) {
                            edit(profile, &mut pipeline, param, param.default);
                            last_tap = None;
                        } else {
                            dragging = Some(i);
                            press_start = now;
                            edit(profile, &mut pipeline, param, param.at_fraction(ui::slider_fraction(i, pt.x)));
                        }
                        redraw_bar = true;
                    }
                }
            }
            // Finger held: follow it along the slider being dragged.
            (Some(pt), true) => {
                if let Some(i) = dragging {
                    let param = &group[i];
                    let value = param.at_fraction(ui::slider_fraction(i, pt.x));
                    redraw_bar = edit(&mut presets[profile_index], &mut pipeline, param, value);
                }
            }
            // Released. A short press on a slider is a tap (half of a double-tap).
            (None, true) => {
                if let Some(i) = dragging.take() {
                    last_tap = (press_start.elapsed() < TAP_MAX).then(|| (i, Instant::now()));
                    redraw_bar = true;
                }
            }
            (None, false) => {}
        }
        was_touching = point.is_some();
        if status.as_ref().is_some_and(|(_, since)| since.elapsed() >= STATUS_TIME) {
            status = None;
            redraw_bar = true;
        }
        if redraw_bar {
            ui::draw_bottom_bar(&mut canvas, pipeline.profile(), group, dragging, status.as_ref().map(|(s, _)| s));
            canvas.flush(&mut display, ui::BOTTOM_BAR)?;
        }

        if let Some(button) = shutter.poll() {
            if feedback == Feedback::Blink {
                viewfinder.fill(&mut display, Rgb565::BLACK)?;
                viewfinder.draw_centred(&mut display, &logo)?;
            }
            let start = Instant::now();
            let label = match button {
                shutter::Button::Boot => "BOOT",
                shutter::Button::Power => "PWR",
            };
            match take_photo(&mut camera, &mut scaler, &pipeline, storage.as_mut()) {
                Ok((path, photo)) => {
                    log::info!("{label}: saved {} in {} ms", path.display(), start.elapsed().as_millis());
                    let name = path.file_stem().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                    status = Some(([name, label.into()], Instant::now()));
                    if feedback == Feedback::Review {
                        viewfinder.show_still(&photo, &mut display, REVIEW_BORDER)?;
                        review_until = Some(Instant::now() + REVIEW_TIME);
                    }
                }
                Err(e) => {
                    log::error!("{label}: photo failed: {e}");
                    status = Some((["Not saved".into(), e.to_string()], Instant::now()));
                }
            }
            if feedback == Feedback::Blink {
                std::thread::sleep(BLINK_MIN.saturating_sub(start.elapsed()));
            }
            ui::draw_bottom_bar(&mut canvas, pipeline.profile(), group, dragging, status.as_ref().map(|(s, _)| s));
            canvas.flush(&mut display, ui::BOTTOM_BAR)?;
        }

        // While reviewing a photo, keep it on screen (touch and buttons stay live).
        if let Some(until) = review_until {
            if Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
            review_until = None;
            canvas.flush(&mut display, ui::VIEWFINDER)?; // remove the border
        }

        let t0 = Instant::now();
        let frame = camera.capture()?;
        let t1 = Instant::now();
        viewfinder.scale(&mut scaler, frame.bytes(), frame.width(), frame.height(), VIEW_TRANSFORM)?;
        drop(frame); // hand the buffer back to the camera as soon as possible
        let t2 = Instant::now();
        viewfinder.process(&pipeline);
        let t3 = Instant::now();
        viewfinder.draw(&mut display)?;
        stats.record([t1 - t0, t2 - t1, t3 - t2, t3.elapsed()]);
    }
}

/// Captures a fresh frame, renders it at the profile's full output size and saves it.
fn take_photo(
    camera: &mut Camera,
    scaler: &mut Scaler,
    pipeline: &Pipeline,
    storage: Option<&mut Storage>,
) -> Result<(std::path::PathBuf, Image), Box<dyn Error>> {
    let storage = storage.ok_or("no microSD card")?;
    let out = pipeline.profile().output;
    let mut scaled = FrameBuffer::new(out.width, out.height)?;
    let frame = camera.capture()?;
    scaler.cover(frame.bytes(), frame.width(), frame.height(), &mut scaled, VIEW_TRANSFORM)?;
    drop(frame);
    let mut image = Image::new(out.width, out.height);
    image.load_rgb565(&scaled);
    pipeline.process(&mut image);
    let path = storage.save_photo(&image, pipeline.profile())?;
    Ok((path, image))
}

/// Sets `param` on `profile` and pushes the result to `pipeline`. Returns whether
/// anything changed.
fn edit(profile: &mut Profile, pipeline: &mut Pipeline, param: &Param, value: i32) -> bool {
    let changed = param.set(profile, value);
    if changed {
        pipeline.set_profile(profile.clone());
    }
    changed
}

/// Rolling viewfinder timing, logged every [`STATS_INTERVAL`].
struct Stats {
    since: Instant,
    frames: u32,
    /// Accumulated time per stage: wait for frame, PPA scale, pipeline, draw.
    stages: [Duration; 4],
}

impl Default for Stats {
    fn default() -> Self {
        Self { since: Instant::now(), frames: 0, stages: [Duration::ZERO; 4] }
    }
}

impl Stats {
    fn record(&mut self, stages: [Duration; 4]) {
        self.frames += 1;
        for (total, d) in self.stages.iter_mut().zip(stages) {
            *total += d;
        }
        let elapsed = self.since.elapsed();
        if elapsed >= STATS_INTERVAL {
            let [wait, scale, process, draw] =
                self.stages.map(|d| d.as_secs_f32() * 1000.0 / self.frames as f32);
            log::info!(
                "viewfinder: {:.1} fps | wait {wait:.1} ms, scale {scale:.1} ms, pipeline {process:.1} ms, draw {draw:.1} ms",
                self.frames as f32 / elapsed.as_secs_f32(),
            );
            *self = Self::default();
        }
    }
}

/// Eight vertical bars, left to right: red, green, blue, yellow, magenta, cyan, white,
/// black. A white square marks the top-left corner so orientation and mirroring are
/// easy to check.
fn draw_color_bars(display: &mut Display) -> Result<(), EspError> {
    const COLORS: [Rgb565; 8] = [
        Rgb565::RED,
        Rgb565::GREEN,
        Rgb565::BLUE,
        Rgb565::YELLOW,
        Rgb565::MAGENTA,
        Rgb565::CYAN,
        Rgb565::WHITE,
        Rgb565::BLACK,
    ];
    let (w, h) = (display.width(), display.height());
    let bar_width = w / COLORS.len() as u16;
    for (i, &color) in COLORS.iter().enumerate() {
        let x = i as u16 * bar_width;
        // Last bar absorbs any remainder so the full width is covered.
        let width = if i == COLORS.len() - 1 { w - x } else { bar_width };
        display.fill_rect(x, 0, width, h, color)?;
    }
    display.fill_rect(0, 0, 32, 32, Rgb565::WHITE)?;
    Ok(())
}
