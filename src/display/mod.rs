//! Driver for the board's 3.5" 320x480 ST7796 IPS panel.
//!
//! Built directly on ESP-IDF's `esp_lcd` SPI panel IO (via the raw `esp_idf_svc::sys`
//! bindings) so pixel transfers go out over SPI DMA, with the panel-specific command
//! set implemented in Rust (see [`st7796`]). All `unsafe` is contained in this module.
//!
//! Draws are currently blocking: [`Display::draw`] returns once the DMA transfer has
//! completed, so the caller's buffer can never be freed or mutated mid-transfer.

mod st7796;

use core::ffi::c_void;
use core::ops::{Deref, DerefMut};
use core::ptr::NonNull;

use esp_idf_svc::hal::delay::FreeRtos;
use esp_idf_svc::hal::gpio::{Output, OutputPin, PinDriver};
use esp_idf_svc::hal::ledc::{
    config::TimerConfig, LedcChannel, LedcDriver, LedcTimer, LedcTimerDriver, LowSpeed, Resolution,
};
use esp_idf_svc::hal::spi::SpiAnyPins;
use esp_idf_svc::hal::units::FromValueType;
use esp_idf_svc::sys::{self, esp, EspError};

pub const NATIVE_WIDTH: u16 = 320;
pub const NATIVE_HEIGHT: u16 = 480;

/// SPI pixel clock used by Waveshare's BSP.
const PIXEL_CLOCK_HZ: u32 = 80_000_000;
const STRIP_LINES: usize = 40;
const TRANSFER_TIMEOUT_MS: u32 = 1000;

/// Panel orientation. Each variant is 90° from the previous one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Portrait,
    Landscape,
    PortraitFlipped,
    LandscapeFlipped,
}

impl Orientation {
    fn madctl(self) -> u8 {
        use st7796::*;
        MADCTL_BGR
            | match self {
                Orientation::Portrait => MADCTL_MX,
                Orientation::Landscape => MADCTL_MV,
                Orientation::PortraitFlipped => MADCTL_MY,
                Orientation::LandscapeFlipped => MADCTL_MX | MADCTL_MY | MADCTL_MV,
            }
    }

    fn size(self) -> (u16, u16) {
        match self {
            Orientation::Portrait | Orientation::PortraitFlipped => (NATIVE_WIDTH, NATIVE_HEIGHT),
            Orientation::Landscape | Orientation::LandscapeFlipped => (NATIVE_HEIGHT, NATIVE_WIDTH),
        }
    }
}

/// An RGB565 pixel, stored in the panel's wire byte order (big-endian), so pixel
/// buffers can be DMA'd to the panel without a byte-swap pass.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rgb565(u16);

impl Rgb565 {
    pub const BLACK: Self = Self::from_rgb565(0x0000);
    pub const WHITE: Self = Self::from_rgb565(0xFFFF);
    pub const RED: Self = Self::from_rgb565(0xF800);
    pub const GREEN: Self = Self::from_rgb565(0x07E0);
    pub const BLUE: Self = Self::from_rgb565(0x001F);
    pub const YELLOW: Self = Self::from_rgb565(0xFFE0);
    pub const MAGENTA: Self = Self::from_rgb565(0xF81F);
    pub const CYAN: Self = Self::from_rgb565(0x07FF);

    /// From 8-bit-per-channel RGB.
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self::from_rgb565(((r as u16 & 0xF8) << 8) | ((g as u16 & 0xFC) << 3) | (b as u16 >> 3))
    }

    /// From a native-endian packed `RRRRRGGGGGGBBBBB` value.
    pub const fn from_rgb565(value: u16) -> Self {
        Self(value.to_be())
    }
}

/// A zero-initialised pixel buffer in DMA-capable internal RAM, allocated with the
/// SPI bus's alignment requirements so transfers don't need a bounce-buffer copy.
pub struct PixelBuffer {
    ptr: NonNull<Rgb565>,
    len: usize,
}

// SAFETY: PixelBuffer uniquely owns its heap allocation, like a Box<[Rgb565]>.
unsafe impl Send for PixelBuffer {}

