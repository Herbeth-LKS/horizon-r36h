//! KMS backend (Horizon's R36H port): one fullscreen "window" that is the whole screen of a DRM
//! device, with no X11 or Wayland. Input comes straight from evdev (`/dev/input/event*`).
//!
//! The window's raw handles are `rwh_06::DrmDisplayHandle` (the opened `/dev/dri/cardN`) and
//! `rwh_06::DrmWindowHandle`; the renderer (wgpu's GLES backend, patched in Horizon's tree) picks
//! the connector and mode, and presents with GBM and page flips.
//!
//! Picked when neither `WAYLAND_DISPLAY`/`WAYLAND_SOCKET` nor `DISPLAY` is set and a DRM device
//! opens, or always with `WINIT_KMS=1`. `WINIT_KMS_DEVICE` names the device (default
//! `/dev/dri/card0`); `WINIT_KMS_SIZE=WxH` overrides the screen size read from sysfs.

use std::cell::Cell;
use std::collections::VecDeque;
use std::ffi::CString;
use std::fs;
use std::marker::PhantomData;
use std::os::unix::io::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use smol_str::SmolStr;

use super::{min_timeout, KeyEventExtra, PlatformCustomCursor, PlatformIcon};
use crate::dpi::{PhysicalPosition, PhysicalSize, Position, Size};
use crate::error::{EventLoopError, ExternalError, NotSupportedError, OsError as RootOsError};
use crate::event::{
    DeviceEvent, ElementState, Event, KeyEvent, MouseButton, MouseScrollDelta, StartCause,
    TouchPhase, WindowEvent,
};
use crate::event_loop::{
    ActiveEventLoop as RootActiveEventLoop, AsyncRequestSerial, ControlFlow, DeviceEvents,
    EventLoopClosed,
};
use crate::keyboard::{Key, KeyCode, KeyLocation, ModifiersState, NamedKey, PhysicalKey};
use crate::platform::pump_events::PumpStatus;
use crate::platform_impl::Fullscreen;
use crate::window::{
    Cursor, CursorGrabMode, CustomCursor as RootCustomCursor, CustomCursorSource, ImePurpose,
    ResizeDirection, Theme, UserAttentionType, WindowAttributes, WindowButtons, WindowLevel,
};

/// How often new input devices are looked for (gptokeyb makes its virtual ones after start).
const RESCAN_INTERVAL: Duration = Duration::from_secs(2);

// linux/input-event-codes.h
const EV_KEY: u16 = 0x01;
const EV_REL: u16 = 0x02;
const REL_X: u16 = 0x00;
const REL_Y: u16 = 0x01;
const REL_HWHEEL: u16 = 0x06;
const REL_WHEEL: u16 = 0x08;
const BTN_LEFT: u16 = 0x110;
const BTN_RIGHT: u16 = 0x111;
const BTN_MIDDLE: u16 = 0x112;
const BTN_SIDE: u16 = 0x113;
const BTN_EXTRA: u16 = 0x114;

// ---------------------------------------------------------------------------------------------
// Ids, monitors
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Copy, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeviceId(u32);

