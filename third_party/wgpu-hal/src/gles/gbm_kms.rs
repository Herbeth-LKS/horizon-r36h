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
        Ok(Self {
            lib,
            fd,
            gbm,
            owns_gbm,
            output,
            saved_crtc,
        })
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
        Ok(KmsSwapchain {
            surface,
            on_screen: ptr::null_mut(),
            queued: ptr::null_mut(),
            flip_pending: false,
            mode_set: false,
            framebuffers: HashMap::new(),
        })
    }

    /// Shows the frame EGL just swapped: locks it, sets the mode on the first frame and page
    /// flips after that. Waits for the previous flip first, so at most one is in flight and
    /// the buffer it replaced goes back to GBM.
    pub(super) fn present(&self, sc: &mut KmsSwapchain) -> Result<(), String> {
        self.wait_for_flip(sc);
        let bo = unsafe { (self.lib.gbm_surface_lock_front_buffer)(sc.surface) };
        if bo.is_null() {
            return Err(String::from("gbm_surface_lock_front_buffer failed"));
        }
        let fb = match self.framebuffer_for(sc, bo) {
            Ok(fb) => fb,
            Err(e) => {
                unsafe { (self.lib.gbm_surface_release_buffer)(sc.surface, bo) };
                return Err(e);
            }
        };
        if !sc.mode_set {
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
                unsafe { (self.lib.gbm_surface_release_buffer)(sc.surface, bo) };
                return Err(format!(
                    "drmModeSetCrtc failed ({ret}); is another program holding the screen \
                     (DRM master)?"
                ));
            }
            sc.mode_set = true;
            self.release(sc, sc.on_screen);
            sc.on_screen = bo;
            return Ok(());
        }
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
            unsafe { (self.lib.gbm_surface_release_buffer)(sc.surface, bo) };
            return Err(format!("drmModePageFlip failed ({ret})"));
        }
        sc.queued = bo;
        sc.flip_pending = true;
        // With one buffer on screen and one queued, a GBM surface of two buffers has none left
        // for the next frame: wait for the flip now instead of stalling the next render.
        if unsafe { (self.lib.gbm_surface_has_free_buffers)(sc.surface) } == 0 {
            self.wait_for_flip(sc);
        }
        Ok(())
    }

    /// Blocks until the flip in flight, if any, is on screen.
    fn wait_for_flip(&self, sc: &mut KmsSwapchain) {
        unsafe extern "C" fn flipped(
            _fd: ffi::c_int,
            _sequence: ffi::c_uint,
            _sec: ffi::c_uint,
            _usec: ffi::c_uint,
            _user: *mut ffi::c_void,
        ) {
        }
        if !sc.flip_pending {
            return;
        }
        let mut ctx = DrmEventContext {
            version: 2,
            vblank_handler: None,
            page_flip_handler: Some(flipped),
        };
        // The descriptor is blocking: drmHandleEvent's read waits for the flip's event.
        let ret = unsafe { (self.lib.drm_handle_event)(self.fd, &mut ctx) };
        if ret != 0 {
            log::warn!("KMS: drmHandleEvent failed ({ret})");
        }
        sc.flip_pending = false;
        let shown = core::mem::replace(&mut sc.queued, ptr::null_mut());
        self.release(sc, sc.on_screen);
        sc.on_screen = shown;
    }

    fn release(&self, sc: &KmsSwapchain, bo: *mut GbmBo) {
        if !bo.is_null() {
            unsafe { (self.lib.gbm_surface_release_buffer)(sc.surface, bo) };
        }
    }

    fn framebuffer_for(&self, sc: &mut KmsSwapchain, bo: *mut GbmBo) -> Result<u32, String> {
        if let Some(&fb) = sc.framebuffers.get(&(bo as usize)) {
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
        sc.framebuffers.insert(bo as usize, fb);
        Ok(fb)
    }

    /// Tears a swapchain down after its EGL surface is gone.
    pub(super) fn destroy_swapchain(&self, mut sc: KmsSwapchain) {
        self.wait_for_flip(&mut sc);
        for (_, fb) in sc.framebuffers.drain() {
            unsafe { (self.lib.drm_mode_rm_fb)(self.fd, fb) };
        }
        self.release(&sc, sc.on_screen);
        unsafe { (self.lib.gbm_surface_destroy)(sc.surface) };
    }
}

impl Drop for KmsDisplay {
    fn drop(&mut self) {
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
        if self.owns_gbm {
            unsafe { (self.lib.gbm_device_destroy)(self.gbm) };
        }
    }
}

/// The GBM surface behind one EGL window surface, and the buffers it has on screen.
pub(super) struct KmsSwapchain {
    surface: *mut GbmSurface,
    /// The buffer being scanned out.
    on_screen: *mut GbmBo,
    /// The buffer a pending flip will show.
    queued: *mut GbmBo,
    flip_pending: bool,
    mode_set: bool,
    /// DRM framebuffers by buffer object; GBM reuses its few buffers.
    framebuffers: HashMap<usize, u32>,
}

unsafe impl Send for KmsSwapchain {}
unsafe impl Sync for KmsSwapchain {}

impl core::fmt::Debug for KmsSwapchain {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("KmsSwapchain")
            .field("framebuffers", &self.framebuffers.len())
            .field("flip_pending", &self.flip_pending)
            .finish_non_exhaustive()
    }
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