impl PixelBuffer {
    fn new(host: sys::spi_host_device_t, len: usize) -> Result<Self, EspError> {
        let bytes = len * core::mem::size_of::<Rgb565>();
        // SAFETY: the SPI bus is initialised (required by this API); null is handled.
        let raw = unsafe { sys::spi_bus_dma_memory_alloc(host, bytes, 0) };
        let ptr = NonNull::new(raw.cast::<Rgb565>()).ok_or_else(no_mem)?;
        // SAFETY: `ptr` is valid for `bytes` bytes; all-zero is a valid Rgb565.
        unsafe { ptr.as_ptr().write_bytes(0, len) };
        Ok(Self { ptr, len })
    }
}

impl Deref for PixelBuffer {
    type Target = [Rgb565];
    fn deref(&self) -> &[Rgb565] {
        // SAFETY: valid, initialised, uniquely owned allocation of `len` pixels.
        unsafe { core::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }
}

impl DerefMut for PixelBuffer {
    fn deref_mut(&mut self) -> &mut [Rgb565] {
        // SAFETY: as above, and `&mut self` guarantees exclusive access.
        unsafe { core::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }
}

impl Drop for PixelBuffer {
    fn drop(&mut self) {
        // SAFETY: allocated by spi_bus_dma_memory_alloc, which documents free() for release.
        unsafe { sys::free(self.ptr.as_ptr().cast()) };
    }
}

/// The display. Field order matters: fields drop top to bottom, and the panel IO
/// must be deleted (which waits out in-flight DMA and stops completion callbacks)
/// before the strip buffer, SPI bus and completion semaphore go away.
pub struct Display<'d> {
    io: PanelIo,
    strip: PixelBuffer,
    _bus: SpiBus,
    done: BinarySemaphore,
    width: u16,
    height: u16,
    backlight: LedcDriver<'d>,
    _backlight_timer: LedcTimerDriver<'d, LowSpeed>,
    _reset: PinDriver<'d, Output>,
}

// SAFETY: the raw handles are only used through `&mut self`, and esp_lcd/spi_master/
// FreeRTOS objects are not tied to the task that created them.
unsafe impl Send for Display<'_> {}

/// Pins and peripherals the display uses. See `main.rs` for this board's mapping.
pub struct DisplayPins<SCLK, MOSI, CS, DC, RST, BL> {
    pub sclk: SCLK,
    pub mosi: MOSI,
    pub cs: CS,
    pub dc: DC,
    pub reset: RST,
    pub backlight: BL,
}

impl<'d> Display<'d> {
    /// Resets and initialises the panel, clears it to black, and leaves the backlight off.
    pub fn new<SPI, CH, TIM>(
        _spi: SPI,
        pins: DisplayPins<
            impl OutputPin + 'd,
            impl OutputPin + 'd,
            impl OutputPin + 'd,
            impl OutputPin + 'd,
            impl OutputPin + 'd,
            impl OutputPin + 'd,
        >,
        backlight_channel: CH,
        backlight_timer: TIM,
        orientation: Orientation,
    ) -> Result<Self, EspError>
    where
        SPI: SpiAnyPins + 'd,
        CH: LedcChannel<SpeedMode = LowSpeed> + 'd,
        TIM: LedcTimer<SpeedMode = LowSpeed> + 'd,
    {
        // Backlight first, held at 0% so the panel isn't lit while uninitialised.
        let backlight_timer = LedcTimerDriver::new(
            backlight_timer,
            &TimerConfig::default()
                .frequency(5.kHz().into())
                .resolution(Resolution::Bits10),
        )?;
        let mut backlight = LedcDriver::new(backlight_channel, &backlight_timer, pins.backlight)?;
        backlight.set_duty(0)?;

        // Hardware reset: low 10 ms, then high and wait 120 ms for the panel to come up.
        let mut reset = PinDriver::output(pins.reset)?;
        reset.set_low()?;
        FreeRtos::delay_ms(10);
        reset.set_high()?;
        FreeRtos::delay_ms(120);

        let (width, height) = orientation.size();
        let bus = SpiBus::new(
            SPI::device(),
            pins.sclk.pin().into(),
            pins.mosi.pin().into(),
            usize::from(NATIVE_WIDTH) * usize::from(NATIVE_HEIGHT) * 2,
        )?;
        let done = BinarySemaphore::new()?;
        let io = PanelIo::new(&bus, pins.cs.pin().into(), pins.dc.pin().into(), &done)?;
        let strip = PixelBuffer::new(bus.host, usize::from(width.max(height)) * STRIP_LINES)?;

        let mut display = Self {
            io,
            strip,
            _bus: bus,
            done,
            width,
            height,
            backlight,
            _backlight_timer: backlight_timer,
            _reset: reset,
        };
        display.init_panel(orientation)?;
        display.fill(Rgb565::BLACK)?;
        Ok(display)
    }

