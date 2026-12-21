//! Presentation straight to a KMS display through GBM, with no window system: EGL renders into a
//! `gbm_surface` and each presented frame's buffer is put on screen with a DRM page flip.
//!
//! Made for handhelds whose GPU driver only has a GBM window system (the Mali blob on the RK3326,
//! "winsys=gbm"): no X11, no Wayland, one fixed screen. The caller hands over the DRM device as a
//! `RawDisplayHandle::Drm` (file descriptor of an opened `/dev/dri/cardN`, which stays the
//! caller's) or a `RawDisplayHandle::Gbm` (a `gbm_device` the caller made), and a window as
//! `RawWindowHandle::Drm`. The first connected connector and its preferred mode are used.
//!
//! libgbm and libdrm are opened at run time (like libEGL), so nothing new is linked and machines
//! without them lose nothing until a DRM handle is given.

use alloc::{format, string::String, vec::Vec};
use core::{ffi, ptr};
use std::os::fd::RawFd;

use hashbrown::HashMap;

pub(super) mod fenced;

pub(super) const EGL_PLATFORM_GBM_KHR: u32 = 0x31D7;

/// `GBM_FORMAT_XRGB8888` / `DRM_FORMAT_XRGB8888` ('XR24').
const FORMAT_XRGB8888: u32 = 0x3432_5258;
const GBM_BO_USE_SCANOUT: u32 = 1 << 0;
const GBM_BO_USE_RENDERING: u32 = 1 << 2;
const DRM_MODE_PAGE_FLIP_EVENT: u32 = 0x01;
const DRM_MODE_CONNECTED: u32 = 1;
const DRM_MODE_TYPE_PREFERRED: u32 = 1 << 3;
const DRM_DISPLAY_MODE_LEN: usize = 32;

#[repr(C)]
#[derive(Clone, Copy)]
struct DrmModeModeInfo {
    clock: u32,
    hdisplay: u16,
    hsync_start: u16,
    hsync_end: u16,
    htotal: u16,
    hskew: u16,
    vdisplay: u16,
    vsync_start: u16,
    vsync_end: u16,
    vtotal: u16,
    vscan: u16,
    vrefresh: u32,
    flags: u32,
    type_: u32,
    name: [ffi::c_char; DRM_DISPLAY_MODE_LEN],
}

impl core::fmt::Debug for DrmModeModeInfo {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}x{}@{}", self.hdisplay, self.vdisplay, self.vrefresh)
    }
}

#[repr(C)]
struct DrmModeRes {
    count_fbs: ffi::c_int,
    fbs: *mut u32,
    count_crtcs: ffi::c_int,
    crtcs: *mut u32,
    count_connectors: ffi::c_int,
    connectors: *mut u32,
    count_encoders: ffi::c_int,
    encoders: *mut u32,
    min_width: u32,
    max_width: u32,
    min_height: u32,
    max_height: u32,
}

#[repr(C)]
struct DrmModeConnector {
    connector_id: u32,
    encoder_id: u32,
    connector_type: u32,
    connector_type_id: u32,
    connection: u32,
    mm_width: u32,
    mm_height: u32,
    subpixel: u32,
    count_modes: ffi::c_int,
    modes: *mut DrmModeModeInfo,
    count_props: ffi::c_int,
    props: *mut u32,
    prop_values: *mut u64,
    count_encoders: ffi::c_int,
    encoders: *mut u32,
}

#[repr(C)]
struct DrmModeEncoder {
    encoder_id: u32,
    encoder_type: u32,
    crtc_id: u32,
    possible_crtcs: u32,
    possible_clones: u32,
}

#[repr(C)]
struct DrmModeCrtc {
    crtc_id: u32,
    buffer_id: u32,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    mode_valid: ffi::c_int,
    mode: DrmModeModeInfo,
    gamma_size: ffi::c_int,
}

type PageFlipHandler = unsafe extern "C" fn(
    fd: ffi::c_int,
    sequence: ffi::c_uint,
    tv_sec: ffi::c_uint,
    tv_usec: ffi::c_uint,
    user_data: *mut ffi::c_void,
);

/// `drmEventContext`, version 2 (vblank and page flip handlers).
#[repr(C)]
struct DrmEventContext {
    version: ffi::c_int,
    vblank_handler: Option<PageFlipHandler>,
    page_flip_handler: Option<PageFlipHandler>,
}

/// `struct pollfd`.
#[repr(C)]
struct PollFd {
    fd: ffi::c_int,
    events: ffi::c_short,
    revents: ffi::c_short,
}

const POLLIN: ffi::c_short = 1;

/// `struct drm_mode_create_dumb`: a plain buffer the CPU draws and the screen shows.
#[repr(C)]
#[derive(Default)]
struct CreateDumb {
    height: u32,
    width: u32,
    bpp: u32,
    flags: u32,
    handle: u32,
    pitch: u32,
    size: u64,
}

/// `struct drm_mode_map_dumb`.
#[repr(C)]
#[derive(Default)]
struct MapDumb {
    handle: u32,
    pad: u32,
    offset: u64,
}

// The ioctl numbers hold the structs' sizes (32, 16 and 4 bytes).
const DRM_IOCTL_MODE_CREATE_DUMB: ffi::c_ulong = 0xC020_64B2;
const DRM_IOCTL_MODE_MAP_DUMB: ffi::c_ulong = 0xC010_64B3;
const DRM_IOCTL_MODE_DESTROY_DUMB: ffi::c_ulong = 0xC004_64B4;
const _: () = assert!(size_of::<CreateDumb>() == 32 && size_of::<MapDumb>() == 16);
const PROT_READ_WRITE: ffi::c_int = 3;
const MAP_SHARED: ffi::c_int = 1;

extern "C" {
    fn poll(fds: *mut PollFd, nfds: ffi::c_ulong, timeout: ffi::c_int) -> ffi::c_int;
    fn mmap(
        addr: *mut ffi::c_void,
        len: usize,
        prot: ffi::c_int,
        flags: ffi::c_int,
        fd: ffi::c_int,
        offset: i64,
    ) -> *mut ffi::c_void;
    fn munmap(addr: *mut ffi::c_void, len: usize) -> ffi::c_int;
}

