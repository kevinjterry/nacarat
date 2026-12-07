mod camera;
// Parts of the display API (draw, other orientations) have no callers yet.
#[allow(dead_code)]
mod display;
mod i2c;
mod input;
mod scaler;
mod shutter;
mod storage;
mod touch;
mod ui;
mod viewfinder;

use std::error::Error;
use std::time::{Duration, Instant};

use esp_idf_svc::hal::cpu::Core;
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::hal::task::thread::ThreadSpawnConfiguration;
use esp_idf_svc::sys::EspError;

use camera::Camera;
use display::{Display, DisplayPins, Orientation, Rgb565};
use i2c::I2cBus;
use input::Input;
use nacarat_pipeline::{params, Helpers, Image, Param, Pipeline, Profile};
use scaler::{FrameBuffer, Rotation, Scaler, Transform};
use shutter::{Button, Shutter};
use storage::Storage;
use touch::Touch;
use ui::Canvas;
use viewfinder::{StepTimes, Viewfinder};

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
/// How long a status message replaces the profile name in the bottom bar.
const STATUS_TIME: Duration = Duration::from_millis(1500);
/// Minimum time the shutter blink (black + logo) stays up, even if capture is faster.
const BLINK_MIN: Duration = Duration::from_millis(300);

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
    log::info!(
        "Display initialised: {}x{}",
        display.width(),
        display.height()
    );

    // Test pattern doubles as a splash screen while the camera starts.
    draw_color_bars(&mut display)?;
    display.set_brightness(100)?;

    // Shared I2C bus (SDA GPIO7, SCL GPIO8): camera SCCB + touch controller.
    // Leaked: it lives for the whole program and the input thread needs 'static.
    let i2c: &'static I2cBus =
        Box::leak(Box::new(I2cBus::new(p.i2c0, p.pins.gpio7, p.pins.gpio8)?));
    let touch = Touch::new(i2c, p.pins.gpio29)?;
    let shutter = Shutter::new(i2c, p.pins.gpio35)?;
    let mut camera = Camera::new(i2c)?;
    // Photos need a card; the viewfinder works without one.
    let mut storage = Storage::mount()
        .inspect_err(|e| log::warn!("microSD not mounted ({e}); photos can't be saved"))
        .ok();
    // Card palettes join the built-ins in the PAL list (must happen before first use).
    if let Some(storage) = &storage {
        let extra = storage.load_palettes();
        let count = extra.len();
        nacarat_pipeline::palettes::install(extra);
        log::info!("{count} palette(s) loaded from microSD");
    }
    log::info!(
        "Camera streaming: {}x{} RGB565",
        camera.width(),
        camera.height()
    );

    // Working copies of the presets; slider edits persist while cycling profiles.
    let mut presets = Profile::presets();
    let mut profile_index = 0;
    let mut pipeline = Pipeline::new(presets[profile_index].clone());
    let mut viewfinder = Viewfinder::new(pipeline.profile().output)?;
    log::info!(
        "Profile: {} (preview {})",
        pipeline.profile().name,
        viewfinder.describe()
    );

    let mut canvas = Canvas::new();
    let mut selected = Some(MENU_IMAGE);
    let mut group: &[Param] = params::TONE;
    ui::draw_chrome(&mut canvas, selected, pipeline.profile(), group);
    canvas.flush(&mut display, ui::SCREEN)?;

    let mut scaler = Scaler::new()?;
    let mut stats = Stats::default();
    let logo = ui::logo();
    let mut status: Option<([String; 2], Instant)> = None;
    let inputs = input::spawn(touch, shutter)?;
    // Image processing is split between this thread (core 0) and a helper pinned to
    // core 1, started once and reused for every frame.
    ThreadSpawnConfiguration {
        pin_to_core: Some(Core::Core1),
        ..Default::default()
    }
    .set()?;
    let helpers = Helpers::spawn(1)?;
    ThreadSpawnConfiguration::default().set()?;
    let mut dragging: Option<usize> = None;
    let mut press_start = Instant::now();
    // Slider and release time of the last short tap, for double-tap detection.
    let mut last_tap: Option<(usize, Instant)> = None;
    loop {
        let mut redraw_bar = false;
        let mut shot: Option<Button> = None;
        // Everything since the last frame. Consecutive moves collapse to the latest.
        let mut events: Vec<Input> = Vec::new();
        for event in inputs.try_iter() {
            if matches!(
                (event, events.last()),
                (Input::Move(_), Some(Input::Move(_)))
            ) {
                events.pop();
            }
            events.push(event);
        }
        for event in events {
            match event {
                Input::Press(pt, now) => {
                    if let Some(hit) = ui::sidebar_hit(pt.x, pt.y) {
                        match hit {
                            MENU_PROFILE => {
                                profile_index = (profile_index + 1) % presets.len();
                                activate(
                                    &presets[profile_index],
                                    &mut pipeline,
                                    &mut viewfinder,
                                    &canvas,
                                    &mut display,
                                )?;
                            }
                            MENU_EFFECT | MENU_IMAGE => {
                                group = if hit == MENU_EFFECT {
                                    params::EFFECT
                                } else {
                                    params::TONE
                                };
                                selected = Some(hit);
                                ui::draw_sidebar(&mut canvas, selected);
                                canvas.flush(&mut display, ui::SIDEBAR)?;
                            }
                            _ => log::info!("menu: {} (not implemented)", ui::menu_name(hit)),
                        }
                        redraw_bar = true;
                    } else if ui::size_hit(pt.x, pt.y) {
                        // Tap the size under the profile name: step to the next resolution.
                        let profile = &mut presets[profile_index];
                        profile.output = profile.output.next();
                        activate(
                            profile,
                            &mut pipeline,
                            &mut viewfinder,
                            &canvas,
                            &mut display,
                        )?;
                        redraw_bar = true;
                    } else if let Some(i) = ui::slider_hit(pt.x, pt.y, group.len()) {
                        let param = &group[i];
                        let profile = &mut presets[profile_index];
                        if param.get(profile).is_some() {
                            if last_tap.is_some_and(|(j, t)| j == i && now - t < DOUBLE_TAP) {
                                edit(profile, &mut pipeline, param, param.default);
                                last_tap = None;
                            } else {
                                dragging = Some(i);
                                press_start = now;
                                edit(
                                    profile,
                                    &mut pipeline,
                                    param,
                                    param.at_fraction(ui::slider_fraction(i, group.len(), pt.x)),
                                );
                            }
                            redraw_bar = true;
                        }
                    }
                }
                // Finger held: follow it along the slider being dragged.
                Input::Move(pt) => {
                    if let Some(i) = dragging {
                        let param = &group[i];
                        let value = param.at_fraction(ui::slider_fraction(i, group.len(), pt.x));
                        redraw_bar = edit(&mut presets[profile_index], &mut pipeline, param, value);
                    }
                }
                // Released. A short press on a slider is a tap (half of a double-tap).
                Input::Release(at) => {
                    if let Some(i) = dragging.take() {
                        last_tap = (at - press_start < TAP_MAX).then_some((i, at));
                        redraw_bar = true;
                    }
                }
                Input::Shutter(button) => shot = shot.or(Some(button)),
            }
        }
        if status
            .as_ref()
            .is_some_and(|(_, since)| since.elapsed() >= STATUS_TIME)
        {
            status = None;
            redraw_bar = true;
        }
        if redraw_bar {
            ui::draw_bottom_bar(
                &mut canvas,
                pipeline.profile(),
                group,
                dragging,
                status.as_ref().map(|(s, _)| s),
            );
            canvas.flush(&mut display, ui::BOTTOM_BAR)?;
        }

        if let Some(button) = shot {
            viewfinder.fill(&mut display, Rgb565::BLACK)?;
            viewfinder.draw_centred(&mut display, &logo)?;
            let start = Instant::now();
            let label = match button {
                Button::Boot => "BOOT",
                Button::Power => "PWR",
            };
            match take_photo(
                &mut camera,
                &mut scaler,
                &pipeline,
                &helpers,
                storage.as_mut(),
            ) {
                Ok(path) => {
                    log::info!(
                        "{label}: saved {} in {} ms",
                        path.display(),
                        start.elapsed().as_millis()
                    );
                    let name = path
                        .file_stem()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                    status = Some(([name, label.into()], Instant::now()));
                }
                Err(e) => {
                    log::error!("{label}: photo failed: {e}");
                    status = Some((["Not saved".into(), e.to_string()], Instant::now()));
                }
            }
            std::thread::sleep(BLINK_MIN.saturating_sub(start.elapsed()));
            ui::draw_bottom_bar(
                &mut canvas,
                pipeline.profile(),
                group,
                dragging,
                status.as_ref().map(|(s, _)| s),
            );
            canvas.flush(&mut display, ui::BOTTOM_BAR)?;
        }

        let step = viewfinder.step(&pipeline, &helpers, &mut display, |buf| {
            let frame = camera.capture()?;
            scaler.cover(
                frame.bytes(),
                frame.width(),
                frame.height(),
                buf,
                VIEW_TRANSFORM,
            )?;
            Ok(())
        })?;
        stats.record(&step);
    }
}