    fn init_panel(&self, orientation: Orientation) -> Result<(), EspError> {
        use st7796::*;
        self.command(SLPOUT, &[])?;
        FreeRtos::delay_ms(120);
        self.command(MADCTL, &[orientation.madctl()])?;
        self.command(COLMOD, &[COLMOD_RGB565])?;
        for step in VENDOR_INIT {
            self.command(step.cmd, step.data)?;
            if step.delay_ms > 0 {
                FreeRtos::delay_ms(step.delay_ms);
            }
        }
        self.command(INVON, &[])?; // this IPS panel needs inversion on for correct colours
        self.command(DISPON, &[])
    }

    pub fn width(&self) -> u16 {
        self.width
    }

    pub fn height(&self) -> u16 {
        self.height
    }

    /// Allocates a DMA-capable pixel buffer suitable for [`Display::draw`].
    pub fn alloc_buffer(&self, pixels: usize) -> Result<PixelBuffer, EspError> {
        PixelBuffer::new(self._bus.host, pixels)
    }

    /// Sets backlight brightness, 0–100%.
    pub fn set_brightness(&mut self, percent: u8) -> Result<(), EspError> {
        let duty = self.backlight.get_max_duty() * u32::from(percent.min(100)) / 100;
        self.backlight.set_duty(duty)
    }

    /// Writes `pixels` (row-major, `w * h` long) to the rectangle at (`x`, `y`),
    /// blocking until the transfer completes.
    ///
    /// Any slice works, but a [`PixelBuffer`] avoids the SPI driver copying
    /// non-DMA-capable memory into a temporary bounce buffer.
    pub fn draw(
        &mut self,
        x: u16,
        y: u16,
        w: u16,
        h: u16,
        pixels: &[Rgb565],
    ) -> Result<(), EspError> {
        self.check_rect(x, y, w, h);
        assert_eq!(
            pixels.len(),
            usize::from(w) * usize::from(h),
            "pixel count != w * h"
        );
        self.transfer(x, y, w, h, pixels)
    }

    /// Draws a `w * h` rectangle at (`x`, `y`) by having `fill` render it a band of
    /// rows at a time into the internal DMA strip. `fill(first_row, band)` receives the
    /// band's first row (relative to `y`) and a `w * rows` slice to fill completely.
    ///
    /// Useful when the source isn't in panel byte order or isn't DMA-reachable
    /// (e.g. a PSRAM frame buffer): the conversion happens during the copy.
    pub fn draw_with(
        &mut self,
        x: u16,
        y: u16,
        w: u16,
        h: u16,
        mut fill: impl FnMut(u16, &mut [Rgb565]),
    ) -> Result<(), EspError> {
        self.check_rect(x, y, w, h);
        let lines_per_strip = (self.strip.len() / usize::from(w)).min(usize::from(h)) as u16;
        let mut row = 0;
        while row < h {
            let lines = lines_per_strip.min(h - row);
            let n = usize::from(w) * usize::from(lines);
            fill(row, &mut self.strip[..n]);
            self.transfer(x, y + row, w, lines, &self.strip[..n])?;
            row += lines;
        }
        Ok(())
    }

    /// Fills a rectangle with a solid colour.
    pub fn fill_rect(
        &mut self,
        x: u16,
        y: u16,
        w: u16,
        h: u16,
        color: Rgb565,
    ) -> Result<(), EspError> {
        self.check_rect(x, y, w, h);
        self.strip.fill(color);
        let lines_per_strip = (self.strip.len() / usize::from(w)).min(usize::from(h)) as u16;
        let mut row = 0;
        while row < h {
            let lines = lines_per_strip.min(h - row);
            let n = usize::from(w) * usize::from(lines);
            self.transfer(x, y + row, w, lines, &self.strip[..n])?;
            row += lines;
        }
        Ok(())
    }