/// How long a page flip may take to land before it is given up on: one lands on the next
/// vblank, 17 ms at 60 Hz.
const FLIP_TIMEOUT_MS: ffi::c_int = 500;

type GbmDevice = ffi::c_void;
type GbmSurface = ffi::c_void;
type GbmBo = ffi::c_void;

/// The libgbm and libdrm entry points used here.
struct Lib {
    _gbm: libloading::Library,
    _drm: libloading::Library,
    gbm_create_device: unsafe extern "C" fn(fd: ffi::c_int) -> *mut GbmDevice,
    gbm_device_destroy: unsafe extern "C" fn(*mut GbmDevice),
    gbm_device_get_fd: unsafe extern "C" fn(*mut GbmDevice) -> ffi::c_int,
    gbm_surface_create: unsafe extern "C" fn(
        *mut GbmDevice,
        width: u32,
        height: u32,
        format: u32,
        flags: u32,
    ) -> *mut GbmSurface,
    gbm_surface_destroy: unsafe extern "C" fn(*mut GbmSurface),
    gbm_surface_lock_front_buffer: unsafe extern "C" fn(*mut GbmSurface) -> *mut GbmBo,
    gbm_surface_release_buffer: unsafe extern "C" fn(*mut GbmSurface, *mut GbmBo),
    gbm_surface_has_free_buffers: unsafe extern "C" fn(*mut GbmSurface) -> ffi::c_int,
    /// Returns `union gbm_bo_handle`, 64 bits; the GEM handle is its `u32`.
    /// For images of our own (`fenced`); an old libgbm may lack them.
    gbm_bo_create: Option<
        unsafe extern "C" fn(
            *mut GbmDevice,
            width: u32,
            height: u32,
            format: u32,
            flags: u32,
        ) -> *mut GbmBo,
    >,
    gbm_bo_destroy: Option<unsafe extern "C" fn(*mut GbmBo)>,
    gbm_bo_get_fd: Option<unsafe extern "C" fn(*mut GbmBo) -> ffi::c_int>,
    gbm_bo_get_handle: unsafe extern "C" fn(*mut GbmBo) -> u64,
    gbm_bo_get_stride: unsafe extern "C" fn(*mut GbmBo) -> u32,
    gbm_bo_get_width: unsafe extern "C" fn(*mut GbmBo) -> u32,
    gbm_bo_get_height: unsafe extern "C" fn(*mut GbmBo) -> u32,
    gbm_bo_get_format: unsafe extern "C" fn(*mut GbmBo) -> u32,
    drm_mode_get_resources: unsafe extern "C" fn(fd: ffi::c_int) -> *mut DrmModeRes,
    drm_mode_free_resources: unsafe extern "C" fn(*mut DrmModeRes),
    drm_mode_get_connector:
        unsafe extern "C" fn(fd: ffi::c_int, connector_id: u32) -> *mut DrmModeConnector,
    drm_mode_free_connector: unsafe extern "C" fn(*mut DrmModeConnector),
    drm_mode_get_encoder:
        unsafe extern "C" fn(fd: ffi::c_int, encoder_id: u32) -> *mut DrmModeEncoder,
    drm_mode_free_encoder: unsafe extern "C" fn(*mut DrmModeEncoder),
    drm_mode_get_crtc: unsafe extern "C" fn(fd: ffi::c_int, crtc_id: u32) -> *mut DrmModeCrtc,
    drm_mode_free_crtc: unsafe extern "C" fn(*mut DrmModeCrtc),
    drm_mode_set_crtc: unsafe extern "C" fn(
        fd: ffi::c_int,
        crtc_id: u32,
        buffer_id: u32,
        x: u32,
        y: u32,
        connectors: *mut u32,
        count: ffi::c_int,
        mode: *mut DrmModeModeInfo,
    ) -> ffi::c_int,
    drm_mode_add_fb: unsafe extern "C" fn(
        fd: ffi::c_int,
        width: u32,
        height: u32,
        depth: u8,
        bpp: u8,
        pitch: u32,
        bo_handle: u32,
        buf_id: *mut u32,
    ) -> ffi::c_int,
    drm_mode_add_fb2: unsafe extern "C" fn(
        fd: ffi::c_int,
        width: u32,
        height: u32,
        pixel_format: u32,
        bo_handles: *const u32,
        pitches: *const u32,
        offsets: *const u32,
        buf_id: *mut u32,
        flags: u32,
    ) -> ffi::c_int,
    drm_mode_rm_fb: unsafe extern "C" fn(fd: ffi::c_int, buffer_id: u32) -> ffi::c_int,
    drm_mode_page_flip: unsafe extern "C" fn(
        fd: ffi::c_int,
        crtc_id: u32,
        fb_id: u32,
        flags: u32,
        user_data: *mut ffi::c_void,
    ) -> ffi::c_int,
    drm_handle_event: unsafe extern "C" fn(fd: ffi::c_int, ctx: *mut DrmEventContext) -> ffi::c_int,
    drm_ioctl: unsafe extern "C" fn(
        fd: ffi::c_int,
        request: ffi::c_ulong,
        arg: *mut ffi::c_void,
    ) -> ffi::c_int,
}

fn open_first(names: &[&str]) -> Result<libloading::Library, String> {
    let mut errors = Vec::new();
    for name in names {
        match unsafe { libloading::Library::new(name) } {
            Ok(lib) => return Ok(lib),
            Err(e) => errors.push(format!("{name}: {e}")),
        }
    }
    Err(errors.join("; "))
}

