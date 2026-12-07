//! Hardware crop/scale/mirror on the ESP32-P4's Pixel Processing Accelerator (PPA).

use core::ops::{Deref, DerefMut};
use core::ptr::NonNull;

use esp_idf_svc::sys::{self, esp, EspError};

/// PSRAM cache line; PPA output buffers must be aligned to it in address and size.
const CACHE_LINE: usize = sys::CONFIG_CACHE_L2_CACHE_LINE_SIZE as usize;
/// PPA scale factors are applied in 1/16 steps.
const SCALE_STEPS: u32 = 16;

/// A `width * height` RGB565 image (native byte order) in PSRAM, aligned for PPA DMA.
pub struct FrameBuffer {
    ptr: NonNull<u16>,
    width: u32,
    height: u32,
    bytes: usize,
}

// SAFETY: uniquely owns its allocation, like a Box<[u16]>.
unsafe impl Send for FrameBuffer {}

impl FrameBuffer {
    pub fn new(width: u32, height: u32) -> Result<Self, EspError> {
        let bytes = (width as usize * height as usize * 2).next_multiple_of(CACHE_LINE);
        // SAFETY: plain allocation (zeroed); null is handled.
        let raw =
            unsafe { sys::heap_caps_aligned_calloc(CACHE_LINE, 1, bytes, sys::MALLOC_CAP_SPIRAM) };
        let ptr = NonNull::new(raw.cast::<u16>())
            .ok_or_else(EspError::from_infallible::<{ sys::ESP_ERR_NO_MEM as sys::esp_err_t }>)?;
        Ok(Self {
            ptr,
            width,
            height,
            bytes,
        })
    }
}

impl Deref for FrameBuffer {
    type Target = [u16];
    fn deref(&self) -> &[u16] {
        // SAFETY: valid, zero-initialised allocation of at least width*height u16s.
        unsafe {
            core::slice::from_raw_parts(
                self.ptr.as_ptr(),
                self.width as usize * self.height as usize,
            )
        }
    }
}

impl DerefMut for FrameBuffer {
    fn deref_mut(&mut self) -> &mut [u16] {
        // SAFETY: as above, with exclusive access via `&mut self`.
        unsafe {
            core::slice::from_raw_parts_mut(
                self.ptr.as_ptr(),
                self.width as usize * self.height as usize,
            )
        }
    }
}

impl Drop for FrameBuffer {
    fn drop(&mut self) {
        // SAFETY: allocated with heap_caps_aligned_calloc.
        unsafe { sys::heap_caps_free(self.ptr.as_ptr().cast()) };
    }
}

/// A registered PPA scale-rotate-mirror (SRM) client.
pub struct Scaler {
    client: sys::ppa_client_handle_t,
}

// SAFETY: PPA client handles may be used from any task; we only use it via `&mut self`.
unsafe impl Send for Scaler {}

impl Scaler {
    pub fn new() -> Result<Self, EspError> {
        let config = sys::ppa_client_config_t {
            oper_type: sys::ppa_operation_t_PPA_OPERATION_SRM,
            ..Default::default()
        };
        let mut client = core::ptr::null_mut();
        // SAFETY: config valid for the call; handle written on success.
        esp!(unsafe { sys::ppa_register_client(&config, &mut client) })?;
        Ok(Self { client })
    }

    /// Center-crops `src` (RGB565, native order, `src_w * src_h`) to `dst`'s aspect
    /// ratio and scales it to fill `dst` exactly, applying `transform` on the way.
    /// Blocks until the PPA is done.
    pub fn cover(
        &mut self,
        src: &[u8],
        src_w: u32,
        src_h: u32,
        dst: &mut FrameBuffer,
        transform: Transform,
    ) -> Result<(), EspError> {
        assert!(
            src.len() >= src_w as usize * src_h as usize * 2,
            "source frame too small"
        );
        let (dst_w, dst_h) = (dst.width, dst.height);

        // Work in output orientation: a 90/270 rotation swaps the source's axes.
        let swap = matches!(transform.rotation, Rotation::Ccw90 | Rotation::Ccw270);
        let (eff_w, eff_h) = if swap { (src_h, src_w) } else { (src_w, src_h) };

        // Smallest 1/16 scale step that covers dst in both axes...
        let k = (dst_w * SCALE_STEPS)
            .div_ceil(eff_w)
            .max((dst_h * SCALE_STEPS).div_ceil(eff_h));
        // ...and the block (in output orientation) that maps onto exactly dst at that
        // scale (the PPA truncates: out = floor(block * k / 16)).
        let out_block_w = (dst_w * SCALE_STEPS).div_ceil(k).min(eff_w);
        let out_block_h = (dst_h * SCALE_STEPS).div_ceil(k).min(eff_h);
        // Back to source orientation.
        let (block_w, block_h) = if swap {
            (out_block_h, out_block_w)
        } else {
            (out_block_w, out_block_h)
        };

        let mut op: sys::ppa_srm_oper_config_t = Default::default();
        op.in_.buffer = src.as_ptr().cast();
        op.in_.pic_w = src_w;
        op.in_.pic_h = src_h;
        op.in_.block_w = block_w;
        op.in_.block_h = block_h;
        op.in_.block_offset_x = (src_w - block_w) / 2;
        op.in_.block_offset_y = (src_h - block_h) / 2;
        op.in_.__bindgen_anon_1.srm_cm = sys::ppa_srm_color_mode_t_PPA_SRM_COLOR_MODE_RGB565;
        op.out.buffer = dst.ptr.as_ptr().cast();
        op.out.buffer_size = dst.bytes as u32;
        op.out.pic_w = dst_w;
        op.out.pic_h = dst_h;
        op.out.__bindgen_anon_1.srm_cm = sys::ppa_srm_color_mode_t_PPA_SRM_COLOR_MODE_RGB565;
        op.rotation_angle = transform.rotation.ppa();
        op.scale_x = k as f32 / SCALE_STEPS as f32;
        op.scale_y = op.scale_x;
        op.mirror_x = transform.mirror_x;
        op.mode = sys::ppa_trans_mode_t_PPA_TRANS_MODE_BLOCKING;
        // SAFETY: src and dst outlive this blocking call; dst is cache-aligned in
        // address and size as the PPA requires.
        esp!(unsafe { sys::ppa_do_scale_rotate_mirror(self.client, &op) })
    }
}

/// Counter-clockwise rotation, applied before mirroring (PPA order).
#[allow(dead_code)] // one variant is picked by a const in main.rs
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation {
    None,
    Ccw90,
    Ccw180,
    Ccw270,
}

impl Rotation {
    fn ppa(self) -> sys::ppa_srm_rotation_angle_t {
        match self {
            Rotation::None => sys::ppa_srm_rotation_angle_t_PPA_SRM_ROTATION_ANGLE_0,
            Rotation::Ccw90 => sys::ppa_srm_rotation_angle_t_PPA_SRM_ROTATION_ANGLE_90,
            Rotation::Ccw180 => sys::ppa_srm_rotation_angle_t_PPA_SRM_ROTATION_ANGLE_180,
            Rotation::Ccw270 => sys::ppa_srm_rotation_angle_t_PPA_SRM_ROTATION_ANGLE_270,
        }
    }
}

/// Geometric correction applied while scaling: rotate, then mirror horizontally.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transform {
    pub rotation: Rotation,
    pub mirror_x: bool,
}

impl Drop for Scaler {
    fn drop(&mut self) {
        // SAFETY: client registered by us; no transactions outstanding (blocking mode).
        unsafe { sys::ppa_unregister_client(self.client) };
    }
}
