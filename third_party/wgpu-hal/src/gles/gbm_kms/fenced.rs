//! Presenting without waiting for the GPU (`WGPU_KMS_PRESENT=fence[-direct][:<images>]`).
//!
//! The Mali blob's GBM window system has no fences to give the display, so `eglSwapBuffers`
//! returns only when the GPU is done with the frame: the CPU sits idle while the GPU draws and
//! the GPU while the CPU records, and a frame takes the sum of both. Here the frame goes to
//! buffers of our own, imported into GL as EGL images, with an EGL fence behind its commands; a
//! thread waits for the fence and then flips the page, while the next frame is already being
//! recorded. A frame then takes the longer of the two.
//!
//! With `fence-direct`, wgpu draws into those images itself, which saves the copy of the whole
//! frame at its end; their first row is the screen's top one, as in wgpu's textures.
//!
//! Where the driver cannot do it (no import, incomplete framebuffer), the swapchain goes on with
//! `eglSwapBuffers`, as without the option.

use super::*;
use glow::HasContext as _;
use std::{
    collections::VecDeque,
    sync::{Arc, Condvar, Mutex, OnceLock},
    time::{Duration, Instant},
};

const EGL_LINUX_DMA_BUF_EXT: u32 = 0x3270;
const EGL_WIDTH: i32 = 0x3057;
const EGL_HEIGHT: i32 = 0x3056;
const EGL_LINUX_DRM_FOURCC_EXT: i32 = 0x3271;
const EGL_DMA_BUF_PLANE0_FD_EXT: i32 = 0x3272;
const EGL_DMA_BUF_PLANE0_OFFSET_EXT: i32 = 0x3273;
const EGL_DMA_BUF_PLANE0_PITCH_EXT: i32 = 0x3274;
const EGL_NONE: i32 = 0x3038;
const EGL_SYNC_FENCE_KHR: u32 = 0x30F9;
const EGL_TIMEOUT_EXPIRED_KHR: i32 = 0x30F5;
const EGL_CONDITION_SATISFIED_KHR: i32 = 0x30F6;

/// `struct drm_prime_handle`.
#[repr(C)]
struct PrimeHandle {
    handle: u32,
    flags: u32,
    fd: i32,
}
const DRM_IOCTL_PRIME_HANDLE_TO_FD: ffi::c_ulong = 0xC00C_642D;
const DRM_CLOEXEC: u32 = 0o2_000_000;

/// How long a frame may take on the GPU, or a buffer to come free, before it is given up on.
const GPU_TIMEOUT: Duration = Duration::from_secs(10);
/// The exit code with `WGPU_KMS_PRESENT_STUCK=exit` when the GPU stops, for a launcher to start
/// the game again without fenced presentation.
const STUCK_EXIT: i32 = 86;

type Ptr = *mut ffi::c_void;

/// The EGL and GL extension functions used here.
#[derive(Clone, Copy)]
struct Functions {
    create_image: unsafe extern "system" fn(Ptr, Ptr, u32, Ptr, *const i32) -> Ptr,
    destroy_image: unsafe extern "system" fn(Ptr, Ptr) -> u32,
    create_sync: unsafe extern "system" fn(Ptr, u32, *const i32) -> Ptr,
    destroy_sync: unsafe extern "system" fn(Ptr, Ptr) -> u32,
    client_wait_sync: unsafe extern "system" fn(Ptr, Ptr, i32, u64) -> i32,
    image_to_renderbuffer: unsafe extern "system" fn(u32, Ptr),
    image_to_texture: unsafe extern "system" fn(u32, Ptr),
}

impl Functions {
    fn load(get: &dyn Fn(&str) -> Option<extern "system" fn()>) -> Result<Self, String> {
        macro_rules! function {
            ($name:literal) => {{
                let f = get($name).ok_or_else(|| format!("no {}", $name))?;
                unsafe { core::mem::transmute::<extern "system" fn(), _>(f) }
            }};
        }
        Ok(Self {
            create_image: function!("eglCreateImageKHR"),
            destroy_image: function!("eglDestroyImageKHR"),
            create_sync: function!("eglCreateSyncKHR"),
            destroy_sync: function!("eglDestroySyncKHR"),
            client_wait_sync: function!("eglClientWaitSyncKHR"),
            image_to_renderbuffer: function!("glEGLImageTargetRenderbufferStorageOES"),
            image_to_texture: function!("glEGLImageTargetTexture2DOES"),
        })
    }
}

