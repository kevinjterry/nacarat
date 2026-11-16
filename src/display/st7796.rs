//! ST7796 command set and power-on init sequence.

pub const SLPOUT: u8 = 0x11;
pub const INVON: u8 = 0x21;
pub const DISPON: u8 = 0x29;
pub const CASET: u8 = 0x2A;
pub const RASET: u8 = 0x2B;
pub const RAMWR: u8 = 0x2C;
pub const MADCTL: u8 = 0x36;
pub const COLMOD: u8 = 0x3A;

/// MADCTL bits.
pub const MADCTL_MY: u8 = 0x80; // row address order (mirror Y)
pub const MADCTL_MX: u8 = 0x40; // column address order (mirror X)
pub const MADCTL_MV: u8 = 0x20; // row/column exchange (swap X/Y)
pub const MADCTL_BGR: u8 = 0x08; // panel is wired BGR

/// COLMOD value for 16 bits/pixel (RGB565) over the MCU interface.
pub const COLMOD_RGB565: u8 = 0x05;

/// A single init step: command, parameters, delay after sending (ms).
pub struct InitCmd {
    pub cmd: u8,
    pub data: &'static [u8],
    pub delay_ms: u32,
}

const fn c(cmd: u8, data: &'static [u8]) -> InitCmd {
    InitCmd {
        cmd,
        data,
        delay_ms: 0,
    }
}

/// Vendor-specific power/gamma setup, sent after SLPOUT/MADCTL/COLMOD.
pub const VENDOR_INIT: &[InitCmd] = &[
    c(0xF0, &[0xC3]), // command set control: enable part 1
    c(0xF0, &[0x96]), // command set control: enable part 2
    c(0xB4, &[0x01]), // display inversion control: 1-dot
    c(0xB7, &[0xC6]), // entry mode set
    c(0xE8, &[0x40, 0x8A, 0x00, 0x00, 0x29, 0x19, 0xA5, 0x33]), // display output ctrl adjust
    c(0xC1, &[0x06]), // power control 2
    c(0xC2, &[0xA7]), // power control 3
    c(0xC5, &[0x18]), // VCOM control
    c(
        0xE0,
        &[
            0xF0, 0x09, 0x0B, 0x06, 0x04, 0x15, 0x2F, 0x54, 0x42, 0x3C, 0x17, 0x14, 0x18, 0x1B,
        ],
    ), // +gamma
    c(
        0xE1,
        &[
            0xF0, 0x09, 0x0B, 0x06, 0x04, 0x03, 0x2D, 0x43, 0x42, 0x3B, 0x16, 0x14, 0x17, 0x1B,
        ],
    ), // -gamma
    c(0xF0, &[0x3C]), // command set control: disable part 1
    c(0xF0, &[0x69]), // command set control: disable part 2
];
