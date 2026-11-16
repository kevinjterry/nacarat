//! FT6336 capacitive touch controller (FT5x06 register set), polled over I2C.

use esp_idf_svc::hal::delay::FreeRtos;
use esp_idf_svc::hal::gpio::{Output, OutputPin, PinDriver};
use esp_idf_svc::sys::EspError;

use crate::i2c::{I2cBus, I2cDevice};

const ADDRESS: u8 = 0x38;
const SPEED_HZ: u32 = 400_000;
/// TD_STATUS: number of touch points, followed by P1_XH, P1_XL, P1_YH, P1_YL.
const REG_TD_STATUS: u8 = 0x02;

/// Raw panel coordinate range (native portrait).
const RAW_W: u16 = 320;

/// A touch point in landscape display coordinates (480x320).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub x: u16,
    pub y: u16,
}

pub struct Touch<'b> {
    dev: I2cDevice<'b>,
    _reset: PinDriver<'b, Output>,
}

impl<'b> Touch<'b> {
    pub fn new(bus: &'b I2cBus<'_>, reset: impl OutputPin + 'b) -> Result<Self, EspError> {
        // Reset pulse, then the controller needs ~300 ms before it answers on I2C.
        let mut reset = PinDriver::output(reset)?;
        reset.set_low()?;
        FreeRtos::delay_ms(10);
        reset.set_high()?;
        FreeRtos::delay_ms(300);
        let dev = bus.device(ADDRESS, SPEED_HZ)?;
        Ok(Self { dev, _reset: reset })
    }

    /// Current first touch point, if the screen is being touched.
    pub fn read(&mut self) -> Result<Option<Point>, EspError> {
        let mut buf = [0u8; 5];
        self.dev.read_reg(REG_TD_STATUS, &mut buf)?;
        let count = buf[0] & 0x0F;
        if count == 0 || count > 2 {
            return Ok(None); // 0 = no touch; >2 = invalid (FT6336 tracks at most 2)
        }
        let raw_x = u16::from(buf[1] & 0x0F) << 8 | u16::from(buf[2]);
        let raw_y = u16::from(buf[3] & 0x0F) << 8 | u16::from(buf[4]);
        // Raw coords match the panel's portrait mode (MADCTL MX). Our landscape mode
        // (MADCTL MV) puts raw Y along screen X and mirrored raw X along screen Y.
        Ok(Some(Point {
            x: raw_y,
            y: (RAW_W - 1).saturating_sub(raw_x),
        }))
    }
}