impl Lib {
    fn load() -> Result<Self, String> {
        let gbm = open_first(&["libgbm.so.1", "libgbm.so"])?;
        let drm = open_first(&["libdrm.so.2", "libdrm.so"])?;
        macro_rules! sym {
            ($lib:expr, $name:literal) => {
                *unsafe { $lib.get(concat!($name, "\0").as_bytes()) }
                    .map_err(|e| format!("{}: {e}", $name))?
            };
        }
        Ok(Self {
            gbm_create_device: sym!(gbm, "gbm_create_device"),
            gbm_device_destroy: sym!(gbm, "gbm_device_destroy"),
            gbm_device_get_fd: sym!(gbm, "gbm_device_get_fd"),
            gbm_surface_create: sym!(gbm, "gbm_surface_create"),
            gbm_surface_destroy: sym!(gbm, "gbm_surface_destroy"),
            gbm_surface_lock_front_buffer: sym!(gbm, "gbm_surface_lock_front_buffer"),
            gbm_surface_release_buffer: sym!(gbm, "gbm_surface_release_buffer"),
            gbm_surface_has_free_buffers: sym!(gbm, "gbm_surface_has_free_buffers"),
            gbm_bo_create: unsafe { gbm.get(b"gbm_bo_create\0") }.ok().map(|f| *f),
            gbm_bo_destroy: unsafe { gbm.get(b"gbm_bo_destroy\0") }.ok().map(|f| *f),
            gbm_bo_get_fd: unsafe { gbm.get(b"gbm_bo_get_fd\0") }.ok().map(|f| *f),
            gbm_bo_get_handle: sym!(gbm, "gbm_bo_get_handle"),
            gbm_bo_get_stride: sym!(gbm, "gbm_bo_get_stride"),
            gbm_bo_get_width: sym!(gbm, "gbm_bo_get_width"),
            gbm_bo_get_height: sym!(gbm, "gbm_bo_get_height"),
            gbm_bo_get_format: sym!(gbm, "gbm_bo_get_format"),
            drm_mode_get_resources: sym!(drm, "drmModeGetResources"),
            drm_mode_free_resources: sym!(drm, "drmModeFreeResources"),
            drm_mode_get_connector: sym!(drm, "drmModeGetConnector"),
            drm_mode_free_connector: sym!(drm, "drmModeFreeConnector"),
            drm_mode_get_encoder: sym!(drm, "drmModeGetEncoder"),
            drm_mode_free_encoder: sym!(drm, "drmModeFreeEncoder"),
            drm_mode_get_crtc: sym!(drm, "drmModeGetCrtc"),
            drm_mode_free_crtc: sym!(drm, "drmModeFreeCrtc"),
            drm_mode_set_crtc: sym!(drm, "drmModeSetCrtc"),
            drm_mode_add_fb: sym!(drm, "drmModeAddFB"),
            drm_mode_add_fb2: sym!(drm, "drmModeAddFB2"),
            drm_mode_rm_fb: sym!(drm, "drmModeRmFB"),
            drm_mode_page_flip: sym!(drm, "drmModePageFlip"),
            drm_handle_event: sym!(drm, "drmHandleEvent"),
            drm_ioctl: sym!(drm, "drmIoctl"),
            _gbm: gbm,
            _drm: drm,
        })
    }
}

/// The connector, CRTC and mode frames go to.
#[derive(Debug, Clone, Copy)]
struct Output {
    connector_id: u32,
    crtc_id: u32,
    mode: DrmModeModeInfo,
}

/// The DRM device and its GBM device, shared by the instance and its surfaces.
pub(super) struct KmsDisplay {
    lib: Lib,
    fd: RawFd,
    gbm: *mut GbmDevice,
    /// Whether `gbm` was made here (and so is destroyed here).
    owns_gbm: bool,
    output: Output,
    /// The CRTC's state before the first frame, put back on drop.
    saved_crtc: *mut DrmModeCrtc,
    /// Framebuffers of destroyed swapchains still on screen: removed once the next swapchain
    /// sets the mode, so the screen keeps the last frame instead of going dark between them.
    retired: std::sync::Mutex<Vec<u32>>,
    /// Swapchains made so far, for the log.
    swapchains: core::sync::atomic::AtomicU32,
    /// The swapchain whose page flip the CRTC has queued, if any. The kernel queues one flip a
    /// CRTC, and every swapchain reads its events from the same descriptor: the next mode set
    /// or flip, from whichever swapchain (a replaced surface stays alive beside the new one),
    /// first takes this one's event.
    in_flight: std::sync::Mutex<Option<u32>>,
    /// Held by a presenting thread (`fenced`) from a flip to its event, so two of them never
    /// queue on the CRTC at once.
    screen: std::sync::Mutex<()>,
    /// The swapchains alive, by serial. A renderer that replaces another can make its window
    /// surface while the old one still exists; the old one then lets go of every buffer it
    /// holds (`park`), or the Mali driver, short of buffers, waits for them forever.
    live: std::sync::Mutex<Vec<(u32, std::sync::Weak<std::sync::Mutex<Buffers>>)>>,
    /// A screen simulated on a render node (`WGPU_KMS_SIMULATE=WxH`), for testing off the
    /// device: every buffer is locked, kept and given back as with a real screen, and the
    /// mode set, page flips and framebuffers are skipped.
    simulated: bool,
    /// The loading screen over the game's first frames (`kms_splash`), if this start has one.
    splash: Option<super::kms_splash::Splash>,
}

unsafe impl Send for KmsDisplay {}
unsafe impl Sync for KmsDisplay {}

impl core::fmt::Debug for KmsDisplay {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("KmsDisplay")
            .field("fd", &self.fd)
            .field("output", &self.output)
            .finish_non_exhaustive()
    }
}

impl KmsDisplay {
    /// From an opened DRM device (`/dev/dri/cardN`); the descriptor stays the caller's.
    pub(super) fn from_drm_fd(fd: RawFd) -> Result<Self, String> {
        let lib = Lib::load()?;
        let gbm = unsafe { (lib.gbm_create_device)(fd) };
        if gbm.is_null() {
            return Err(format!("gbm_create_device({fd}) failed"));
        }
        Self::finish(lib, fd, gbm, true)
    }

    /// From a `gbm_device` the caller made.
    pub(super) fn from_gbm_device(gbm: *mut ffi::c_void) -> Result<Self, String> {
        let lib = Lib::load()?;
        let fd = unsafe { (lib.gbm_device_get_fd)(gbm) };
        if fd < 0 {
            return Err(String::from("gbm_device_get_fd failed"));
        }
        Self::finish(lib, fd, gbm, false)
    }