    /// Fills the whole screen with a solid colour.
    pub fn fill(&mut self, color: Rgb565) -> Result<(), EspError> {
        self.fill_rect(0, 0, self.width, self.height, color)
    }

    // Internal helpers take `&self` so they can borrow `self.strip` alongside. That's
    // still exclusive: `Display` is not `Sync`, and the public API requires `&mut self`.

    /// Sends a pre-validated rectangle of pixels and waits for the DMA to finish.
    fn transfer(&self, x: u16, y: u16, w: u16, h: u16, pixels: &[Rgb565]) -> Result<(), EspError> {
        self.set_window(x, y, w, h)?;
        self.done.reset();
        // SAFETY: `pixels` stays borrowed until the transfer has completed (below).
        let queued = esp!(unsafe {
            sys::esp_lcd_panel_io_tx_color(
                self.io.0,
                st7796::RAMWR.into(),
                pixels.as_ptr().cast(),
                core::mem::size_of_val(pixels),
            )
        });
        if let Err(e) = queued {
            // Part of the frame may already be queued and reading `pixels`. Any tx_param
            // call drains in-flight transactions first, so send a NOP before returning.
            let _ = self.command(0x00, &[]);
            return Err(e);
        }
        // Must not return while DMA may still be reading `pixels`; a timeout here
        // means the SPI peripheral is wedged, which we can't recover from soundly.
        if !self.done.take(TRANSFER_TIMEOUT_MS) {
            panic!("display: DMA transfer did not complete within {TRANSFER_TIMEOUT_MS} ms");
        }
        Ok(())
    }

    fn check_rect(&self, x: u16, y: u16, w: u16, h: u16) {
        assert!(
            w > 0
                && h > 0
                && u32::from(x) + u32::from(w) <= u32::from(self.width)
                && u32::from(y) + u32::from(h) <= u32::from(self.height),
            "rect {w}x{h}@({x},{y}) outside {}x{} display",
            self.width,
            self.height
        );
    }

    fn set_window(&self, x: u16, y: u16, w: u16, h: u16) -> Result<(), EspError> {
        let (x1, y1) = (x + w - 1, y + h - 1);
        let [xs0, xs1] = x.to_be_bytes();
        let [xe0, xe1] = x1.to_be_bytes();
        let [ys0, ys1] = y.to_be_bytes();
        let [ye0, ye1] = y1.to_be_bytes();
        self.command(st7796::CASET, &[xs0, xs1, xe0, xe1])?;
        self.command(st7796::RASET, &[ys0, ys1, ye0, ye1])
    }