/// Where an image's memory comes from, in the order tried.
#[derive(Clone, Copy, Debug)]
enum Source {
    Gbm,
    /// A plain KMS buffer, as the loading screen uses.
    Dumb,
}

#[derive(Clone, Copy, Debug)]
enum Attach {
    Renderbuffer,
    Texture,
}

enum Memory {
    Gbm(*mut GbmBo),
    Dumb(u32),
}

enum Attached {
    Renderbuffer(glow::Renderbuffer),
    Texture(glow::Texture),
}

struct Image {
    memory: Memory,
    /// The DRM framebuffer the screen shows.
    fb: u32,
    egl: Ptr,
    attached: Attached,
    framebuffer: glow::Framebuffer,
}

/// A drawn frame on its way to the screen.
struct Frame {
    image: usize,
    fence: Ptr,
}
unsafe impl Send for Frame {}

#[derive(Default)]
struct State {
    free: VecDeque<usize>,
    frames: VecDeque<Frame>,
    on_screen: Option<usize>,
    /// The image wgpu is drawing to (`fence-direct`).
    acquired: Option<usize>,
    stop: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub(in crate::gles) struct Fenced {
    display: Arc<KmsDisplay>,
    egl_display: Ptr,
    functions: Functions,
    images: Vec<Image>,
    /// `fence-direct`.
    direct: bool,
    shared: Arc<Shared>,
    thread: Option<std::thread::JoinHandle<()>>,
}

unsafe impl Send for Fenced {}
unsafe impl Sync for Fenced {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::gles) struct Wanted {
    images: usize,
    direct: bool,
}

/// What `WGPU_KMS_PRESENT` asks for; `None` without `fence`.
pub(in crate::gles) fn wanted() -> Option<Wanted> {
    static WANTED: OnceLock<Option<Wanted>> = OnceLock::new();
    *WANTED.get_or_init(|| parse(&std::env::var("WGPU_KMS_PRESENT").ok()?))
}

fn parse(value: &str) -> Option<Wanted> {
    let (mode, images) = value.split_once(':').unwrap_or((value, "3"));
    let images = images.parse().unwrap_or(3).clamp(3, 6);
    let direct = match mode {
        "fence" => false,
        "fence-direct" => true,
        _ => return None,
    };
    Some(Wanted { images, direct })
}

impl Fenced {
    /// The images and the presenting thread. The GL context is current.
    pub(in crate::gles) fn new(
        display: &Arc<KmsDisplay>,
        sc: &KmsSwapchain,
        gl: &glow::Context,
        egl_display: Ptr,
        get: &dyn Fn(&str) -> Option<extern "system" fn()>,
        wanted: Wanted,
    ) -> Result<Self, String> {
        let functions = Functions::load(get)?;
        let count = wanted.images;
        let mut errors = Vec::new();
        for source in [Source::Gbm, Source::Dumb] {
            for attach in [Attach::Renderbuffer, Attach::Texture] {
                let mut this = Self {
                    display: display.clone(),
                    egl_display,
                    functions,
                    images: Vec::new(),
                    direct: wanted.direct && matches!(attach, Attach::Renderbuffer),
                    shared: Arc::default(),
                    thread: None,
                };
                let made = (0..count).try_for_each(|_| {
                    let image = this.image(sc, gl, source, attach)?;
                    this.images.push(image);
                    Ok::<_, String>(())
                });
                match made.and_then(|()| this.start(sc.serial)) {
                    Ok(()) => {
                        log::info!(
                            "KMS: surface {}: frames shown behind GPU fences, {count} images \
                             ({source:?}, {attach:?}{})",
                            sc.serial,
                            if this.direct { ", drawn to directly" } else { "" }
                        );
                        return Ok(this);
                    }
                    Err(e) => {
                        errors.push(format!("{source:?}/{attach:?}: {e}"));
                        this.destroy(gl);
                    }
                }
            }
        }
        Err(errors.join("; "))
    }