    fn finish(lib: Lib, fd: RawFd, gbm: *mut GbmDevice, owns_gbm: bool) -> Result<Self, String> {
        if let Some((w, h)) = std::env::var("WGPU_KMS_SIMULATE").ok().and_then(|v| {
            let (w, h) = v.split_once('x')?;
            Some((w.parse::<u16>().ok()?, h.parse::<u16>().ok()?))
        }) {
            let mut mode: DrmModeModeInfo = unsafe { core::mem::zeroed() };
            mode.hdisplay = w;
            mode.vdisplay = h;
            mode.vrefresh = 60;
            log::warn!("KMS: simulated {w}x{h} screen: nothing is shown");
            let mut display = Self {
                lib,
                fd,
                gbm,
                owns_gbm,
                output: Output {
                    connector_id: 0,
                    crtc_id: 0,
                    mode,
                },
                saved_crtc: ptr::null_mut(),
                retired: std::sync::Mutex::new(Vec::new()),
                swapchains: core::sync::atomic::AtomicU32::new(0),
                in_flight: std::sync::Mutex::new(None),
            screen: std::sync::Mutex::new(()),
                live: std::sync::Mutex::new(Vec::new()),
                simulated: true,
                splash: None,
            };
            display.start_splash();
            return Ok(display);
        }
        let output = match unsafe { find_output(&lib, fd) } {
            Ok(output) => output,
            Err(e) => {
                if owns_gbm {
                    unsafe { (lib.gbm_device_destroy)(gbm) };
                }
                return Err(e);
            }
        };
        let saved_crtc = unsafe { (lib.drm_mode_get_crtc)(fd, output.crtc_id) };
        log::info!(
            "KMS: connector {} on CRTC {}, mode {:?}",
            output.connector_id,
            output.crtc_id,
            output.mode
        );
        let mut display = Self {
            lib,
            fd,
            gbm,
            owns_gbm,
            output,
            saved_crtc,
            retired: std::sync::Mutex::new(Vec::new()),
            swapchains: core::sync::atomic::AtomicU32::new(0),
            in_flight: std::sync::Mutex::new(None),
            screen: std::sync::Mutex::new(()),
            live: std::sync::Mutex::new(Vec::new()),
            simulated: false,
            splash: None,
        };
        display.start_splash();
        Ok(display)
    }

    /// Puts the loading screen up, when this start has one. Without it the game's own frames
    /// show from the first, so a failure here only costs the animation.
    fn start_splash(&mut self) {
        let Some(config) = super::kms_splash::config() else {
            return;
        };
        match self.splash_on_screen(config) {
            Ok(splash) => {
                log::info!("KMS: loading screen on screen");
                self.splash = Some(splash);
            }
            Err(e) => log::warn!("KMS: no loading screen: {e}"),
        }
    }

    fn splash_on_screen(
        &self,
        config: super::kms_splash::Config,
    ) -> Result<super::kms_splash::Splash, String> {
        use super::kms_splash::{first_picture, Pixels, Splash};
        let (w, h) = self.size();
        let (width, height) = (w as usize, h as usize);
        if self.simulated {
            let mem = Vec::leak(alloc::vec![0u8; width * height * 4]);
            let pixels = Pixels {
                mem: mem.as_mut_ptr(),
                len: mem.len(),
                pitch: width * 4,
                width,
                height,
            };
            let base = first_picture(&pixels);
            // `WGPU_KMS_SPLASH_DUMP=<file>`: the last picture's raw pixels, for a test to look at.
            return Splash::start(config, pixels, base, |pixels| {
                if let Some(path) = std::env::var_os("WGPU_KMS_SPLASH_DUMP") {
                    let bytes = unsafe { core::slice::from_raw_parts(pixels.mem, pixels.len) };
                    let _ = std::fs::write(path, bytes);
                }
            });
        }
        let mut dumb = CreateDumb {
            height: h,
            width: w,
            bpp: 32,
            ..Default::default()
        };
        let ioctl = |request, arg: *mut ffi::c_void| unsafe {
            (self.lib.drm_ioctl)(self.fd, request, arg)
        };
        if ioctl(DRM_IOCTL_MODE_CREATE_DUMB, ptr::from_mut(&mut dumb).cast()) != 0 {
            return Err(format!("dumb buffer: {}", std::io::Error::last_os_error()));
        }
        // The framebuffer and the mapping keep the memory: the handle goes at the end of this.
        let mut handle = dumb.handle;
        let result = (|| {
            let mut map = MapDumb {
                handle,
                ..Default::default()
            };
            if ioctl(DRM_IOCTL_MODE_MAP_DUMB, ptr::from_mut(&mut map).cast()) != 0 {
                return Err(format!("mapping: {}", std::io::Error::last_os_error()));
            }
            let len = dumb.size as usize;
            let mem = unsafe {
                mmap(ptr::null_mut(), len, PROT_READ_WRITE, MAP_SHARED, self.fd, map.offset as i64)
            };
            if mem as isize == -1 {
                return Err(format!("mmap: {}", std::io::Error::last_os_error()));
            }
            let pixels = Pixels {
                mem: mem.cast(),
                len,
                pitch: dumb.pitch as usize,
                width,
                height,
            };
            let unmap = |pixels: Pixels| unsafe {
                munmap(pixels.mem.cast(), pixels.len);
            };
            let base = first_picture(&pixels);
            let mut fb = 0;
            let ret = unsafe {
                (self.lib.drm_mode_add_fb)(self.fd, w, h, 24, 32, dumb.pitch, handle, &mut fb)
            };
            if ret != 0 {
                unmap(pixels);
                return Err(format!("drmModeAddFB failed ({ret})"));
            }
            let mut connector = self.output.connector_id;
            let mut mode = self.output.mode;
            let ret = unsafe {
                (self.lib.drm_mode_set_crtc)(
                    self.fd,
                    self.output.crtc_id,
                    fb,
                    0,
                    0,
                    &mut connector,
                    1,
                    &mut mode,
                )
            };
            if ret != 0 {
                self.rm_fb(fb);
                unmap(pixels);
                return Err(format!("drmModeSetCrtc failed ({ret})"));
            }
            // Removed once the game's first frame has replaced it on screen.
            self.retired.lock().unwrap_or_else(|e| e.into_inner()).push(fb);
            Splash::start(config, pixels, base, unmap)
        })();
        ioctl(DRM_IOCTL_MODE_DESTROY_DUMB, ptr::from_mut(&mut handle).cast());
        result
    }

