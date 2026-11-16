// Parts of the display API (draw, other orientations) have no callers yet.
#[allow(dead_code)]
mod display;

use std::time::Instant;

use esp_idf_svc::hal::delay::FreeRtos;
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::sys::EspError;

use display::{Display, DisplayPins, Orientation, Rgb565};

fn main() -> Result<(), EspError> {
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

    // Baseline full-screen throughput; this bounds the viewfinder frame rate over SPI.
    let start = Instant::now();
    display.fill(Rgb565::BLACK)?;
    let ms = start.elapsed().as_secs_f32() * 1000.0;
    log::info!("Full-screen fill: {ms:.1} ms (~{:.0} fps)", 1000.0 / ms);

    draw_color_bars(&mut display)?;
    display.set_brightness(100)?;
    log::info!("Color bars drawn");

    loop {
        FreeRtos::delay_ms(1000);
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