    fn start(&mut self, serial: u32) -> Result<(), String> {
        self.shared.lock().free = (0..self.images.len()).collect();
        let presenter = Presenter {
            display: self.display.clone(),
            egl_display: self.egl_display,
            functions: self.functions,
            fbs: self.images.iter().map(|i| i.fb).collect(),
            shared: self.shared.clone(),
            serial,
            mode_set: false,
            failed: false,
            vblank: Instant::now(),
        };
        let thread = std::thread::Builder::new()
            .name("KMS present".into())
            .spawn(move || presenter.run())
            .map_err(|e| format!("thread: {e}"))?;
        self.thread = Some(thread);
        Ok(())
    }

    /// One image: its memory, a DRM framebuffer over it, and the same memory as a GL framebuffer.
    fn image(
        &self,
        sc: &KmsSwapchain,
        gl: &glow::Context,
        source: Source,
        attach: Attach,
    ) -> Result<Image, String> {
        let (memory, handle, pitch, fd) = self.memory(sc, source)?;
        let close = |fd: i32| drop(unsafe { <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fd) });
        let fb = match self.display.add_fb(sc.width, sc.height, pitch, sc.format, handle) {
            Ok(fb) => fb,
            Err(e) => {
                close(fd);
                self.free_memory(&memory);
                return Err(e);
            }
        };
        let attributes = [
            EGL_WIDTH,
            sc.width as i32,
            EGL_HEIGHT,
            sc.height as i32,
            EGL_LINUX_DRM_FOURCC_EXT,
            sc.format as i32,
            EGL_DMA_BUF_PLANE0_FD_EXT,
            fd,
            EGL_DMA_BUF_PLANE0_OFFSET_EXT,
            0,
            EGL_DMA_BUF_PLANE0_PITCH_EXT,
            pitch as i32,
            EGL_NONE,
        ];
        let egl = unsafe {
            (self.functions.create_image)(
                self.egl_display,
                ptr::null_mut(),
                EGL_LINUX_DMA_BUF_EXT,
                ptr::null_mut(),
                attributes.as_ptr(),
            )
        };
        // EGL keeps the memory, not the descriptor.
        close(fd);
        if egl.is_null() {
            self.display.rm_fb(fb);
            self.free_memory(&memory);
            return Err(String::from("eglCreateImageKHR failed"));
        }
        let (attached, framebuffer) = match unsafe { self.framebuffer(gl, egl, attach) } {
            Ok(made) => made,
            Err(e) => {
                unsafe { (self.functions.destroy_image)(self.egl_display, egl) };
                self.display.rm_fb(fb);
                self.free_memory(&memory);
                return Err(e);
            }
        };
        Ok(Image {
            memory,
            fb,
            egl,
            attached,
            framebuffer,
        })
    }

    /// The memory, its GEM handle, its pitch and a dma-buf descriptor of it.
    fn memory(&self, sc: &KmsSwapchain, source: Source) -> Result<(Memory, u32, u32, i32), String> {
        let lib = &self.display.lib;
        match source {
            Source::Gbm => {
                let (Some(create), Some(get_fd), Some(_)) =
                    (lib.gbm_bo_create, lib.gbm_bo_get_fd, lib.gbm_bo_destroy)
                else {
                    return Err(String::from("libgbm without gbm_bo_create"));
                };
                let usage = GBM_BO_USE_RENDERING
                    | if self.display.simulated { 0 } else { GBM_BO_USE_SCANOUT };
                let bo =
                    unsafe { create(self.display.gbm, sc.width, sc.height, sc.format, usage) };
                if bo.is_null() {
                    return Err(String::from("gbm_bo_create failed"));
                }
                let memory = Memory::Gbm(bo);
                let fd = unsafe { get_fd(bo) };
                if fd < 0 {
                    self.free_memory(&memory);
                    return Err(String::from("gbm_bo_get_fd failed"));
                }
                let (handle, pitch) =
                    unsafe { ((lib.gbm_bo_get_handle)(bo) as u32, (lib.gbm_bo_get_stride)(bo)) };
                Ok((memory, handle, pitch, fd))
            }
            Source::Dumb => {
                let ioctl = |request, arg: Ptr| unsafe {
                    (lib.drm_ioctl)(self.display.fd, request, arg)
                };
                let mut dumb = CreateDumb {
                    height: sc.height,
                    width: sc.width,
                    bpp: 32,
                    ..Default::default()
                };
                if ioctl(DRM_IOCTL_MODE_CREATE_DUMB, ptr::from_mut(&mut dumb).cast()) != 0 {
                    return Err(format!("dumb buffer: {}", std::io::Error::last_os_error()));
                }
                let memory = Memory::Dumb(dumb.handle);
                let mut prime = PrimeHandle {
                    handle: dumb.handle,
                    flags: DRM_CLOEXEC,
                    fd: -1,
                };
                if ioctl(DRM_IOCTL_PRIME_HANDLE_TO_FD, ptr::from_mut(&mut prime).cast()) != 0 {
                    let e = std::io::Error::last_os_error();
                    self.free_memory(&memory);
                    return Err(format!("dma-buf of the dumb buffer: {e}"));
                }
                Ok((memory, dumb.handle, dumb.pitch, prime.fd))
            }
        }
    }