/// Captures a fresh frame, renders it at the profile's full output size and saves it.
fn take_photo(
    camera: &mut Camera,
    scaler: &mut Scaler,
    pipeline: &Pipeline,
    helpers: &Helpers,
    storage: Option<&mut Storage>,
) -> Result<std::path::PathBuf, Box<dyn Error>> {
    let storage = storage.ok_or("no microSD card")?;
    let out = pipeline.profile().output;
    let mut scaled = FrameBuffer::new(out.width, out.height)?;
    let frame = camera.capture()?;
    scaler.cover(
        frame.bytes(),
        frame.width(),
        frame.height(),
        &mut scaled,
        VIEW_TRANSFORM,
    )?;
    drop(frame);
    let mut image = Image::new(out.width, out.height);
    pipeline.process_rgb565(&scaled, &mut image, helpers);
    Ok(storage.save_photo(&image, pipeline.profile())?)
}

/// Makes `profile` live: updates the pipeline, resizes the preview and clears the
/// old letterbox.
fn activate(
    profile: &Profile,
    pipeline: &mut Pipeline,
    viewfinder: &mut Viewfinder,
    canvas: &Canvas,
    display: &mut Display,
) -> Result<(), EspError> {
    timed_set_profile(pipeline, profile.clone());
    *viewfinder = Viewfinder::new(profile.output)?;
    log::info!(
        "Profile: {} {}x{} (preview {})",
        profile.name,
        profile.output.width,
        profile.output.height,
        viewfinder.describe()
    );
    canvas.flush(display, ui::VIEWFINDER)
}

