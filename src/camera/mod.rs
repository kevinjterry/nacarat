//! OV5647 camera via `esp_video`'s V4L2-style API.
//!
//! `esp_video` owns the MIPI-CSI controller, the ISP (RAW10 Bayer -> RGB565), and an
//! ISP pipeline task that runs auto exposure / auto white balance. We talk to it the
//! Linux way: open `/dev/video0`, set the format, mmap driver-allocated buffers, then
//! dequeue/requeue frames. All `unsafe` for this lives in this module.

use core::ffi::c_void;
use core::marker::PhantomData;
use core::mem::size_of;
use std::io;

use esp_idf_svc::hal::gpio::{InputPin, OutputPin};
use esp_idf_svc::hal::i2c::I2c;
use esp_idf_svc::sys::{self, esp, EspError};

/// Number of driver-side frame buffers (one being filled, one being processed, one spare).
const BUFFER_COUNT: u32 = 3;
/// SCCB (I2C) clock for sensor register access.
const SCCB_FREQ_HZ: u32 = 100_000;

/// `v4l2_fourcc('R', 'G', 'B', 'P')`: 16-bit RGB565, little-endian (native) words.
const V4L2_PIX_FMT_RGB565: u32 = fourcc(b"RGBP");
const BUF_TYPE_CAPTURE: u32 = sys::v4l2_buf_type_V4L2_BUF_TYPE_VIDEO_CAPTURE;
const MEMORY_MMAP: u32 = sys::v4l2_memory_V4L2_MEMORY_MMAP;

const fn fourcc(code: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*code)
}

/// esp_video's ioctl encoding (lwIP-style `_IOR`/`_IOW`/`_IOWR`, see `linux/ioctl.h`).
const fn ioc(dir: u32, nr: u32, size: usize) -> i32 {
    (dir | ((size as u32 & 0x7F) << 16) | ((b'V' as u32) << 8) | nr) as i32
}
const IOC_OUT: u32 = 0x4000_0000;
const IOC_IN: u32 = 0x8000_0000;
const IOC_INOUT: u32 = IOC_IN | IOC_OUT;

const VIDIOC_G_FMT: i32 = ioc(IOC_INOUT, 4, size_of::<sys::v4l2_format>());
const VIDIOC_S_FMT: i32 = ioc(IOC_INOUT, 5, size_of::<sys::v4l2_format>());
const VIDIOC_REQBUFS: i32 = ioc(IOC_INOUT, 8, size_of::<sys::v4l2_requestbuffers>());
const VIDIOC_QUERYBUF: i32 = ioc(IOC_INOUT, 9, size_of::<sys::v4l2_buffer>());
const VIDIOC_QBUF: i32 = ioc(IOC_INOUT, 15, size_of::<sys::v4l2_buffer>());
const VIDIOC_DQBUF: i32 = ioc(IOC_INOUT, 17, size_of::<sys::v4l2_buffer>());
const VIDIOC_STREAMON: i32 = ioc(IOC_IN, 18, size_of::<i32>());
const VIDIOC_STREAMOFF: i32 = ioc(IOC_IN, 19, size_of::<i32>());

#[derive(Debug)]
pub enum CameraError {
    Esp(EspError),
    Io(&'static str, io::Error),
}

impl core::fmt::Display for CameraError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            CameraError::Esp(e) => write!(f, "esp_video init: {e}"),
            CameraError::Io(op, e) => write!(f, "{op}: {e}"),
        }
    }
}

impl std::error::Error for CameraError {}

impl From<EspError> for CameraError {
    fn from(e: EspError) -> Self {
        CameraError::Esp(e)
    }
}

/// A frame buffer mmap'd from the driver.
struct Mapped {
    ptr: *mut u8,
    len: usize,
}

/// The streaming camera. Frames are RGB565 in native (little-endian) byte order.
pub struct Camera<'d> {
    fd: i32,
    buffers: Vec<Mapped>,
    width: u32,
    height: u32,
    _p: PhantomData<&'d mut ()>,
}