    fn free_memory(&self, memory: &Memory) {
        let lib = &self.display.lib;
        match *memory {
            Memory::Gbm(bo) => {
                if let Some(destroy) = lib.gbm_bo_destroy {
                    unsafe { destroy(bo) };
                }
            }
            Memory::Dumb(mut handle) => unsafe {
                (lib.drm_ioctl)(
                    self.display.fd,
                    DRM_IOCTL_MODE_DESTROY_DUMB,
                    ptr::from_mut(&mut handle).cast(),
                );
            },
        }
    }

    unsafe fn framebuffer(
        &self,
        gl: &glow::Context,
        egl: Ptr,
        attach: Attach,
    ) -> Result<(Attached, glow::Framebuffer), String> {
        unsafe {
            while gl.get_error() != glow::NO_ERROR {}
            let framebuffer = gl.create_framebuffer()?;
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(framebuffer));
            let attached = match attach {
                Attach::Renderbuffer => {
                    let raw = gl.create_renderbuffer()?;
                    gl.bind_renderbuffer(glow::RENDERBUFFER, Some(raw));
                    (self.functions.image_to_renderbuffer)(glow::RENDERBUFFER, egl);
                    gl.framebuffer_renderbuffer(
                        glow::DRAW_FRAMEBUFFER,
                        glow::COLOR_ATTACHMENT0,
                        glow::RENDERBUFFER,
                        Some(raw),
                    );
                    gl.bind_renderbuffer(glow::RENDERBUFFER, None);
                    Attached::Renderbuffer(raw)
                }
                Attach::Texture => {
                    // Unit 0's own binding is put back: the queue does not expect it to change.
                    let unit = gl.get_parameter_i32(glow::ACTIVE_TEXTURE) as u32;
                    gl.active_texture(glow::TEXTURE0);
                    let before = gl.get_parameter_texture(glow::TEXTURE_BINDING_2D);
                    let raw = gl.create_texture()?;
                    gl.bind_texture(glow::TEXTURE_2D, Some(raw));
                    (self.functions.image_to_texture)(glow::TEXTURE_2D, egl);
                    gl.framebuffer_texture_2d(
                        glow::DRAW_FRAMEBUFFER,
                        glow::COLOR_ATTACHMENT0,
                        glow::TEXTURE_2D,
                        Some(raw),
                        0,
                    );
                    gl.bind_texture(glow::TEXTURE_2D, before);
                    gl.active_texture(unit);
                    Attached::Texture(raw)
                }
            };
            let status = gl.check_framebuffer_status(glow::DRAW_FRAMEBUFFER);
            let error = gl.get_error();
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
            if status != glow::FRAMEBUFFER_COMPLETE || error != glow::NO_ERROR {
                gl.delete_framebuffer(framebuffer);
                delete_attached(gl, &attached);
                return Err(format!("framebuffer {status:#x}, GL error {error:#x}"));
            }
            Ok((attached, framebuffer))
        }
    }

    /// Draws the frame into a free image with `draw`, which gets the framebuffer to draw to, and
    /// sends it to the screen behind a fence. Waits only while every image is in use.
    pub(in crate::gles) fn present(
        &self,
        gl: &glow::Context,
        draw: impl FnOnce(glow::Framebuffer),
    ) -> Result<(), String> {
        // Drawn to already, with `fence-direct`.
        let acquired = self.shared.lock().acquired.take();
        let image = match acquired {
            Some(image) => image,
            None => {
                let image = self.free_image()?;
                draw(self.images[image].framebuffer);
                image
            }
        };
        self.dump(gl, self.images[image].framebuffer);
        let fence = unsafe {
            (self.functions.create_sync)(self.egl_display, EGL_SYNC_FENCE_KHR, [EGL_NONE].as_ptr())
        };
        if fence.is_null() {
            // Without a fence the GPU is waited for here, as `eglSwapBuffers` did.
            unsafe { gl.finish() };
        } else {
            unsafe { gl.flush() };
        }
        self.shared.lock().frames.push_back(Frame { image, fence });
        self.shared.changed.notify_all();
        Ok(())
    }

    /// The image wgpu draws the next frame to, with `fence-direct`.
    pub(in crate::gles) fn acquire(&self) -> Option<glow::Renderbuffer> {
        if !self.direct {
            return None;
        }
        self.discard();
        let image = self.free_image().inspect_err(|e| log::error!("KMS: {e}")).ok()?;
        let Attached::Renderbuffer(raw) = self.images[image].attached else {
            return None;
        };
        self.shared.lock().acquired = Some(image);
        Some(raw)
    }

    /// The acquired image will not be presented.
    pub(in crate::gles) fn discard(&self) {
        let mut state = self.shared.lock();
        if let Some(image) = state.acquired.take() {
            state.free.push_back(image);
        }
    }

    /// Takes an image nothing is using, waiting for one to come free.
    fn free_image(&self) -> Result<usize, String> {
            let _wait = super::super::gl_stats::time(super::super::gl_stats::Part::ImageWait);
            let _step = super::super::gl_trace::step(|| String::from("wait for a free image"));
            let (mut state, _) = self
                .shared
                .changed
                .wait_timeout_while(self.shared.lock(), GPU_TIMEOUT, |s| s.free.is_empty())
                .unwrap_or_else(|e| e.into_inner());
            state
                .free
                .pop_front()
                .ok_or_else(|| {
                    if std::env::var("WGPU_KMS_PRESENT_STUCK").is_ok_and(|v| v == "exit") {
                        log::error!("KMS: no image came free: the GPU or the screen stopped; ending");
                        std::process::exit(STUCK_EXIT);
                    }
                    String::from("no image came free: the GPU or the screen stopped")
                })
    }

    /// `WGPU_KMS_PRESENT_DUMP=<file>`, on a simulated screen: the last frame's raw pixels, the
    /// screen's top row first, for a test to look at.
    fn dump(&self, gl: &glow::Context, framebuffer: glow::Framebuffer) {
        if !self.display.simulated {
            return;
        }
        let Some(path) = std::env::var_os("WGPU_KMS_PRESENT_DUMP") else {
            return;
        };
        let (w, h) = self.display.size();
        let mut pixels = alloc::vec![0u8; (w * h * 4) as usize];
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(framebuffer));
            gl.read_pixels(
                0,
                0,
                w as i32,
                h as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut pixels)),
            );
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
        }
        let _ = std::fs::write(path, pixels);
    }

    /// Shows what is on its way, ends the thread and frees the images. The one on screen stays
    /// there until the next swapchain's first frame. The GL context is current.
    pub(in crate::gles) fn destroy(mut self, gl: &glow::Context) {
        self.shared.lock().stop = true;
        self.shared.changed.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let on_screen = self.shared.lock().on_screen;
        for (i, image) in self.images.iter().enumerate() {
            unsafe {
                gl.delete_framebuffer(image.framebuffer);
                delete_attached(gl, &image.attached);
                (self.functions.destroy_image)(self.egl_display, image.egl);
            }
            if on_screen == Some(i) {
                self.display
                    .retired
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(image.fb);
            } else {
                self.display.rm_fb(image.fb);
            }
            self.free_memory(&image.memory);
        }
    }
}