    /// Sends a command with parameters (blocking; waits out any queued transfers first).
    fn command(&self, cmd: u8, params: &[u8]) -> Result<(), EspError> {
        let ptr = if params.is_empty() {
            core::ptr::null()
        } else {
            params.as_ptr().cast()
        };
        // SAFETY: `io` is a live handle; tx_param copies/polls `params` before returning.
        esp!(unsafe { sys::esp_lcd_panel_io_tx_param(self.io.0, cmd.into(), ptr, params.len()) })
    }
}

/// Owns an initialised SPI bus; frees it on drop.
struct SpiBus {
    host: sys::spi_host_device_t,
}

impl SpiBus {
    fn new(
        host: sys::spi_host_device_t,
        sclk: i32,
        mosi: i32,
        max_transfer_bytes: usize,
    ) -> Result<Self, EspError> {
        let mut config = sys::spi_bus_config_t {
            max_transfer_sz: max_transfer_bytes as i32,
            ..Default::default()
        };
        // Pin order: mosi/d0, miso/d1, sclk, wp/d2, hd/d3, d4..d7. -1 = unused.
        config.__bindgen_anon_1.iocfg = [mosi, -1, sclk, -1, -1, -1, -1, -1, -1];
        // SAFETY: config is fully initialised and only read during the call.
        esp!(unsafe {
            sys::spi_bus_initialize(host, &config, sys::spi_common_dma_t_SPI_DMA_CH_AUTO)
        })?;
        Ok(Self { host })
    }
}

impl Drop for SpiBus {
    fn drop(&mut self) {
        // SAFETY: bus was initialised by us and all devices (the panel IO) are gone.
        unsafe { sys::spi_bus_free(self.host) };
    }
}

/// Owns an `esp_lcd` SPI panel IO handle; deletes it (waiting out in-flight DMA) on drop.
struct PanelIo(sys::esp_lcd_panel_io_handle_t);

impl PanelIo {
    fn new(bus: &SpiBus, cs: i32, dc: i32, done: &BinarySemaphore) -> Result<Self, EspError> {
        let mut config: sys::esp_lcd_panel_io_spi_config_t = Default::default();
        config.cs_gpio_num = cs;
        config.dc_gpio_num = dc;
        config.spi_mode = 3;
        config.pclk_hz = PIXEL_CLOCK_HZ;
        config.trans_queue_depth = 10;
        config.lcd_cmd_bits = 8;
        config.lcd_param_bits = 8;
        config.on_color_trans_done = Some(on_color_trans_done);
        // The semaphore handle itself is the context; it outlives this IO (see Display).
        config.user_ctx = done.0.cast();

        let mut handle: sys::esp_lcd_panel_io_handle_t = core::ptr::null_mut();
        // SAFETY: config is valid for the call; `handle` receives the new IO.
        esp!(unsafe {
            sys::esp_lcd_new_panel_io_spi(
                bus.host as sys::esp_lcd_spi_bus_handle_t,
                &config,
                &mut handle,
            )
        })?;
        Ok(Self(handle))
    }
}

impl Drop for PanelIo {
    fn drop(&mut self) {
        // SAFETY: live handle owned by us.
        unsafe { sys::esp_lcd_panel_io_del(self.0) };
    }
}

/// Called from the SPI ISR when the last chunk of a `tx_color` transfer finishes.
unsafe extern "C" fn on_color_trans_done(
    _io: sys::esp_lcd_panel_io_handle_t,
    _edata: *mut sys::esp_lcd_panel_io_event_data_t,
    user_ctx: *mut c_void,
) -> bool {
    let mut woken: sys::BaseType_t = 0;
    // SAFETY: user_ctx is the Display's semaphore handle, which outlives the panel IO.
    unsafe { sys::xQueueGiveFromISR(user_ctx.cast(), &mut woken) };
    // esp_lcd's SPI backend ignores our return value, so request the context switch
    // ourselves. Without this the waiting task only runs at the next tick (10 ms).
    if woken != 0 {
        // SAFETY: we are in ISR context; this just flags a yield on ISR exit.
        unsafe { sys::vPortYieldFromISR() };
    }
    woken != 0
}

/// FreeRTOS binary semaphore: ISR-safe to give, and usable from any task.
struct BinarySemaphore(sys::QueueHandle_t);

impl BinarySemaphore {
    const QUEUE_TYPE_BINARY_SEMAPHORE: u8 = 3;

    fn new() -> Result<Self, EspError> {
        // SAFETY: plain FreeRTOS object creation (what xSemaphoreCreateBinary expands to).
        let handle = unsafe { sys::xQueueGenericCreate(1, 0, Self::QUEUE_TYPE_BINARY_SEMAPHORE) };
        if handle.is_null() {
            return Err(no_mem());
        }
        Ok(Self(handle))
    }

    /// Waits up to `timeout_ms` for a give. Returns whether it was taken.
    fn take(&self, timeout_ms: u32) -> bool {
        let ticks = timeout_ms.div_ceil(1000 / sys::CONFIG_FREERTOS_HZ).max(1);
        // SAFETY: live handle.
        unsafe { sys::xQueueSemaphoreTake(self.0, ticks) != 0 }
    }

    /// Clears any stale give.
    fn reset(&self) {
        // SAFETY: live handle; zero timeout never blocks.
        unsafe { sys::xQueueSemaphoreTake(self.0, 0) };
    }
}

impl Drop for BinarySemaphore {
    fn drop(&mut self) {
        // SAFETY: live handle, and nothing (the panel IO callback) can give it any more.
        unsafe { sys::vQueueDelete(self.0) };
    }
}

fn no_mem() -> EspError {
    EspError::from_infallible::<{ sys::ESP_ERR_NO_MEM as sys::esp_err_t }>()
}