// SAFETY: the fd and mappings are only used through `&mut self`; esp_video's VFS
// device isn't tied to the opening task.
unsafe impl Send for Camera<'_> {}

impl<'d> Camera<'d> {
    /// Brings up the sensor (SCCB on `i2c`/`scl`/`sda`), MIPI-CSI and ISP, then starts
    /// streaming at the sensor's default resolution (see `sdkconfig.defaults`).
    pub fn new<I2C: I2c + 'd>(
        _i2c: I2C,
        scl: impl OutputPin + InputPin + 'd,
        sda: impl OutputPin + InputPin + 'd,
    ) -> Result<Self, CameraError> {
        let mut csi: sys::esp_video_init_csi_config_t = Default::default();
        csi.sccb_config.init_sccb = true;
        csi.sccb_config.__bindgen_anon_1.i2c_config =
            sys::esp_video_init_sccb_config__bindgen_ty_1__bindgen_ty_1 {
                port: I2C::port() as u8,
                scl_pin: scl.pin().into(),
                sda_pin: sda.pin().into(),
            };
        csi.sccb_config.freq = SCCB_FREQ_HZ;
        csi.reset_pin = -1; // no reset/power-down lines on this board
        csi.pwdn_pin = -1;
        let config = sys::esp_video_init_config_t {
            csi: &csi,
            dvp: core::ptr::null(),
        };
        // SAFETY: config and csi are valid for the call; esp_video copies what it keeps.
        esp!(unsafe { sys::esp_video_init(&config) })?;

        // SAFETY: NUL-terminated path; checked below.
        let fd = unsafe { sys::open(c"/dev/video0".as_ptr(), sys::O_RDONLY as i32) };
        if fd < 0 {
            return Err(CameraError::Io("open /dev/video0", io::Error::last_os_error()));
        }
        let mut camera = Self {
            fd,
            buffers: Vec::new(),
            width: 0,
            height: 0,
            _p: PhantomData,
        };
        camera.set_rgb565()?;
        camera.map_buffers()?;
        let mut ty = BUF_TYPE_CAPTURE as i32;
        camera.ioctl("VIDIOC_STREAMON", VIDIOC_STREAMON, &mut ty)?;
        Ok(camera)
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Blocks until the next frame is ready. The frame is handed back to the driver
    /// when the returned [`Frame`] is dropped.
    pub fn capture(&mut self) -> Result<Frame<'_, 'd>, CameraError> {
        let mut buf = self.v4l2_buffer(0);
        self.ioctl("VIDIOC_DQBUF", VIDIOC_DQBUF, &mut buf)?;
        Ok(Frame { camera: self, buf })
    }

    fn set_rgb565(&mut self) -> Result<(), CameraError> {
        // SAFETY: v4l2_format is plain data; all-zero is a valid starting value.
        let mut fmt: sys::v4l2_format = unsafe { core::mem::zeroed() };
        fmt.type_ = BUF_TYPE_CAPTURE;
        self.ioctl("VIDIOC_G_FMT", VIDIOC_G_FMT, &mut fmt)?;
        // SAFETY: for VIDEO_CAPTURE the active union member is `pix`.
        let pix = unsafe { &mut fmt.fmt.pix };
        if pix.pixelformat != V4L2_PIX_FMT_RGB565 {
            pix.pixelformat = V4L2_PIX_FMT_RGB565;
            self.ioctl("VIDIOC_S_FMT", VIDIOC_S_FMT, &mut fmt)?;
        }
        // SAFETY: as above.
        let pix = unsafe { &fmt.fmt.pix };
        self.width = pix.width;
        self.height = pix.height;
        Ok(())
    }

    fn map_buffers(&mut self) -> Result<(), CameraError> {
        // SAFETY: plain data; zero is a valid starting value.
        let mut req: sys::v4l2_requestbuffers = unsafe { core::mem::zeroed() };
        req.count = BUFFER_COUNT;
        req.type_ = BUF_TYPE_CAPTURE;
        req.memory = MEMORY_MMAP;
        self.ioctl("VIDIOC_REQBUFS", VIDIOC_REQBUFS, &mut req)?;

        for index in 0..req.count {
            let mut buf = self.v4l2_buffer(index);
            self.ioctl("VIDIOC_QUERYBUF", VIDIOC_QUERYBUF, &mut buf)?;
            let len = buf.length as usize;
            // SAFETY: maps the driver buffer described by QUERYBUF; checked below.
            let ptr = unsafe {
                sys::mmap(
                    core::ptr::null_mut(),
                    len,
                    (sys::PROT_READ | sys::PROT_WRITE) as i32,
                    sys::MAP_SHARED as i32,
                    self.fd,
                    // SAFETY: for MMAP buffers the active union member is `offset`.
                    buf.m.offset as _,
                )
            };
            if ptr.is_null() {
                return Err(CameraError::Io("mmap", io::Error::last_os_error()));
            }
            self.buffers.push(Mapped { ptr: ptr.cast(), len });
            self.ioctl("VIDIOC_QBUF", VIDIOC_QBUF, &mut buf)?;
        }
        Ok(())
    }

    fn v4l2_buffer(&self, index: u32) -> sys::v4l2_buffer {
        // SAFETY: plain data; zero is a valid starting value.
        let mut buf: sys::v4l2_buffer = unsafe { core::mem::zeroed() };
        buf.index = index;
        buf.type_ = BUF_TYPE_CAPTURE;
        buf.memory = MEMORY_MMAP;
        buf
    }

    fn ioctl<T>(&self, name: &'static str, request: i32, arg: &mut T) -> Result<(), CameraError> {
        // SAFETY: `request` encodes `size_of::<T>()`, and `arg` is a valid `T` for the call.
        if unsafe { sys::ioctl(self.fd, request, arg as *mut T as *mut c_void) } != 0 {
            return Err(CameraError::Io(name, io::Error::last_os_error()));
        }
        Ok(())
    }
}

