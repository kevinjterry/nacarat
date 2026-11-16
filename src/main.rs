mod camera;
// Parts of the display API (draw, other orientations) have no callers yet.
#[allow(dead_code)]
mod display;
mod i2c;
mod scaler;
mod touch;
mod ui;
mod viewfinder;

use std::error::Error;
use std::time::{Duration, Instant};

use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::sys::EspError;

use camera::Camera;
use display::{Display, DisplayPins, Orientation, Rgb565};
use nacarat_pipeline::{Pipeline, Profile};
use i2c::I2cBus;
use touch::Touch;
use scaler::{Rotation, Scaler, Transform};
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
/// Sidebar entry that cycles through profiles.
const MENU_PROFILE: usize = 0;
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
    let mut camera = Camera::new(&i2c)?;
    log::info!("Camera streaming: {}x{} RGB565", camera.width(), camera.height());

    let presets = Profile::presets();
    let mut profile_index = 0;
    let mut pipeline = Pipeline::new(presets[profile_index].clone());
    let mut viewfinder = Viewfinder::new(pipeline.profile().output)?;
    log::info!("Profile: {} (preview {})", pipeline.profile().name, viewfinder.describe());

    let mut canvas = Canvas::new();
    let mut selected = None;
    ui::draw_chrome(&mut canvas, selected, pipeline.profile());
    canvas.flush(&mut display, ui::SCREEN)?;

    let mut scaler = Scaler::new()?;
    let mut stats = Stats::default();
    let mut was_touching = false;
    loop {
        // Act on new presses only (not while a finger is held down).
        let point = touch.read().unwrap_or_else(|e| {
            log::warn!("touch read failed: {e}");
            None
        });
        if let (Some(pt), false) = (point, was_touching) {
            match ui::sidebar_hit(pt.x, pt.y) {
                Some(MENU_PROFILE) => {
                    profile_index = (profile_index + 1) % presets.len();
                    pipeline.set_profile(presets[profile_index].clone());
                    viewfinder = Viewfinder::new(pipeline.profile().output)?;
                    log::info!("Profile: {} (preview {})", pipeline.profile().name, viewfinder.describe());
                    ui::draw_bottom_bar(&mut canvas, pipeline.profile());
                    canvas.flush(&mut display, ui::BOTTOM_BAR)?;
                    canvas.flush(&mut display, ui::VIEWFINDER)?; // clear the old letterbox
                }
                Some(hit) if Some(hit) != selected => {
                    log::info!("menu: {}", ui::menu_name(hit));
                    selected = Some(hit);
                    ui::draw_sidebar(&mut canvas, selected);
                    canvas.flush(&mut display, ui::SIDEBAR)?;
                }
                _ => {}
            }
        }
        was_touching = point.is_some();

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
