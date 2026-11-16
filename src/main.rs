mod camera;
// Parts of the display API (draw, other orientations) have no callers yet.
#[allow(dead_code)]
mod display;
mod scaler;
mod ui;

use std::error::Error;
use std::time::{Duration, Instant};

use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::sys::EspError;

use camera::Camera;
use display::{Display, DisplayPins, Orientation, Rgb565};
use scaler::{FrameBuffer, Rotation, Scaler, Transform};
use ui::{Canvas, VIEWFINDER};

/// Maps the sensor's image onto the landscape display. The OV5647 is mounted 90° off
/// from the panel on this board. No mirror: the camera faces away from the viewer
/// (verified with printed text). If you ever add a mirror, rotation direction flips,
/// so change both together.
const VIEW_TRANSFORM: Transform = Transform {
    rotation: Rotation::Ccw90,
    mirror_x: false,
};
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

    // Camera sensor control (SCCB/I2C) is on GPIO8 (SCL) / GPIO7 (SDA).
    let mut camera = Camera::new(p.i2c0, p.pins.gpio8, p.pins.gpio7)?;
    log::info!("Camera streaming: {}x{} RGB565", camera.width(), camera.height());

    // Static controls around the viewfinder; drawn once for now.
    let mut canvas = Canvas::new();
    ui::draw_chrome(&mut canvas);
    canvas.flush(&mut display, ui::SCREEN)?;

    let mut scaler = Scaler::new()?;
    let mut view = FrameBuffer::new(VIEWFINDER.w.into(), VIEWFINDER.h.into())?;
    let vf = VIEWFINDER;

    let mut stats = Stats::default();
    loop {
        let t0 = Instant::now();
        let frame = camera.capture()?;
        let t1 = Instant::now();
        scaler.cover(frame.bytes(), frame.width(), frame.height(), &mut view, VIEW_TRANSFORM)?;
        drop(frame); // hand the buffer back to the camera as soon as possible
        let t2 = Instant::now();
        // The ISP writes native-endian RGB565; the panel wants big-endian. Convert
        // while copying each band into the display's DMA strip.
        display.draw_with(vf.x, vf.y, vf.w, vf.h, |first_row, band| {
            let start = usize::from(first_row) * usize::from(vf.w);
            for (dst, &src) in band.iter_mut().zip(&view[start..]) {
                *dst = Rgb565::from_rgb565(src);
            }
        })?;
        stats.record(t1 - t0, t2 - t1, t2.elapsed());
    }
}

/// Rolling viewfinder timing, logged every [`STATS_INTERVAL`].
struct Stats {
    since: Instant,
    frames: u32,
    wait: Duration,
    scale: Duration,
    draw: Duration,
}

impl Default for Stats {
    fn default() -> Self {
        Self { since: Instant::now(), frames: 0, wait: Duration::ZERO, scale: Duration::ZERO, draw: Duration::ZERO }
    }
}

impl Stats {
    fn record(&mut self, wait: Duration, scale: Duration, draw: Duration) {
        self.frames += 1;
        self.wait += wait;
        self.scale += scale;
        self.draw += draw;
        let elapsed = self.since.elapsed();
        if elapsed >= STATS_INTERVAL {
            let avg = |d: Duration| d.as_secs_f32() * 1000.0 / self.frames as f32;
            log::info!(
                "viewfinder: {:.1} fps | wait {:.1} ms, scale {:.1} ms, draw {:.1} ms",
                self.frames as f32 / elapsed.as_secs_f32(),
                avg(self.wait),
                avg(self.scale),
                avg(self.draw),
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