impl Drop for Camera<'_> {
    fn drop(&mut self) {
        let mut ty = BUF_TYPE_CAPTURE as i32;
        let _ = self.ioctl("VIDIOC_STREAMOFF", VIDIOC_STREAMOFF, &mut ty);
        for m in self.buffers.drain(..) {
            // SAFETY: mapping created by us in map_buffers.
            unsafe { sys::munmap(m.ptr.cast(), m.len) };
        }
        // SAFETY: fd opened by us.
        unsafe { sys::close(self.fd) };
    }
}

/// A dequeued frame: RGB565, native byte order, `width * height` pixels, row-major.
pub struct Frame<'c, 'd> {
    camera: &'c mut Camera<'d>,
    buf: sys::v4l2_buffer,
}

impl Frame<'_, '_> {
    pub fn width(&self) -> u32 {
        self.camera.width
    }

    pub fn height(&self) -> u32 {
        self.camera.height
    }

    /// Raw frame bytes as written by the ISP.
    pub fn bytes(&self) -> &[u8] {
        let m = &self.camera.buffers[self.buf.index as usize];
        let len = (self.buf.bytesused as usize).min(m.len);
        // SAFETY: the driver hands this buffer to us between DQBUF and QBUF, and we
        // hold `&mut Camera` for that whole window, so nothing else touches it.
        unsafe { core::slice::from_raw_parts(m.ptr, len) }
    }
}

impl Drop for Frame<'_, '_> {
    fn drop(&mut self) {
        let mut buf = self.buf;
        if let Err(e) = self.camera.ioctl("VIDIOC_QBUF", VIDIOC_QBUF, &mut buf) {
            log::error!("failed to requeue camera buffer {}: {e}", buf.index);
        }
    }
}