    /// The native display EGL takes on the GBM platform.
    pub(super) fn gbm_device(&self) -> *mut ffi::c_void {
        self.gbm
    }

    /// The screen's size in pixels, from its mode.
    pub(super) fn size(&self) -> (u32, u32) {
        (
            u32::from(self.output.mode.hdisplay),
            u32::from(self.output.mode.vdisplay),
        )
    }

    /// A GBM surface EGL can render into and the screen can show. `format` is the EGL config's
    /// native visual (a DRM fourcc), or 0 for XRGB8888.
    pub(super) fn create_swapchain(
        &self,
        width: u32,
        height: u32,
        format: u32,
    ) -> Result<KmsSwapchain, String> {
        let (mode_w, mode_h) = self.size();
        if (width, height) != (mode_w, mode_h) {
            log::warn!(
                "KMS: surface {width}x{height} differs from the screen's mode {mode_w}x{mode_h}; \
                 the mode set may fail"
            );
        }
        let format = if format == 0 { FORMAT_XRGB8888 } else { format };
        let _step = super::gl_trace::step(|| format!("gbm_surface_create {width}x{height} {format:#x}"));
        let surface = unsafe {
            (self.lib.gbm_surface_create)(
                self.gbm,
                width,
                height,
                format,
                GBM_BO_USE_SCANOUT | GBM_BO_USE_RENDERING,
            )
        };
        if surface.is_null() {
            return Err(format!(
                "gbm_surface_create({width}x{height}, format {format:#x}) failed"
            ));
        }
        let serial = self
            .swapchains
            .fetch_add(1, core::sync::atomic::Ordering::Relaxed)
            + 1;
        let bufs = std::sync::Arc::new(std::sync::Mutex::new(Buffers {
            surface,
            on_screen: ptr::null_mut(),
            queued: ptr::null_mut(),
            flip_pending: false,
            shown_fb: None,
            queued_fb: None,
            parked: false,
            locked: core::sync::atomic::AtomicI32::new(0),
        }));
        // Any flip still queued lands first, so the buffers parked below are the right ones.
        self.drain_flip();
        {
            let mut live = self.live.lock().unwrap_or_else(|e| e.into_inner());
            live.retain(|(_, weak)| weak.strong_count() > 0);
            log::info!(
                "KMS: surface {serial}: {width}x{height}, format {format:#x} ({} other surface(s) alive)",
                live.len()
            );
            for (other, weak) in live.iter() {
                if let Some(other_bufs) = weak.upgrade() {
                    let mut b = lock_buffers(&other_bufs);
                    if !b.parked {
                        self.park(&mut b);
                        log::info!(
                            "KMS: surface {other} let go of its buffers for surface {serial}"
                        );
                    }
                }
            }
            live.push((serial, std::sync::Arc::downgrade(&bufs)));
        }
        Ok(KmsSwapchain {
            width,
            height,
            format,
            fenced: None,
            fenced_tried: false,
            serial,
            surface,
            bufs,
            mode_set: false,
            failed: false,
            framebuffers: HashMap::new(),
        })
    }

    /// Shows the frame EGL just swapped: locks it, sets the mode on the first frame and page
    /// flips after that. Waits for the previous flip first, so at most one is in flight and
    /// the buffer it replaced goes back to GBM.
    pub(super) fn present(&self, sc: &mut KmsSwapchain) -> Result<(), String> {
        let result = self.present_inner(sc);
        if let Err(e) = &result {
            // Each failure is a frame that never reaches the screen: say why, once a surface.
            if !sc.failed {
                log::error!("KMS: surface {}: frame not shown: {e}", sc.serial);
                sc.failed = true;
            }
        }
        result
    }

    fn present_inner(&self, sc: &mut KmsSwapchain) -> Result<(), String> {
        self.wait_for_flip(sc);
        let bo = {
            let _step = super::gl_trace::step(|| format!("surface {}: gbm_surface_lock_front_buffer", sc.serial));
            unsafe { (self.lib.gbm_surface_lock_front_buffer)(sc.surface) }
        };
        if bo.is_null() {
            return Err(String::from("gbm_surface_lock_front_buffer failed"));
        }
        // The loading screen is up: the frame is drawn but not shown, and its buffer goes
        // straight back to GBM; the first frame after it sets the mode.
        if self.splash.as_ref().is_some_and(super::kms_splash::Splash::holds) {
            unsafe { (self.lib.gbm_surface_release_buffer)(sc.surface, bo) };
            return Ok(());
        }
        let locked = lock_buffers(&sc.bufs)
            .locked
            .fetch_add(1, core::sync::atomic::Ordering::Relaxed)
            + 1;
        let _step = super::gl_trace::step(|| format!("surface {}: show buffer {bo:?} ({locked} locked)", sc.serial));
        let fb = match self.framebuffer_for(sc, bo) {
            Ok(fb) => fb,
            Err(e) => {
                self.release(&lock_buffers(&sc.bufs), bo);
                return Err(e);
            }
        };
        self.drain_flip();
        if !sc.mode_set {
            let mut connector = self.output.connector_id;
            let mut mode = self.output.mode;
            let ret = if self.simulated {
                0
            } else {
                let _step = super::gl_trace::step(|| format!("surface {}: drmModeSetCrtc fb {fb}", sc.serial));
                unsafe {
                (self.lib.drm_mode_set_crtc)(
                    self.fd,
                    self.output.crtc_id,
                    fb,
                    0,
                    0,
                    &mut connector,
                    1,
                    &mut mode,
                )
                }
            };
            if ret != 0 {
                self.release(&lock_buffers(&sc.bufs), bo);
                return Err(format!(
                    "drmModeSetCrtc failed ({ret}); is another program holding the screen \
                     (DRM master)?"
                ));
            }
            sc.mode_set = true;
            sc.failed = false;
            log::info!("KMS: surface {} on screen", sc.serial);
            {
                let mut b = lock_buffers(&sc.bufs);
                self.release(&b, b.on_screen);
                b.on_screen = bo;
                b.shown_fb = Some(fb);
                b.parked = false;
            }
            self.remove_retired();
            if let Some(splash) = &self.splash {
                splash.game_shown();
            }
            return Ok(());
        }
        let ret = if self.simulated {
            0
        } else {
            let _step = super::gl_trace::step(|| format!("surface {}: drmModePageFlip fb {fb}", sc.serial));
            unsafe {
                (self.lib.drm_mode_page_flip)(
                    self.fd,
                    self.output.crtc_id,
                    fb,
                    DRM_MODE_PAGE_FLIP_EVENT,
                    ptr::null_mut(),
                )
            }
        };
        if ret != 0 {
            self.release(&lock_buffers(&sc.bufs), bo);
            return Err(format!("drmModePageFlip failed ({ret})"));
        }
        {
            let mut b = lock_buffers(&sc.bufs);
            b.queued = bo;
            b.queued_fb = Some(fb);
            b.flip_pending = true;
            b.parked = false;
        }
        sc.failed = false;
        *self.lock_in_flight() = Some(sc.serial);
        // With one buffer on screen and one queued, a GBM surface of two buffers has none left
        // for the next frame: wait for the flip now instead of stalling the next render, unless
        // the next present waits for it before it draws (`before_swap`).
        if !late_flip_wait() && unsafe { (self.lib.gbm_surface_has_free_buffers)(sc.surface) } == 0 {
            self.wait_for_flip(sc);
        }
        Ok(())
    }

