//! Physical shutter buttons: BOOT (GPIO35) and PWR (via the AXP2101 power chip).

use esp_idf_svc::hal::gpio::{Input, InputPin, PinDriver, Pull};
use esp_idf_svc::sys::EspError;

use crate::i2c::{I2cBus, I2cDevice};

/// AXP2101 PMIC on the shared I2C bus.
const AXP2101_ADDRESS: u8 = 0x34;
const AXP2101_REG_CHIP_ID: u8 = 0x03;
const AXP2101_CHIP_ID: u8 = 0x4A;
/// IRQ enable 2 / IRQ status 2 (bit 3 = power key short press, write-1-to-clear).
const AXP2101_REG_IRQ_ENABLE_2: u8 = 0x41;
const AXP2101_REG_IRQ_STATUS_2: u8 = 0x49;
const PKEY_SHORT_PRESS: u8 = 1 << 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Boot,
    Power,
}

pub struct Shutter<'d> {
    boot: PinDriver<'d, Input>,
    boot_was_down: bool,
    /// `None` if the AXP2101 didn't answer; PWR then isn't available.
    pmic: Option<I2cDevice<'d>>,
}

impl<'d> Shutter<'d> {
    pub fn new(bus: &'d I2cBus<'_>, boot: impl InputPin + 'd) -> Result<Self, EspError> {
        // BOOT is active-low; it's a strapping pin, but a plain input once running.
        let boot = PinDriver::input(boot, Pull::Up)?;
        let pmic = match init_power_key(bus) {
            Ok(dev) => Some(dev),
            Err(e) => {
                log::warn!("AXP2101 not available ({e}); PWR button disabled as shutter");
                None
            }
        };
        Ok(Self {
            boot,
            boot_was_down: false,
            pmic,
        })
    }

    /// Returns a button if it was pressed since the last call.
    pub fn poll(&mut self) -> Option<Button> {
        let boot_down = self.boot.is_low();
        let boot_pressed = boot_down && !self.boot_was_down;
        self.boot_was_down = boot_down;
        if boot_pressed {
            return Some(Button::Boot);
        }

        let pmic = self.pmic.as_mut()?;
        let mut status = [0u8];
        if pmic
            .read_reg(AXP2101_REG_IRQ_STATUS_2, &mut status)
            .is_err()
            || status[0] & PKEY_SHORT_PRESS == 0
        {
            return None;
        }
        // Acknowledge (clear) just this flag.
        if let Err(e) = pmic.write_reg(AXP2101_REG_IRQ_STATUS_2, PKEY_SHORT_PRESS) {
            log::warn!("failed to clear AXP2101 power key flag: {e}");
        }
        Some(Button::Power)
    }
}

/// Checks the AXP2101 is present and enables its power-key short-press flag.
fn init_power_key<'d>(bus: &'d I2cBus<'_>) -> Result<I2cDevice<'d>, EspError> {
    let mut dev = bus.device(AXP2101_ADDRESS, 400_000)?;
    let mut id = [0u8];
    dev.read_reg(AXP2101_REG_CHIP_ID, &mut id)?;
    if id[0] != AXP2101_CHIP_ID {
        log::warn!(
            "unexpected PMIC id 0x{:02x} at 0x{AXP2101_ADDRESS:02x}",
            id[0]
        );
        return Err(EspError::from_infallible::<
            { esp_idf_svc::sys::ESP_ERR_NOT_FOUND as i32 },
        >());
    }
    let mut enable = [0u8];
    dev.read_reg(AXP2101_REG_IRQ_ENABLE_2, &mut enable)?;
    dev.write_reg(AXP2101_REG_IRQ_ENABLE_2, enable[0] | PKEY_SHORT_PRESS)?;
    dev.write_reg(AXP2101_REG_IRQ_STATUS_2, PKEY_SHORT_PRESS)?; // clear any stale press
    log::info!("AXP2101 found; PWR short press enabled as shutter");
    Ok(dev)
}