unsafe fn delete_attached(gl: &glow::Context, attached: &Attached) {
    match *attached {
        Attached::Renderbuffer(raw) => unsafe { gl.delete_renderbuffer(raw) },
        Attached::Texture(raw) => unsafe { gl.delete_texture(raw) },
    }
}

/// The presenting thread's side.
struct Presenter {
    display: Arc<KmsDisplay>,
    egl_display: Ptr,
    functions: Functions,
    fbs: Vec<u32>,
    shared: Arc<Shared>,
    serial: u32,
    mode_set: bool,
    failed: bool,
    /// The simulated screen's last vblank.
    vblank: Instant,
}

unsafe impl Send for Presenter {}

impl Presenter {
    fn run(mut self) {
        loop {
            let frame = {
                let mut state = self
                    .shared
                    .changed
                    .wait_while(self.shared.lock(), |s| s.frames.is_empty() && !s.stop)
                    .unwrap_or_else(|e| e.into_inner());
                // A stop still shows the frames drawn before it.
                let Some(frame) = state.frames.pop_front() else {
                    return;
                };
                frame
            };
            self.wait_for_gpu(frame.fence);
            // The loading screen is up: the frame is drawn but not shown.
            let held = self.display.splash.as_ref().is_some_and(super::super::kms_splash::Splash::holds);
            let shown = !held && self.show(self.fbs[frame.image]);
            super::super::shown::note(Instant::now());
            let mut state = self.shared.lock();
            if shown {
                if let Some(covered) = state.on_screen.replace(frame.image) {
                    state.free.push_back(covered);
                }
            } else {
                state.free.push_back(frame.image);
            }
            drop(state);
            self.shared.changed.notify_all();
        }
    }