    /// Before a present draws into the next GBM buffer: with `WGPU_KMS_FLIP_WAIT=late`, the
    /// previous frame's flip is waited for here instead of right after it was queued, so the
    /// display's vblank passes while the CPU works on the frame.
    pub(super) fn before_swap(&self, sc: &mut KmsSwapchain) {
        if late_flip_wait() {
            self.wait_for_flip(sc);
        }
    }

    /// Blocks until this swapchain's flip, if one is queued, is on screen, and moves its
    /// buffers along: the one shown replaces the one it covered, which goes back to GBM.
    fn wait_for_flip(&self, sc: &mut KmsSwapchain) {
        if !lock_buffers(&sc.bufs).flip_pending {
            return;
        }
        if *self.lock_in_flight() == Some(sc.serial) {
            self.drain_flip();
        }
        // Else another swapchain's mode set or flip already took this flip's event.
        self.complete_flip(&mut lock_buffers(&sc.bufs));
    }

    /// A flip landed: its buffer is the one shown, and the one it covered goes back to GBM.
    fn complete_flip(&self, b: &mut Buffers) {
        if !b.flip_pending {
            return;
        }
        b.flip_pending = false;
        self.release(b, b.on_screen);
        b.on_screen = core::mem::replace(&mut b.queued, ptr::null_mut());
        b.shown_fb = b.queued_fb.take();
    }

    /// Gives every buffer a replaced swapchain holds back to GBM. Its frame stays on screen
    /// (the kernel keeps a framebuffer's memory) until the new swapchain's first frame.
    fn park(&self, b: &mut Buffers) {
        self.complete_flip(b);
        self.release(b, b.on_screen);
        b.on_screen = ptr::null_mut();
        b.parked = true;
    }

