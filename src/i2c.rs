//! Shared I2C bus on ESP-IDF's new `i2c_master` driver.
//!
//! The camera (SCCB) and touch controller share GPIO7/8. esp_video and our touch
//! driver both use the new driver, so we create the bus here and hand out the handle.
//! (esp-idf-hal's `I2cDriver` is the legacy driver and must not be used on this port.)

use core::marker::PhantomData;

use esp_idf_svc::hal::gpio::{InputPin, OutputPin};
use esp_idf_svc::hal::i2c::I2c;
use esp_idf_svc::sys::{self, esp, EspError};

/// Per-transfer timeout.
const TIMEOUT_MS: i32 = 50;

pub struct I2cBus<'d> {
    handle: sys::i2c_master_bus_handle_t,
    _p: PhantomData<&'d mut ()>,
}

// SAFETY: the i2c_master driver serialises access to a bus internally.
unsafe impl Send for I2cBus<'_> {}
unsafe impl Sync for I2cBus<'_> {}

impl<'d> I2cBus<'d> {
    pub fn new<I2C: I2c + 'd>(
        _i2c: I2C,
        sda: impl OutputPin + InputPin + 'd,
        scl: impl OutputPin + InputPin + 'd,
    ) -> Result<Self, EspError> {
        let mut config = sys::i2c_master_bus_config_t {
            i2c_port: I2C::port() as i32,
            sda_io_num: sda.pin().into(),
            scl_io_num: scl.pin().into(),
            glitch_ignore_cnt: 7,
            ..Default::default()
        };
        config.__bindgen_anon_1.clk_source = sys::soc_periph_i2c_clk_src_t_I2C_CLK_SRC_DEFAULT;
        config.flags.set_enable_internal_pullup(1);
        let mut handle = core::ptr::null_mut();
        // SAFETY: config valid for the call; handle written on success.
        esp!(unsafe { sys::i2c_new_master_bus(&config, &mut handle) })?;
        Ok(Self {
            handle,
            _p: PhantomData,
        })
    }

    /// Raw handle, for C components (e.g. esp_video) that attach their own devices.
    pub fn handle(&self) -> sys::i2c_master_bus_handle_t {
        self.handle
    }

    /// Adds a 7-bit-addressed device at `speed_hz`.
    pub fn device(&self, address: u8, speed_hz: u32) -> Result<I2cDevice<'_>, EspError> {
        let config = sys::i2c_device_config_t {
            dev_addr_length: sys::i2c_addr_bit_len_t_I2C_ADDR_BIT_LEN_7,
            device_address: address.into(),
            scl_speed_hz: speed_hz,
            ..Default::default()
        };
        let mut handle = core::ptr::null_mut();
        // SAFETY: bus is live; config valid for the call.
        esp!(unsafe { sys::i2c_master_bus_add_device(self.handle, &config, &mut handle) })?;
        Ok(I2cDevice {
            handle,
            _bus: PhantomData,
        })
    }
}

impl Drop for I2cBus<'_> {
    fn drop(&mut self) {
        // SAFETY: handle owned by us; devices borrow the bus so are already gone.
        unsafe { sys::i2c_del_master_bus(self.handle) };
    }
}

/// A device on an [`I2cBus`].
pub struct I2cDevice<'b> {
    handle: sys::i2c_master_dev_handle_t,
    _bus: PhantomData<&'b ()>,
}

// SAFETY: transfers are serialised by the driver; we only use the handle via `&mut self`.
unsafe impl Send for I2cDevice<'_> {}

impl I2cDevice<'_> {
    /// Writes `reg`, then reads `buf.len()` bytes (repeated start).
    pub fn read_reg(&mut self, reg: u8, buf: &mut [u8]) -> Result<(), EspError> {
        // SAFETY: buffers valid for the duration of this blocking call.
        esp!(unsafe {
            sys::i2c_master_transmit_receive(
                self.handle,
                &reg,
                1,
                buf.as_mut_ptr(),
                buf.len(),
                TIMEOUT_MS,
            )
        })
    }
}

impl I2cDevice<'_> {
    /// Writes one byte to register `reg`.
    pub fn write_reg(&mut self, reg: u8, value: u8) -> Result<(), EspError> {
        let buf = [reg, value];
        // SAFETY: buffer valid for the duration of this blocking call.
        esp!(unsafe { sys::i2c_master_transmit(self.handle, buf.as_ptr(), buf.len(), TIMEOUT_MS) })
    }
}

impl Drop for I2cDevice<'_> {
    fn drop(&mut self) {
        // SAFETY: handle owned by us.
        unsafe { sys::i2c_master_bus_rm_device(self.handle) };
    }
}