impl DeviceId {
    #[allow(dead_code)]
    pub const fn dummy() -> Self {
        DeviceId(0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MonitorHandle {
    name: String,
    width: u32,
    height: u32,
    refresh_mhz: u32,
}

impl MonitorHandle {
    pub fn name(&self) -> Option<String> {
        Some(self.name.clone())
    }

    pub fn native_identifier(&self) -> u32 {
        0
    }

    pub fn size(&self) -> PhysicalSize<u32> {
        PhysicalSize::new(self.width, self.height)
    }

    pub fn position(&self) -> PhysicalPosition<i32> {
        PhysicalPosition::new(0, 0)
    }

    pub fn refresh_rate_millihertz(&self) -> Option<u32> {
        Some(self.refresh_mhz)
    }

    pub fn scale_factor(&self) -> f64 {
        1.0
    }

    pub fn video_modes(&self) -> impl Iterator<Item = super::VideoModeHandle> {
        std::iter::once(super::VideoModeHandle::Kms(VideoModeHandle {
            monitor: self.clone(),
        }))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VideoModeHandle {
    monitor: MonitorHandle,
}

impl VideoModeHandle {
    pub fn size(&self) -> PhysicalSize<u32> {
        self.monitor.size()
    }

    pub fn bit_depth(&self) -> u16 {
        32
    }

    pub fn refresh_rate_millihertz(&self) -> u32 {
        self.monitor.refresh_mhz
    }

    pub fn monitor(&self) -> MonitorHandle {
        self.monitor.clone()
    }
}

/// The connected connector's first mode from sysfs (`/sys/class/drm/cardN-*/modes`), e.g.
/// `640x480`; the kernel lists the preferred mode first.
fn screen_from_sysfs(card: &str) -> Option<MonitorHandle> {
    let card = card.rsplit('/').next()?;
    let mut entries: Vec<_> = fs::read_dir("/sys/class/drm").ok()?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(&format!("{card}-")) {
            continue;
        }
        let status = fs::read_to_string(entry.path().join("status")).unwrap_or_default();
        if status.trim() != "connected" {
            continue;
        }
        let modes = fs::read_to_string(entry.path().join("modes")).unwrap_or_default();
        if let Some((w, h)) = modes.lines().next().and_then(parse_size) {
            let connector = name[card.len() + 1..].to_string();
            return Some(MonitorHandle {
                name: connector,
                width: w,
                height: h,
                refresh_mhz: 60_000,
            });
        }
    }
    None
}

/// `640x480`, or `640x480i` and the like: the digits around the `x`.
fn parse_size(text: &str) -> Option<(u32, u32)> {
    let (w, rest) = text.trim().split_once('x')?;
    let h: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    Some((w.parse().ok()?, h.parse().ok()?))
}

// ---------------------------------------------------------------------------------------------
// Shared state
// ---------------------------------------------------------------------------------------------

/// What the event loop, its windows and proxies share.
pub(crate) struct Shared {
    drm: OwnedFd,
    monitor: MonitorHandle,
    /// Writing a byte here wakes the loop's `poll`.
    wake_write: OwnedFd,
    window: Mutex<Option<Weak<WindowState>>>,
}

impl Shared {
    fn wake(&self) {
        let byte = 1u8;
        unsafe { libc::write(self.wake_write.as_raw_fd(), (&byte as *const u8).cast(), 1) };
    }

    fn window(&self) -> Option<Arc<WindowState>> {
        self.window.lock().unwrap().as_ref().and_then(Weak::upgrade)
    }

    pub(crate) fn drm_fd(&self) -> RawFd {
        self.drm.as_raw_fd()
    }
}

/// The window's state the loop reads.
struct WindowState {
    id: u64,
    redraw: AtomicBool,
    /// Resized and Focused were sent.
    announced: AtomicBool,
    cursor_grab: Mutex<CursorGrabMode>,
    cursor_visible: AtomicBool,
    ime_allowed: AtomicBool,
    title: Mutex<String>,
}

// ---------------------------------------------------------------------------------------------
// Window
// ---------------------------------------------------------------------------------------------

pub struct Window {
    state: Arc<WindowState>,
    shared: Arc<Shared>,
}

impl Window {
    pub(crate) fn new(
        event_loop: &ActiveEventLoop,
        attribs: WindowAttributes,
    ) -> Result<Self, RootOsError> {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let state = Arc::new(WindowState {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            redraw: AtomicBool::new(true),
            announced: AtomicBool::new(false),
            cursor_grab: Mutex::new(CursorGrabMode::None),
            cursor_visible: AtomicBool::new(true),
            ime_allowed: AtomicBool::new(false),
            title: Mutex::new(attribs.title.clone()),
        });
        *event_loop.shared.window.lock().unwrap() = Some(Arc::downgrade(&state));
        event_loop.shared.wake();
        Ok(Window {
            state,
            shared: event_loop.shared.clone(),
        })
    }

    fn monitor(&self) -> MonitorHandle {
        self.shared.monitor.clone()
    }

    pub fn id(&self) -> crate::platform_impl::WindowId {
        crate::platform_impl::WindowId::from(self.state.id)
    }

    pub fn set_title(&self, title: &str) {
        *self.state.title.lock().unwrap() = title.to_string();
    }

    pub fn title(&self) -> String {
        self.state.title.lock().unwrap().clone()
    }

    pub fn set_transparent(&self, _transparent: bool) {}

    pub fn set_blur(&self, _blur: bool) {}

    pub fn set_visible(&self, _visible: bool) {}

    pub fn is_visible(&self) -> Option<bool> {
        Some(true)
    }

    pub fn outer_position(&self) -> Result<PhysicalPosition<i32>, NotSupportedError> {
        Ok(PhysicalPosition::new(0, 0))
    }

    pub fn inner_position(&self) -> Result<PhysicalPosition<i32>, NotSupportedError> {
        Ok(PhysicalPosition::new(0, 0))
    }

    pub fn set_outer_position(&self, _position: Position) {}

    pub fn inner_size(&self) -> PhysicalSize<u32> {
        self.shared.monitor.size()
    }

    pub fn outer_size(&self) -> PhysicalSize<u32> {
        self.shared.monitor.size()
    }

    /// The screen has one size: the request changes nothing.
    pub fn request_inner_size(&self, _size: Size) -> Option<PhysicalSize<u32>> {
        Some(self.inner_size())
    }

    pub fn request_activation_token(&self) -> Result<AsyncRequestSerial, NotSupportedError> {
        Err(NotSupportedError::new())
    }

    pub fn set_min_inner_size(&self, _dimensions: Option<Size>) {}

    pub fn set_max_inner_size(&self, _dimensions: Option<Size>) {}

    pub fn resize_increments(&self) -> Option<PhysicalSize<u32>> {
        None
    }

    pub fn set_resize_increments(&self, _increments: Option<Size>) {}

    pub fn set_resizable(&self, _resizable: bool) {}

    pub fn is_resizable(&self) -> bool {
        false
    }

    pub fn set_enabled_buttons(&self, _buttons: WindowButtons) {}

    pub fn enabled_buttons(&self) -> WindowButtons {
        WindowButtons::empty()
    }

    pub fn set_cursor(&self, _cursor: Cursor) {}

    pub fn set_cursor_grab(&self, mode: CursorGrabMode) -> Result<(), ExternalError> {
        *self.state.cursor_grab.lock().unwrap() = mode;
        Ok(())
    }

    pub fn set_cursor_visible(&self, visible: bool) {
        self.state.cursor_visible.store(visible, Ordering::Relaxed);
    }

    pub fn drag_window(&self) -> Result<(), ExternalError> {
        Err(ExternalError::NotSupported(NotSupportedError::new()))
    }

    pub fn drag_resize_window(&self, _direction: ResizeDirection) -> Result<(), ExternalError> {
        Err(ExternalError::NotSupported(NotSupportedError::new()))
    }

    pub fn show_window_menu(&self, _position: Position) {}

    pub fn set_cursor_hittest(&self, _hittest: bool) -> Result<(), ExternalError> {
        Ok(())
    }

    pub fn scale_factor(&self) -> f64 {
        1.0
    }

    /// The pointer is the loop's own (evdev gives motion only): it moves where it is told.
    pub fn set_cursor_position(&self, _position: Position) -> Result<(), ExternalError> {
        Ok(())
    }

    pub fn set_maximized(&self, _maximized: bool) {}

    pub fn is_maximized(&self) -> bool {
        true
    }

    pub fn set_minimized(&self, _minimized: bool) {}

    pub fn is_minimized(&self) -> Option<bool> {
        Some(false)
    }

    pub(crate) fn fullscreen(&self) -> Option<Fullscreen> {
        Some(Fullscreen::Borderless(Some(super::MonitorHandle::Kms(
            self.monitor(),
        ))))
    }

    pub(crate) fn set_fullscreen(&self, _monitor: Option<Fullscreen>) {}

    pub fn set_decorations(&self, _decorations: bool) {}

    pub fn is_decorated(&self) -> bool {
        false
    }

    pub fn set_window_level(&self, _level: WindowLevel) {}

    pub(crate) fn set_window_icon(&self, _window_icon: Option<PlatformIcon>) {}

    pub fn set_ime_cursor_area(&self, _position: Position, _size: Size) {}

    pub fn set_ime_allowed(&self, allowed: bool) {
        self.state.ime_allowed.store(allowed, Ordering::Relaxed);
    }

    pub fn set_ime_purpose(&self, _purpose: ImePurpose) {}

    pub fn focus_window(&self) {}

    pub fn request_user_attention(&self, _request_type: Option<UserAttentionType>) {}

    pub fn request_redraw(&self) {
        if !self.state.redraw.swap(true, Ordering::AcqRel) {
            self.shared.wake();
        }
    }

    pub fn pre_present_notify(&self) {}

    pub fn current_monitor(&self) -> Option<MonitorHandle> {
        Some(self.monitor())
    }

    pub fn available_monitors(&self) -> Vec<MonitorHandle> {
        vec![self.monitor()]
    }

    pub fn primary_monitor(&self) -> Option<MonitorHandle> {
        Some(self.monitor())
    }

    #[cfg(feature = "rwh_04")]
    pub fn raw_window_handle_rwh_04(&self) -> rwh_04::RawWindowHandle {
        rwh_04::RawWindowHandle::Drm(rwh_04::DrmHandle::empty())
    }

    #[cfg(feature = "rwh_05")]
    pub fn raw_window_handle_rwh_05(&self) -> rwh_05::RawWindowHandle {
        rwh_05::RawWindowHandle::Drm(rwh_05::DrmWindowHandle::empty())
    }

    #[cfg(feature = "rwh_05")]
    pub fn raw_display_handle_rwh_05(&self) -> rwh_05::RawDisplayHandle {
        let mut handle = rwh_05::DrmDisplayHandle::empty();
        handle.fd = self.shared.drm_fd();
        rwh_05::RawDisplayHandle::Drm(handle)
    }

    #[cfg(feature = "rwh_06")]
    pub fn raw_window_handle_rwh_06(&self) -> Result<rwh_06::RawWindowHandle, rwh_06::HandleError> {
        Ok(rwh_06::DrmWindowHandle::new(0).into())
    }

    #[cfg(feature = "rwh_06")]
    pub fn raw_display_handle_rwh_06(
        &self,
    ) -> Result<rwh_06::RawDisplayHandle, rwh_06::HandleError> {
        Ok(rwh_06::DrmDisplayHandle::new(self.shared.drm_fd()).into())
    }

    pub fn set_theme(&self, _theme: Option<Theme>) {}

    pub fn theme(&self) -> Option<Theme> {
        Some(Theme::Dark)
    }

    pub fn set_content_protected(&self, _protected: bool) {}

    pub fn has_focus(&self) -> bool {
        true
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let mut current = self.shared.window.lock().unwrap();
        if current
            .as_ref()
            .and_then(Weak::upgrade)
            .is_some_and(|w| Arc::ptr_eq(&w, &self.state))
        {
            *current = None;
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Event loop
// ---------------------------------------------------------------------------------------------

pub struct ActiveEventLoop {
    shared: Arc<Shared>,
    control_flow: Cell<ControlFlow>,
    exit: Cell<Option<i32>>,
}

impl ActiveEventLoop {
    pub(crate) fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    pub fn create_custom_cursor(&self, _cursor: CustomCursorSource) -> RootCustomCursor {
        RootCustomCursor {
            inner: PlatformCustomCursor::Kms,
        }
    }

    pub fn available_monitors(&self) -> impl Iterator<Item = MonitorHandle> {
        std::iter::once(self.shared.monitor.clone())
    }

    pub fn primary_monitor(&self) -> Option<MonitorHandle> {
        Some(self.shared.monitor.clone())
    }

    pub fn listen_device_events(&self, _allowed: DeviceEvents) {}

    #[cfg(feature = "rwh_05")]
    pub fn raw_display_handle_rwh_05(&self) -> rwh_05::RawDisplayHandle {
        let mut handle = rwh_05::DrmDisplayHandle::empty();
        handle.fd = self.shared.drm_fd();
        rwh_05::RawDisplayHandle::Drm(handle)
    }

    #[cfg(feature = "rwh_06")]
    pub fn raw_display_handle_rwh_06(
        &self,
    ) -> Result<rwh_06::RawDisplayHandle, rwh_06::HandleError> {
        Ok(rwh_06::DrmDisplayHandle::new(self.shared.drm_fd()).into())
    }

    pub(crate) fn set_control_flow(&self, control_flow: ControlFlow) {
        self.control_flow.set(control_flow)
    }

    pub(crate) fn control_flow(&self) -> ControlFlow {
        self.control_flow.get()
    }

    pub(crate) fn exit(&self) {
        self.exit.set(Some(0))
    }

    pub(crate) fn clear_exit(&self) {
        self.exit.set(None)
    }

    pub(crate) fn exiting(&self) -> bool {
        self.exit.get().is_some()
    }

    pub(crate) fn set_exit_code(&self, code: i32) {
        self.exit.set(Some(code))
    }

    pub(crate) fn exit_code(&self) -> Option<i32> {
        self.exit.get()
    }
}

pub struct EventLoopProxy<T: 'static> {
    sender: mpsc::Sender<T>,
    shared: Arc<Shared>,
}

impl<T: 'static> Clone for EventLoopProxy<T> {
    fn clone(&self) -> Self {
        EventLoopProxy {
            sender: self.sender.clone(),
            shared: self.shared.clone(),
        }
    }
}

impl<T: 'static> EventLoopProxy<T> {
    pub fn send_event(&self, event: T) -> Result<(), EventLoopClosed<T>> {
        self.sender
            .send(event)
            .map_err(|mpsc::SendError(e)| EventLoopClosed(e))?;
        self.shared.wake();
        Ok(())
    }
}

pub struct EventLoop<T: 'static> {
    window_target: RootActiveEventLoop,
    sender: mpsc::Sender<T>,
    receiver: mpsc::Receiver<T>,
    wake_read: OwnedFd,
    input: Input,
    loop_running: bool,
}

fn os_error(msg: &'static str) -> EventLoopError {
    EventLoopError::Os(os_error!(super::OsError::Misc(msg)))
}

/// The DRM device the screen is on: `WINIT_KMS_DEVICE`, or `/dev/dri/card0`.
pub(crate) fn device_path() -> String {
    std::env::var("WINIT_KMS_DEVICE").unwrap_or_else(|_| String::from("/dev/dri/card0"))
}

/// Whether a DRM device is there to fall back to when no window system is.
pub(crate) fn available() -> bool {
    std::path::Path::new(&device_path()).exists()
}

impl<T: 'static> EventLoop<T> {
    pub fn new() -> Result<Self, EventLoopError> {
        let path = device_path();
        let c_path = CString::new(path.clone()).map_err(|_| os_error("bad WINIT_KMS_DEVICE"))?;
        let fd = unsafe { libc::open(c_path.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(os_error("could not open the DRM device (WINIT_KMS_DEVICE)"));
        }
        let drm = unsafe { OwnedFd::from_raw_fd(fd) };

        let mut monitor = screen_from_sysfs(&path).unwrap_or(MonitorHandle {
            name: String::from("KMS"),
            width: 640,
            height: 480,
            refresh_mhz: 60_000,
        });
        if let Some((w, h)) = std::env::var("WINIT_KMS_SIZE")
            .ok()
            .as_deref()
            .and_then(parse_size)
        {
            monitor.width = w;
            monitor.height = h;
        }
        tracing::info!(
            "winit KMS: {path}, screen {} {}x{}",
            monitor.name,
            monitor.width,
            monitor.height
        );

        let mut pipe = [0; 2];
        if unsafe { libc::pipe2(pipe.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
            return Err(os_error("pipe2 failed"));
        }
        let (wake_read, wake_write) =
            unsafe { (OwnedFd::from_raw_fd(pipe[0]), OwnedFd::from_raw_fd(pipe[1])) };

        let shared = Arc::new(Shared {
            drm,
            monitor,
            wake_write,
            window: Mutex::new(None),
        });
        let (sender, receiver) = mpsc::channel();
        let input = Input::new(shared.monitor.size());
        Ok(EventLoop {
            window_target: RootActiveEventLoop {
                p: super::ActiveEventLoop::Kms(ActiveEventLoop {
                    shared,
                    control_flow: Cell::new(ControlFlow::default()),
                    exit: Cell::new(None),
                }),
                _marker: PhantomData,
            },
            sender,
            receiver,
            wake_read,
            input,
            loop_running: false,
        })
    }

    fn target(&self) -> &ActiveEventLoop {
        match &self.window_target.p {
            super::ActiveEventLoop::Kms(target) => target,
            #[allow(unreachable_patterns)]
            _ => unreachable!(),
        }
    }

    pub fn window_target(&self) -> &RootActiveEventLoop {
        &self.window_target
    }

    pub fn create_proxy(&self) -> EventLoopProxy<T> {
        EventLoopProxy {
            sender: self.sender.clone(),
            shared: self.target().shared.clone(),
        }
    }

    pub fn run_on_demand<F>(&mut self, mut callback: F) -> Result<(), EventLoopError>
    where
        F: FnMut(Event<T>, &RootActiveEventLoop),
    {
        loop {
            match self.pump_events(None, &mut callback) {
                PumpStatus::Exit(0) => break Ok(()),
                PumpStatus::Exit(code) => break Err(EventLoopError::ExitFailure(code)),
                PumpStatus::Continue => continue,
            }
        }
    }

    pub fn pump_events<F>(&mut self, timeout: Option<Duration>, mut callback: F) -> PumpStatus
    where
        F: FnMut(Event<T>, &RootActiveEventLoop),
    {
        if !self.loop_running {
            self.loop_running = true;
            self.target().clear_exit();
            self.single_iteration(&mut callback, StartCause::Init);
        }
        if !self.target().exiting() {
            self.poll_events_with_timeout(timeout, &mut callback);
        }
        if let Some(code) = self.target().exit_code() {
            self.loop_running = false;
            callback(Event::LoopExiting, &self.window_target);
            PumpStatus::Exit(code)
        } else {
            PumpStatus::Continue
        }
    }

    fn redraw_pending(&self) -> bool {
        self.target()
            .shared
            .window()
            .is_some_and(|w| w.redraw.load(Ordering::Acquire))
    }

    fn poll_events_with_timeout<F>(&mut self, timeout: Option<Duration>, callback: &mut F)
    where
        F: FnMut(Event<T>, &RootActiveEventLoop),
    {
        let cause = loop {
            let start = Instant::now();
            let control_flow_timeout = match self.target().control_flow() {
                ControlFlow::Wait => None,
                ControlFlow::Poll => Some(Duration::ZERO),
                ControlFlow::WaitUntil(deadline) => Some(deadline.saturating_duration_since(start)),
            };
            let mut wait = min_timeout(control_flow_timeout, timeout);
            if self.redraw_pending() {
                wait = Some(Duration::ZERO);
            }
            let rescan_in = self.input.next_rescan.saturating_duration_since(start);
            let woke = self.wait(min_timeout(wait, Some(rescan_in)));
            if Instant::now() >= self.input.next_rescan {
                self.input.rescan();
            }
            let had_input = self.input.read_all();

            let cause = match self.target().control_flow() {
                ControlFlow::Poll => StartCause::Poll,
                ControlFlow::Wait => StartCause::WaitCancelled {
                    start,
                    requested_resume: None,
                },
                ControlFlow::WaitUntil(deadline) => {
                    if Instant::now() < deadline {
                        StartCause::WaitCancelled {
                            start,
                            requested_resume: Some(deadline),
                        }
                    } else {
                        StartCause::ResumeTimeReached {
                            start,
                            requested_resume: deadline,
                        }
                    }
                }
            };
            // Woken only to look for new input devices: not an iteration for the app.
            let nothing = !woke && !had_input && !self.redraw_pending();
            if nothing && matches!(cause, StartCause::WaitCancelled { .. }) && timeout.is_none() {
                continue;
            }
            break cause;
        };
        self.single_iteration(callback, cause);
    }

    /// Polls the wake pipe and the input devices. Returns whether the pipe woke it.
    fn wait(&mut self, timeout: Option<Duration>) -> bool {
        let mut fds = Vec::with_capacity(1 + self.input.devices.len());
        fds.push(libc::pollfd {
            fd: self.wake_read.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        for device in &self.input.devices {
            fds.push(libc::pollfd {
                fd: device.fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        let ms = timeout.map_or(-1, |t| t.as_millis().min(i32::MAX as u128) as i32);
        let ret = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
        if ret <= 0 {
            return false;
        }
        let woke = fds[0].revents & libc::POLLIN != 0;
        if woke {
            let mut buf = [0u8; 64];
            while unsafe { libc::read(self.wake_read.as_raw_fd(), buf.as_mut_ptr().cast(), 64) } > 0
            {
            }
        }
        woke
    }

    fn single_iteration<F>(&mut self, callback: &mut F, cause: StartCause)
    where
        F: FnMut(Event<T>, &RootActiveEventLoop),
    {
        callback(Event::NewEvents(cause), &self.window_target);
        if cause == StartCause::Init {
            callback(Event::Resumed, &self.window_target);
        }

        while let Ok(event) = self.receiver.try_recv() {
            callback(Event::UserEvent(event), &self.window_target);
        }

        let window = self.target().shared.window();
        if let Some(window) = &window {
            let id = crate::window::WindowId(crate::platform_impl::WindowId::from(window.id));
            if !window.announced.swap(true, Ordering::AcqRel) {
                let size = self.target().shared.monitor.size();
                callback(
                    Event::WindowEvent {
                        window_id: id,
                        event: WindowEvent::Resized(size),
                    },
                    &self.window_target,
                );
                callback(
                    Event::WindowEvent {
                        window_id: id,
                        event: WindowEvent::Focused(true),
                    },
                    &self.window_target,
                );
            }
        }

        let events = std::mem::take(&mut self.input.queue);
        for input in events {
            match input {
                Input_::Device(device_id, event) => {
                    let device_id = crate::event::DeviceId(super::DeviceId::Kms(device_id));
                    callback(Event::DeviceEvent { device_id, event }, &self.window_target);
                }
                Input_::Window(event) => {
                    if let Some(window) = &window {
                        let id = crate::window::WindowId(crate::platform_impl::WindowId::from(
                            window.id,
                        ));
                        callback(
                            Event::WindowEvent {
                                window_id: id,
                                event,
                            },
                            &self.window_target,
                        );
                    }
                }
            }
        }

        if let Some(window) = &window {
            if window.redraw.swap(false, Ordering::AcqRel) {
                let id = crate::window::WindowId(crate::platform_impl::WindowId::from(window.id));
                callback(
                    Event::WindowEvent {
                        window_id: id,
                        event: WindowEvent::RedrawRequested,
                    },
                    &self.window_target,
                );
            }
        }

        callback(Event::AboutToWait, &self.window_target);
    }
}

impl<T> AsFd for EventLoop<T> {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.wake_read.as_fd()
    }
}

impl<T> AsRawFd for EventLoop<T> {
    fn as_raw_fd(&self) -> RawFd {
        self.wake_read.as_raw_fd()
    }
}

// ---------------------------------------------------------------------------------------------
// evdev input
// ---------------------------------------------------------------------------------------------

/// `struct input_event` on 64-bit Linux.
#[repr(C)]
#[derive(Clone, Copy)]
struct InputEvent {
    tv_sec: libc::c_long,
    tv_usec: libc::c_long,
    type_: u16,
    code: u16,
    value: i32,
}

struct Device {
    path: String,
    fd: OwnedFd,
    id: DeviceId,
}

#[allow(non_camel_case_types)]
enum Input_ {
    Device(DeviceId, DeviceEvent),
    Window(WindowEvent),
}

struct Input {
    devices: Vec<Device>,
    next_id: u32,
    next_rescan: Instant,
    queue: VecDeque<Input_>,
    screen: PhysicalSize<u32>,
    cursor: (f64, f64),
    modifiers: ModifiersState,
}

impl Input {
    fn new(screen: PhysicalSize<u32>) -> Self {
        let mut input = Input {
            devices: Vec::new(),
            next_id: 1,
            next_rescan: Instant::now(),
            queue: VecDeque::new(),
            screen,
            cursor: (screen.width as f64 / 2.0, screen.height as f64 / 2.0),
            modifiers: ModifiersState::empty(),
        };
        input.rescan();
        input
    }

    /// Opens every `/dev/input/event*` not opened yet. Devices that went away are dropped when
    /// their reads fail.
    fn rescan(&mut self) {
        self.next_rescan = Instant::now() + RESCAN_INTERVAL;
        let Ok(dir) = fs::read_dir("/dev/input") else {
            return;
        };
        for entry in dir.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("event") {
                continue;
            }
            let path = format!("/dev/input/{name}");
            if self.devices.iter().any(|d| d.path == path) {
                continue;
            }
            let Ok(c_path) = CString::new(path.clone()) else {
                continue;
            };
            let fd = unsafe {
                libc::open(
                    c_path.as_ptr(),
                    libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                continue;
            }
            let id = DeviceId(self.next_id);
            self.next_id += 1;
            tracing::debug!("winit KMS: input {path}");
            self.devices.push(Device {
                path,
                fd: unsafe { OwnedFd::from_raw_fd(fd) },
                id,
            });
            self.queue.push_back(Input_::Device(id, DeviceEvent::Added));
        }
    }

    /// Reads what every device has. Returns whether anything came.
    fn read_all(&mut self) -> bool {
        let mut any = false;
        let mut gone = Vec::new();
        let mut events = Vec::new();
        for (index, device) in self.devices.iter().enumerate() {
            let mut buf = [InputEvent {
                tv_sec: 0,
                tv_usec: 0,
                type_: 0,
                code: 0,
                value: 0,
            }; 64];
            loop {
                let size = std::mem::size_of_val(&buf);
                let n = unsafe { libc::read(device.fd.as_raw_fd(), buf.as_mut_ptr().cast(), size) };
                if n < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() != std::io::ErrorKind::WouldBlock {
                        gone.push(index);
                    }
                    break;
                }
                if n == 0 {
                    gone.push(index);
                    break;
                }
                let count = n as usize / std::mem::size_of::<InputEvent>();
                events.extend(buf[..count].iter().map(|e| (device.id, *e)));
                if n as usize != size {
                    break;
                }
            }
        }
        for index in gone.into_iter().rev() {
            let device = self.devices.remove(index);
            self.queue
                .push_back(Input_::Device(device.id, DeviceEvent::Removed));
        }
        for (id, event) in events {
            any |= self.handle(id, event);
        }
        any
    }

    fn handle(&mut self, id: DeviceId, e: InputEvent) -> bool {
        let device_id = crate::event::DeviceId(super::DeviceId::Kms(id));
        match e.type_ {
            EV_REL => {
                let v = e.value as f64;
                match e.code {
                    REL_X | REL_Y => {
                        let delta = if e.code == REL_X { (v, 0.0) } else { (0.0, v) };
                        self.queue
                            .push_back(Input_::Device(id, DeviceEvent::MouseMotion { delta }));
                        let (w, h) = (self.screen.width as f64, self.screen.height as f64);
                        self.cursor.0 = (self.cursor.0 + delta.0).clamp(0.0, w - 1.0);
                        self.cursor.1 = (self.cursor.1 + delta.1).clamp(0.0, h - 1.0);
                        self.queue
                            .push_back(Input_::Window(WindowEvent::CursorMoved {
                                device_id,
                                position: PhysicalPosition::new(self.cursor.0, self.cursor.1),
                            }));
                    }
                    REL_WHEEL | REL_HWHEEL => {
                        let delta = if e.code == REL_WHEEL {
                            MouseScrollDelta::LineDelta(0.0, v as f32)
                        } else {
                            MouseScrollDelta::LineDelta(v as f32, 0.0)
                        };
                        self.queue
                            .push_back(Input_::Device(id, DeviceEvent::MouseWheel { delta }));
                        self.queue
                            .push_back(Input_::Window(WindowEvent::MouseWheel {
                                device_id,
                                delta,
                                phase: TouchPhase::Moved,
                            }));
                    }
                    _ => return false,
                }
                true
            }
            EV_KEY => {
                let state = if e.value == 0 {
                    ElementState::Released
                } else {
                    ElementState::Pressed
                };
                let button = match e.code {
                    BTN_LEFT => Some(MouseButton::Left),
                    BTN_RIGHT => Some(MouseButton::Right),
                    BTN_MIDDLE => Some(MouseButton::Middle),
                    BTN_SIDE => Some(MouseButton::Back),
                    BTN_EXTRA => Some(MouseButton::Forward),
                    _ => None,
                };
                if let Some(button) = button {
                    if e.value != 2 {
                        self.queue.push_back(Input_::Device(
                            id,
                            DeviceEvent::Button {
                                button: e.code as u32,
                                state,
                            },
                        ));
                        self.queue
                            .push_back(Input_::Window(WindowEvent::MouseInput {
                                device_id,
                                state,
                                button,
                            }));
                    }
                    return true;
                }
                // Keyboard keys only: gamepad buttons (BTN_*, 0x100 and up) are gilrs's.
                if e.code >= 0x100 {
                    return false;
                }
                self.key(id, e.code, e.value);
                true
            }
            _ => false,
        }
    }

    fn key(&mut self, id: DeviceId, code: u16, value: i32) {
        let device_id = crate::event::DeviceId(super::DeviceId::Kms(id));
        let physical_key = super::common::xkb::scancode_to_physicalkey(code as u32);
        let state = if value == 0 {
            ElementState::Released
        } else {
            ElementState::Pressed
        };
        let repeat = value == 2;
        if !repeat {
            self.queue.push_back(Input_::Device(
                id,
                DeviceEvent::Key(crate::event::RawKeyEvent {
                    physical_key,
                    state,
                }),
            ));
        }

        // Modifiers.
        let modifier = match physical_key {
            PhysicalKey::Code(KeyCode::ShiftLeft | KeyCode::ShiftRight) => {
                Some(ModifiersState::SHIFT)
            }
            PhysicalKey::Code(KeyCode::ControlLeft | KeyCode::ControlRight) => {
                Some(ModifiersState::CONTROL)
            }
            PhysicalKey::Code(KeyCode::AltLeft | KeyCode::AltRight) => Some(ModifiersState::ALT),
            PhysicalKey::Code(KeyCode::SuperLeft | KeyCode::SuperRight) => {
                Some(ModifiersState::SUPER)
            }
            _ => None,
        };
        if let Some(modifier) = modifier {
            if !repeat {
                self.modifiers.set(modifier, state == ElementState::Pressed);
                self.queue
                    .push_back(Input_::Window(WindowEvent::ModifiersChanged(
                        self.modifiers.into(),
                    )));
            }
        }

        let shift = self.modifiers.shift_key();
        let (logical_key, location) = logical(physical_key, shift);
        let (key_without_modifiers, _) = logical(physical_key, false);
        let text = match (&logical_key, state) {
            (Key::Character(c), ElementState::Pressed) => Some(c.clone()),
            (Key::Named(NamedKey::Space), ElementState::Pressed) => Some(SmolStr::new(" ")),
            (Key::Named(NamedKey::Enter), ElementState::Pressed) => Some(SmolStr::new("\r")),
            (Key::Named(NamedKey::Tab), ElementState::Pressed) => Some(SmolStr::new("\t")),
            _ => None,
        };
        // Control chords type nothing.
        let text = if self.modifiers.control_key() {
            None
        } else {
            text
        };
        let event = KeyEvent {
            physical_key,
            logical_key,
            text: text.clone(),
            location,
            state,
            repeat,
            platform_specific: KeyEventExtra {
                text_with_all_modifiers: text,
                key_without_modifiers,
            },
        };
        self.queue
            .push_back(Input_::Window(WindowEvent::KeyboardInput {
                device_id,
                event,
                is_synthetic: false,
            }));
    }
}

/// The key a US layout gives, and where it is.
fn logical(physical: PhysicalKey, shift: bool) -> (Key, KeyLocation) {
    use KeyCode as K;
    let PhysicalKey::Code(code) = physical else {
        return (
            Key::Unidentified(crate::keyboard::NativeKey::Unidentified),
            KeyLocation::Standard,
        );
    };
    let named = |k: NamedKey| (Key::Named(k), KeyLocation::Standard);
    let left = |k: NamedKey| (Key::Named(k), KeyLocation::Left);
    let right = |k: NamedKey| (Key::Named(k), KeyLocation::Right);
    let pair = |lower: &str, upper: &str| {
        (
            Key::Character(SmolStr::new(if shift { upper } else { lower })),
            KeyLocation::Standard,
        )
    };
    let letter = |c: char| {
        let c = if shift { c.to_ascii_uppercase() } else { c };
        (
            Key::Character(SmolStr::new(c.encode_utf8(&mut [0; 4]))),
            KeyLocation::Standard,
        )
    };
    match code {
        K::KeyA => letter('a'),
        K::KeyB => letter('b'),
        K::KeyC => letter('c'),
        K::KeyD => letter('d'),
        K::KeyE => letter('e'),
        K::KeyF => letter('f'),
        K::KeyG => letter('g'),
        K::KeyH => letter('h'),
        K::KeyI => letter('i'),
        K::KeyJ => letter('j'),
        K::KeyK => letter('k'),
        K::KeyL => letter('l'),
        K::KeyM => letter('m'),
        K::KeyN => letter('n'),
        K::KeyO => letter('o'),
        K::KeyP => letter('p'),
        K::KeyQ => letter('q'),
        K::KeyR => letter('r'),
        K::KeyS => letter('s'),
        K::KeyT => letter('t'),
        K::KeyU => letter('u'),
        K::KeyV => letter('v'),
        K::KeyW => letter('w'),
        K::KeyX => letter('x'),
        K::KeyY => letter('y'),
        K::KeyZ => letter('z'),
        K::Digit1 => pair("1", "!"),
        K::Digit2 => pair("2", "@"),
        K::Digit3 => pair("3", "#"),
        K::Digit4 => pair("4", "$"),
        K::Digit5 => pair("5", "%"),
        K::Digit6 => pair("6", "^"),
        K::Digit7 => pair("7", "&"),
        K::Digit8 => pair("8", "*"),
        K::Digit9 => pair("9", "("),
        K::Digit0 => pair("0", ")"),
        K::Minus => pair("-", "_"),
        K::Equal => pair("=", "+"),
        K::BracketLeft => pair("[", "{"),
        K::BracketRight => pair("]", "}"),
        K::Backslash => pair("\\", "|"),
        K::Semicolon => pair(";", ":"),
        K::Quote => pair("'", "\""),
        K::Backquote => pair("`", "~"),
        K::Comma => pair(",", "<"),
        K::Period => pair(".", ">"),
        K::Slash => pair("/", "?"),
        K::Space => named(NamedKey::Space),
        K::Enter => named(NamedKey::Enter),
        K::NumpadEnter => (Key::Named(NamedKey::Enter), KeyLocation::Numpad),
        K::Escape => named(NamedKey::Escape),
        K::Backspace => named(NamedKey::Backspace),
        K::Tab => named(NamedKey::Tab),
        K::CapsLock => named(NamedKey::CapsLock),
        K::ShiftLeft => left(NamedKey::Shift),
        K::ShiftRight => right(NamedKey::Shift),
        K::ControlLeft => left(NamedKey::Control),
        K::ControlRight => right(NamedKey::Control),
        K::AltLeft => left(NamedKey::Alt),
        K::AltRight => right(NamedKey::Alt),
        K::SuperLeft => left(NamedKey::Super),
        K::SuperRight => right(NamedKey::Super),
        K::ArrowUp => named(NamedKey::ArrowUp),
        K::ArrowDown => named(NamedKey::ArrowDown),
        K::ArrowLeft => named(NamedKey::ArrowLeft),
        K::ArrowRight => named(NamedKey::ArrowRight),
        K::Home => named(NamedKey::Home),
        K::End => named(NamedKey::End),
        K::PageUp => named(NamedKey::PageUp),
        K::PageDown => named(NamedKey::PageDown),
        K::Insert => named(NamedKey::Insert),
        K::Delete => named(NamedKey::Delete),
        K::F1 => named(NamedKey::F1),
        K::F2 => named(NamedKey::F2),
        K::F3 => named(NamedKey::F3),
        K::F4 => named(NamedKey::F4),
        K::F5 => named(NamedKey::F5),
        K::F6 => named(NamedKey::F6),
        K::F7 => named(NamedKey::F7),
        K::F8 => named(NamedKey::F8),
        K::F9 => named(NamedKey::F9),
        K::F10 => named(NamedKey::F10),
        K::F11 => named(NamedKey::F11),
        K::F12 => named(NamedKey::F12),
        K::AudioVolumeUp => named(NamedKey::AudioVolumeUp),
        K::AudioVolumeDown => named(NamedKey::AudioVolumeDown),
        K::AudioVolumeMute => named(NamedKey::AudioVolumeMute),
        K::Power => named(NamedKey::Power),
        _ => (
            Key::Unidentified(crate::keyboard::NativeKey::Unidentified),
            KeyLocation::Standard,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sysfs_modes() {
        assert_eq!(parse_size("640x480"), Some((640, 480)));
        assert_eq!(parse_size("1920x1080i\n"), Some((1920, 1080)));
        assert_eq!(parse_size("garbage"), None);
    }

    #[test]
    fn us_layout_shifts_digits_and_letters() {
        let key = |code, shift| logical(PhysicalKey::Code(code), shift).0;
        assert_eq!(
            key(KeyCode::Digit2, true),
            Key::Character(SmolStr::new("@"))
        );
        assert_eq!(key(KeyCode::KeyQ, false), Key::Character(SmolStr::new("q")));
        assert_eq!(key(KeyCode::KeyQ, true), Key::Character(SmolStr::new("Q")));
    }

    #[test]
    fn input_event_matches_the_kernel_layout() {
        // 64-bit Linux: a 16-byte timeval, two u16 and an i32.
        assert_eq!(std::mem::size_of::<InputEvent>(), 24);
    }
}