    fn lock_in_flight(&self) -> std::sync::MutexGuard<'_, Option<u32>> {
        self.in_flight.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Takes the event of the flip the CRTC has queued, from any swapchain, waiting at most
    /// [`FLIP_TIMEOUT_MS`]: never blocks for good on an event that will not come.
    fn drain_flip(&self) {
        unsafe extern "C" fn flipped(
            _fd: ffi::c_int,
            _sequence: ffi::c_uint,
            _sec: ffi::c_uint,
            _usec: ffi::c_uint,
            _user: *mut ffi::c_void,
        ) {
        }
        let mut in_flight = self.lock_in_flight();
        let Some(serial) = *in_flight else {
            return;
        };
        if self.simulated {
            *in_flight = None;
            return;
        }
        let mut fds = PollFd {
            fd: self.fd,
            events: POLLIN,
            revents: 0,
        };
        let _step = super::gl_trace::step(|| format!("surface {serial}: wait for the page flip event"));
        let _wait = super::gl_stats::time(super::gl_stats::Part::FlipWait);
        let mut ready = unsafe { poll(&mut fds, 1, FLIP_TIMEOUT_MS) };
        if ready < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
            ready = unsafe { poll(&mut fds, 1, FLIP_TIMEOUT_MS) };
        }
        if ready > 0 {
            let mut ctx = DrmEventContext {
                version: 2,
                vblank_handler: None,
                page_flip_handler: Some(flipped),
            };
            // Readable: this read returns at once with the queued events.
            let ret = unsafe { (self.lib.drm_handle_event)(self.fd, &mut ctx) };
            if ret != 0 {
                log::warn!("KMS: drmHandleEvent failed ({ret})");
            }
        } else {
            log::warn!(
                "KMS: surface {serial}: no page flip event within {FLIP_TIMEOUT_MS} ms \
                 (poll returned {ready}); going on without it"
            );
        }
        *in_flight = None;
    }

    fn release(&self, b: &Buffers, bo: *mut GbmBo) {
        if !bo.is_null() {
            let _step = super::gl_trace::step(|| format!("gbm_surface_release_buffer {bo:?}"));
            unsafe { (self.lib.gbm_surface_release_buffer)(b.surface, bo) };
            b.locked.fetch_sub(1, core::sync::atomic::Ordering::Relaxed);
        }
    }

    fn framebuffer_for(&self, sc: &mut KmsSwapchain, bo: *mut GbmBo) -> Result<u32, String> {
        if let Some(&fb) = sc.framebuffers.get(&(bo as usize)) {
            return Ok(fb);
        }
        if self.simulated {
            let fb = sc.framebuffers.len() as u32 + 1;
            sc.framebuffers.insert(bo as usize, fb);
            return Ok(fb);
        }
        let (width, height, stride, format, handle) = unsafe {
            (
                (self.lib.gbm_bo_get_width)(bo),
                (self.lib.gbm_bo_get_height)(bo),
                (self.lib.gbm_bo_get_stride)(bo),
                (self.lib.gbm_bo_get_format)(bo),
                (self.lib.gbm_bo_get_handle)(bo) as u32,
            )
        };
        let fb = self.add_fb(width, height, stride, format, handle)?;
        sc.framebuffers.insert(bo as usize, fb);
        Ok(fb)
    }

    /// A DRM framebuffer over a buffer (its GEM handle).
    fn add_fb(
        &self,
        width: u32,
        height: u32,
        stride: u32,
        format: u32,
        handle: u32,
    ) -> Result<u32, String> {
        if self.simulated {
            return Ok(0);
        }
        let mut fb = 0;
        let handles = [handle, 0, 0, 0];
        let pitches = [stride, 0, 0, 0];
        let offsets = [0u32; 4];
        let mut ret = unsafe {
            (self.lib.drm_mode_add_fb2)(
                self.fd,
                width,
                height,
                format,
                handles.as_ptr(),
                pitches.as_ptr(),
                offsets.as_ptr(),
                &mut fb,
                0,
            )
        };
        if ret != 0 {
            // Older drivers: the legacy call, 24-bit depth in 32-bit pixels.
            ret = unsafe {
                (self.lib.drm_mode_add_fb)(self.fd, width, height, 24, 32, stride, handle, &mut fb)
            };
        }
        if ret != 0 {
            return Err(format!(
                "drmModeAddFB for a {width}x{height} buffer (format {format:#x}) failed ({ret})"
            ));
        }
        Ok(fb)
    }

    /// Sets the screen's mode with `fb` on it.
    fn set_crtc(&self, fb: u32) -> Result<(), String> {
        if self.simulated {
            return Ok(());
        }
        let _step = super::gl_trace::step(|| format!("drmModeSetCrtc fb {fb}"));
        let (mut connector, mut mode) = (self.output.connector_id, self.output.mode);
        let ret = unsafe {
            (self.lib.drm_mode_set_crtc)(
                self.fd,
                self.output.crtc_id,
                fb,
                0,
                0,
                &mut connector,
                1,
                &mut mode,
            )
        };
        if ret != 0 {
            return Err(format!(
                "drmModeSetCrtc failed ({ret}); is another program holding the screen (DRM \
                 master)?"
            ));
        }
        Ok(())
    }

    /// Queues `fb` for the next vblank.
    fn page_flip(&self, fb: u32) -> Result<(), String> {
        let _step = super::gl_trace::step(|| format!("drmModePageFlip fb {fb}"));
        let ret = unsafe {
            (self.lib.drm_mode_page_flip)(
                self.fd,
                self.output.crtc_id,
                fb,
                DRM_MODE_PAGE_FLIP_EVENT,
                ptr::null_mut(),
            )
        };
        if ret != 0 {
            return Err(format!("drmModePageFlip failed ({ret})"));
        }
        Ok(())
    }

    /// Tears a swapchain down after its EGL surface is gone. Its frame on screen stays there
    /// (removing a scanned-out framebuffer turns the CRTC off) until the next swapchain's
    /// first frame replaces it.
    pub(super) fn destroy_swapchain(&self, mut sc: KmsSwapchain) {
        self.wait_for_flip(&mut sc);
        let (shown, on_screen) = {
            let b = lock_buffers(&sc.bufs);
            (b.shown_fb, b.on_screen)
        };
        for (_, fb) in sc.framebuffers.drain() {
            if Some(fb) == shown {
                self.retired
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(fb);
            } else {
                self.rm_fb(fb);
            }
        }
        {
            let mut b = lock_buffers(&sc.bufs);
            self.release(&b, on_screen);
            b.on_screen = ptr::null_mut();
            b.parked = true;
            let free = unsafe { (self.lib.gbm_surface_has_free_buffers)(sc.surface) };
            let locked = b.locked.load(core::sync::atomic::Ordering::Relaxed);
            let message = format!(
                "KMS: surface {} goes: {locked} buffer(s) still locked, free buffers: {}, \
                 queued {:?}, flip pending {}",
                sc.serial,
                free != 0,
                b.queued,
                b.flip_pending
            );
            if locked != 0 {
                log::warn!("{message}");
            } else {
                log::info!("{message}");
            }
        }
        let _step = super::gl_trace::step(|| format!("surface {}: gbm_surface_destroy", sc.serial));
        unsafe { (self.lib.gbm_surface_destroy)(sc.surface) };
    }
}

impl KmsDisplay {
    fn rm_fb(&self, fb: u32) {
        if !self.simulated {
            unsafe { (self.lib.drm_mode_rm_fb)(self.fd, fb) };
        }
    }

    fn remove_retired(&self) {
        let retired = core::mem::take(&mut *self.retired.lock().unwrap_or_else(|e| e.into_inner()));
        for fb in retired {
            self.rm_fb(fb);
        }
    }
}

impl Drop for KmsDisplay {
    fn drop(&mut self) {
        if let Some(splash) = &self.splash {
            splash.stop();
        }
        if !self.saved_crtc.is_null() {
            let saved = unsafe { &mut *self.saved_crtc };
            let mut connector = self.output.connector_id;
            unsafe {
                (self.lib.drm_mode_set_crtc)(
                    self.fd,
                    saved.crtc_id,
                    saved.buffer_id,
                    saved.x,
                    saved.y,
                    &mut connector,
                    1,
                    &mut saved.mode,
                );
                (self.lib.drm_mode_free_crtc)(self.saved_crtc);
            }
        }
        self.remove_retired();
        if self.owns_gbm {
            unsafe { (self.lib.gbm_device_destroy)(self.gbm) };
        }
    }
}