/// Sets `param` on `profile` and pushes the result to `pipeline`. Returns whether
/// anything changed.
fn edit(profile: &mut Profile, pipeline: &mut Pipeline, param: &Param, value: i32) -> bool {
    let changed = param.set(profile, value);
    if changed {
        timed_set_profile(pipeline, profile.clone());
    }
    changed
}

/// Applies `profile`, logging when that's slow (e.g. building a palette table).
fn timed_set_profile(pipeline: &mut Pipeline, profile: Profile) {
    let start = Instant::now();
    pipeline.set_profile(profile);
    let took = start.elapsed();
    if took >= Duration::from_millis(20) {
        log::info!("profile update took {} ms", took.as_millis());
    }
}

/// Rolling viewfinder timing, logged every [`STATS_INTERVAL`].
struct Stats {
    since: Instant,
    frames: u32,
    /// Accumulated: draw + next frame, this core's band, the helper's band.
    times: [Duration; 3],
    /// Accumulated share of rows processed on this core.
    share: f32,
}

impl Default for Stats {
    fn default() -> Self {
        Self {
            since: Instant::now(),
            frames: 0,
            times: [Duration::ZERO; 3],
            share: 0.0,
        }
    }
}

impl Stats {
    fn record(&mut self, step: &StepTimes) {
        self.frames += 1;
        let split = &step.split;
        for (total, d) in self
            .times
            .iter_mut()
            .zip([split.alongside, split.top, split.helper])
        {
            *total += d;
        }
        self.share += step.top_rows as f32 / step.height.max(1) as f32;
        let elapsed = self.since.elapsed();
        if elapsed >= STATS_INTERVAL {
            let n = self.frames as f32;
            let [alongside, here, helper] = self.times.map(|d| d.as_secs_f32() * 1000.0 / n);
            log::info!(
                "viewfinder: {:.1} fps | draw + next frame {alongside:.1} ms, then {here:.1} ms on {:.0}% of rows; helper {helper:.1} ms",
                n / elapsed.as_secs_f32(),
                self.share * 100.0 / n,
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
        let width = if i == COLORS.len() - 1 {
            w - x
        } else {
            bar_width
        };
        display.fill_rect(x, 0, width, h, color)?;
    }
    display.fill_rect(0, 0, 32, 32, Rgb565::WHITE)?;
    Ok(())
}