    fn wait_for_gpu(&self, fence: Ptr) {
        if fence.is_null() {
            return;
        }
        let _wait = super::super::gl_stats::time(super::super::gl_stats::Part::FenceWait);
        let nanos = GPU_TIMEOUT.as_nanos() as u64;
        let result =
            unsafe { (self.functions.client_wait_sync)(self.egl_display, fence, 0, nanos) };
        if result != EGL_CONDITION_SATISFIED_KHR {
            let why = if result == EGL_TIMEOUT_EXPIRED_KHR { "timed out" } else { "failed" };
            log::warn!("KMS: surface {}: the wait for the GPU {why} ({result:#x})", self.serial);
        }
        unsafe { (self.functions.destroy_sync)(self.egl_display, fence) };
    }

    /// Puts a framebuffer on screen and waits until it is there.
    fn show(&mut self, fb: u32) -> bool {
        match self.flip(fb) {
            Ok(()) => {
                self.failed = false;
                true
            }
            Err(e) => {
                if !self.failed {
                    log::error!("KMS: surface {}: frame not shown: {e}", self.serial);
                    self.failed = true;
                }
                false
            }
        }
    }

    fn flip(&mut self, fb: u32) -> Result<(), String> {
        let display = self.display.clone();
        let _screen = display.screen.lock().unwrap_or_else(|e| e.into_inner());
        display.drain_flip();
        if !self.mode_set {
            display.set_crtc(fb)?;
            self.mode_set = true;
            log::info!("KMS: surface {} on screen", self.serial);
            display.remove_retired();
            if let Some(splash) = &display.splash {
                splash.game_shown();
            }
            return Ok(());
        }
        if display.simulated {
            // The next vblank of a 60 Hz screen.
            const PERIOD: Duration = Duration::from_nanos(16_666_667);
            let now = Instant::now();
            while self.vblank <= now {
                self.vblank += PERIOD;
            }
            std::thread::sleep(self.vblank - now);
            return Ok(());
        }
        display.page_flip(fb)?;
        *display.lock_in_flight() = Some(self.serial);
        display.drain_flip();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn the_option_takes_an_image_count_within_bounds() {
        let some = |images, direct| Some(super::Wanted { images, direct });
        assert_eq!(parse("fence"), some(3, false));
        assert_eq!(parse("fence:4"), some(4, false));
        assert_eq!(parse("fence-direct:4"), some(4, true));
        assert_eq!(parse("fence:1"), some(3, false));
        assert_eq!(parse("fence:99"), some(6, false));
        assert_eq!(parse("fence:x"), some(3, false));
        assert_eq!(parse("swap"), None);
        assert_eq!(parse(""), None);
    }
}