/// The GBM surface behind one EGL window surface, and the buffers it has on screen.
pub(super) struct KmsSwapchain {
    /// Which swapchain of the display this is, for the log.
    serial: u32,
    surface: *mut GbmSurface,
    width: u32,
    height: u32,
    format: u32,
    /// Presenting behind fences, when asked for and the driver can (`fenced`).
    pub(super) fenced: Option<fenced::Fenced>,
    /// `fenced` was tried: a driver that cannot do it is not asked again.
    pub(super) fenced_tried: bool,
    /// The buffers it holds, shared with the display, which parks them when a new swapchain
    /// replaces this one.
    bufs: std::sync::Arc<std::sync::Mutex<Buffers>>,
    mode_set: bool,
    /// A failed present was logged since the last frame shown.
    failed: bool,
    /// DRM framebuffers by buffer object; GBM reuses its few buffers.
    framebuffers: HashMap<usize, u32>,
}

unsafe impl Send for KmsSwapchain {}
unsafe impl Sync for KmsSwapchain {}

impl core::fmt::Debug for KmsSwapchain {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("KmsSwapchain")
            .field("framebuffers", &self.framebuffers.len())
            .field("serial", &self.serial)
            .finish_non_exhaustive()
    }
}

/// The GBM buffers a swapchain holds locked.
struct Buffers {
    surface: *mut GbmSurface,
    /// The buffer being scanned out (null once parked).
    on_screen: *mut GbmBo,
    /// The buffer a pending flip will show.
    queued: *mut GbmBo,
    flip_pending: bool,
    /// The framebuffer on screen, and the one the pending flip shows.
    shown_fb: Option<u32>,
    queued_fb: Option<u32>,
    /// Its buffers went back to GBM for a newer swapchain.
    parked: bool,
    /// Buffers locked from GBM and not given back yet.
    locked: core::sync::atomic::AtomicI32,
}

unsafe impl Send for Buffers {}

fn lock_buffers(b: &std::sync::Mutex<Buffers>) -> std::sync::MutexGuard<'_, Buffers> {
    b.lock().unwrap_or_else(|e| e.into_inner())
}

impl KmsSwapchain {
    /// The native window EGL takes on the GBM platform.
    pub(super) fn native_window(&self) -> *mut ffi::c_void {
        self.surface
    }
}

/// The first connected connector, its preferred mode (or first), and a CRTC that can drive it.
unsafe fn find_output(lib: &Lib, fd: RawFd) -> Result<Output, String> {
    let res = unsafe { (lib.drm_mode_get_resources)(fd) };
    if res.is_null() {
        return Err(format!(
            "drmModeGetResources({fd}) failed: not a KMS device?"
        ));
    }
    let res_ref = unsafe { &*res };
    let ids = |p: *mut u32, n: ffi::c_int| -> Vec<u32> {
        if p.is_null() || n <= 0 {
            Vec::new()
        } else {
            unsafe { core::slice::from_raw_parts(p, n as usize) }.to_vec()
        }
    };
    let connectors = ids(res_ref.connectors, res_ref.count_connectors);
    let crtcs = ids(res_ref.crtcs, res_ref.count_crtcs);
    unsafe { (lib.drm_mode_free_resources)(res) };

    for connector_id in connectors {
        let conn = unsafe { (lib.drm_mode_get_connector)(fd, connector_id) };
        if conn.is_null() {
            continue;
        }
        let found = unsafe { output_for(lib, fd, &*conn, &crtcs) };
        unsafe { (lib.drm_mode_free_connector)(conn) };
        if let Some(output) = found {
            return Ok(output);
        }
    }
    Err(String::from(
        "no connected display with a mode and a free CRTC",
    ))
}

unsafe fn output_for(
    lib: &Lib,
    fd: RawFd,
    conn: &DrmModeConnector,
    crtcs: &[u32],
) -> Option<Output> {
    if conn.connection != DRM_MODE_CONNECTED || conn.count_modes <= 0 || conn.modes.is_null() {
        return None;
    }
    let modes = unsafe { core::slice::from_raw_parts(conn.modes, conn.count_modes as usize) };
    let mode = *modes
        .iter()
        .find(|m| m.type_ & DRM_MODE_TYPE_PREFERRED != 0)
        .unwrap_or(&modes[0]);

    // The CRTC the connector's encoder already drives, else the first one an encoder allows.
    let mut crtc_id = 0;
    if conn.encoder_id != 0 {
        let enc = unsafe { (lib.drm_mode_get_encoder)(fd, conn.encoder_id) };
        if !enc.is_null() {
            crtc_id = unsafe { (*enc).crtc_id };
            unsafe { (lib.drm_mode_free_encoder)(enc) };
        }
    }
    if crtc_id == 0 && !conn.encoders.is_null() {
        let encoders = unsafe {
            core::slice::from_raw_parts(conn.encoders, conn.count_encoders.max(0) as usize)
        };
        'search: for &encoder_id in encoders {
            let enc = unsafe { (lib.drm_mode_get_encoder)(fd, encoder_id) };
            if enc.is_null() {
                continue;
            }
            let possible = unsafe { (*enc).possible_crtcs };
            unsafe { (lib.drm_mode_free_encoder)(enc) };
            for (i, &id) in crtcs.iter().enumerate() {
                if i < 32 && possible & (1 << i) != 0 {
                    crtc_id = id;
                    break 'search;
                }
            }
        }
    }
    (crtc_id != 0).then_some(Output {
        connector_id: conn.connector_id,
        crtc_id,
        mode,
    })
}

/// An instance error for a DRM/GBM display that could not be opened.
pub(super) fn display_error(message: String) -> crate::InstanceError {
    crate::InstanceError::new(format!("KMS/GBM display: {message}"))
}

// drmModeModeInfo is 68 bytes in libdrm's ABI.
const _: () = assert!(size_of::<DrmModeModeInfo>() == 68);

/// `WGPU_KMS_FLIP_WAIT=late`: wait for a page flip at the next present, not right after it.
fn late_flip_wait() -> bool {
    static LATE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *LATE.get_or_init(|| {
        let late = std::env::var("WGPU_KMS_FLIP_WAIT").as_deref() == Ok("late");
        if late {
            log::info!("KMS: page flips waited for at the next present");
        }
        late
    })
}
