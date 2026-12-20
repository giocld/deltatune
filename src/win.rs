use crate::cli::Cli;
use crate::config::Settings;
use crate::control::{self, PidFile};
use crate::display::{Display, MediaInfo};
use crate::font::Fonts;
use crate::render;
use crate::smtc;
use crate::startup;
use crate::theme;
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};

#[path = "tray.rs"]
mod tray;

use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EnumDisplayMonitors, GetDC,
    GetMonitorInfoW, ReleaseDC, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, HMONITOR,
    MONITORINFO, MONITORINFOEXW,
};
use windows::Win32::System::Console::{
    FreeConsole, GetConsoleProcessList, SetConsoleCtrlHandler, CTRL_BREAK_EVENT, CTRL_CLOSE_EVENT,
    CTRL_C_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    EndMenu, GetClassNameW, GetMessageW, KillTimer, PostMessageW, RegisterClassExW,
    RegisterWindowMessageW, SetTimer, SetWindowPos, ShowWindow, TranslateMessage,
    UpdateLayeredWindow, HWND_TOPMOST, MSG, MSGFLT_ALLOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WINDOWPOS,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_DISPLAYCHANGE, WM_DPICHANGED,
    WM_ENDSESSION, WM_QUERYENDSESSION, WM_SETTINGCHANGE, WM_TIMER, WM_WINDOWPOSCHANGING,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

const OVERLAY_CLASS: PCWSTR = w!("DeltaTuneOverlay");
const OVERLAY_CLASS_NAME: &str = "DeltaTuneOverlay";

const TIMER_ANIM: usize = 1;
const TIMER_POLL: usize = 2;
const POLL_INTERVAL_MS: u32 = 250;
const SHUTDOWN_WAIT: Duration = Duration::from_secs(4);

static HOST_HWND: AtomicIsize = AtomicIsize::new(0);
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
/// "TaskbarCreated" is broadcast as a sent message; the window procedure
/// re-posts it under this id so the main loop can handle it.
const WM_APP_TASKBAR_CREATED: u32 = WM_APP + 8;
/// Set while the tray menu runs its own modal message loop.
static MENU_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Control messages (bit n = WM_APP + n) that arrived while the menu was open.
static DEFERRED_APP_MSGS: AtomicU32 = AtomicU32::new(0);
/// Latest deferred tray toggle notification (wParam, lParam), re-posted after
/// the menu closes. Context-menu notifications are dropped instead so the menu
/// does not immediately reopen.
static DEFERRED_TRAY_TOGGLE: Mutex<Option<(WPARAM, LPARAM)>> = Mutex::new(None);

/// `TrackPopupMenu` dispatches posted messages straight to `wnd_proc`, so our
/// own loop never sees them. Remember host control messages that arrive
/// meanwhile and re-post them once the menu has closed.
fn defer_while_menu_open(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
    let first = control::WM_APP_MEDIA;
    let last = control::WM_APP_QUIT;
    if !MENU_ACTIVE.load(Ordering::SeqCst)
        || hwnd.0 as isize != HOST_HWND.load(Ordering::SeqCst)
        || !((first..=last).contains(&msg)
            || msg == WM_APP_TASKBAR_CREATED
            || msg == tray::WM_APP_TRAY_EVENT)
    {
        return false;
    }
    if msg == tray::WM_APP_TRAY_EVENT {
        let event = (lparam.0 & 0xFFFF) as u32;
        if tray::tray_action(event) == Some(tray::TrayEvent::Toggle) {
            *DEFERRED_TRAY_TOGGLE
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some((wparam, lparam));
        }
        return true;
    }
    DEFERRED_APP_MSGS.fetch_or(1 << (msg - WM_APP), Ordering::SeqCst);
    if msg == control::WM_APP_QUIT {
        unsafe {
            let _ = EndMenu();
        }
    }
    true
}

fn repost_deferred(host: HWND) {
    let pending = DEFERRED_APP_MSGS.swap(0, Ordering::SeqCst);
    for bit in 0..32u32 {
        if pending & (1 << bit) != 0 {
            unsafe {
                let _ = PostMessageW(Some(host), WM_APP + bit, WPARAM(0), LPARAM(0));
            }
        }
    }
    let tray_toggle = DEFERRED_TRAY_TOGGLE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    if let Some((wparam, lparam)) = tray_toggle {
        unsafe {
            let _ = PostMessageW(Some(host), tray::WM_APP_TRAY_EVENT, wparam, lparam);
        }
    }
}

fn taskbar_created_message() -> u32 {
    TASKBAR_CREATED.load(Ordering::SeqCst)
}

fn shutdown_signal() -> &'static (Mutex<bool>, Condvar) {
    static SIGNAL: OnceLock<(Mutex<bool>, Condvar)> = OnceLock::new();
    SIGNAL.get_or_init(|| (Mutex::new(false), Condvar::new()))
}

fn reset_shutdown_signal() {
    let (lock, _) = shutdown_signal();
    let mut done = lock.lock().unwrap_or_else(|e| e.into_inner());
    *done = false;
}

fn mark_shutdown_complete() {
    let (lock, cvar) = shutdown_signal();
    let mut done = lock.lock().unwrap_or_else(|e| e.into_inner());
    *done = true;
    cvar.notify_all();
}

fn wait_for_shutdown(timeout: Duration) {
    let (lock, cvar) = shutdown_signal();
    let done = lock.lock().unwrap_or_else(|e| e.into_inner());
    if *done {
        return;
    }
    let _ = cvar.wait_timeout_while(done, timeout, |done| !*done);
}

fn is_overlay_window(hwnd: HWND) -> bool {
    let mut buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return false;
    }
    let expected: Vec<u16> = OVERLAY_CLASS_NAME.encode_utf16().collect();
    &buf[..len as usize] == expected.as_slice()
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let is_host = hwnd.0 as isize == HOST_HWND.load(Ordering::SeqCst);
    match msg {
        // Sent (not posted) by Explorer, so they bypass GetMessageW in the
        // main loop: forward them into our queue under private ids.
        x if is_host && x == tray::WM_APP_TRAY => {
            let _ = PostMessageW(Some(hwnd), tray::WM_APP_TRAY_EVENT, wparam, lparam);
            LRESULT(0)
        }
        x if is_host && x != 0 && x == taskbar_created_message() => {
            let _ = PostMessageW(Some(hwnd), WM_APP_TASKBAR_CREATED, WPARAM(0), LPARAM(0));
            LRESULT(0)
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE => {
            // Overlay windows also receive some of these (notably
            // WM_DPICHANGED); always route the relayout to the host window.
            let host = HOST_HWND.load(Ordering::SeqCst);
            if host != 0 {
                let _ = PostMessageW(
                    Some(HWND(host as *mut c_void)),
                    control::WM_APP_RELAYOUT,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
            LRESULT(0)
        }
        WM_WINDOWPOSCHANGING => {
            if is_overlay_window(hwnd) {
                let pos = lparam.0 as *mut WINDOWPOS;
                if !pos.is_null() {
                    (*pos).hwndInsertAfter = HWND_TOPMOST;
                    (*pos).flags &= !SWP_NOZORDER;
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_QUERYENDSESSION if is_host => LRESULT(1),
        // When detached or started from the Run key there is no console, so
        // the console control handler never fires. Windows sends this to the
        // main thread (which is blocked inside this call, so the message loop
        // cannot run cleanup): do the essential cleanup synchronously before
        // the process is terminated.
        WM_ENDSESSION if is_host => {
            if wparam.0 != 0 {
                tray::delete_icon_for(hwnd);
                let _ = control::remove_pidfile_if(&control::pidfile_path(), std::process::id());
            }
            LRESULT(0)
        }
        x if defer_while_menu_open(hwnd, x, wparam, lparam) => LRESULT(0),
        x if x == control::WM_APP_RELAYOUT => LRESULT(0),
        // `taskkill` without /F, or a shutdown helper, asks politely: route it
        // through the normal exit path so the PID file is cleaned up.
        WM_CLOSE => {
            let host = HOST_HWND.load(Ordering::SeqCst);
            if host != 0 {
                let _ = PostMessageW(
                    Some(HWND(host as *mut c_void)),
                    control::WM_APP_QUIT,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn console_ctrl_handler(ctrl_type: u32) -> BOOL {
    let handle = matches!(
        ctrl_type,
        CTRL_C_EVENT
            | CTRL_BREAK_EVENT
            | CTRL_CLOSE_EVENT
            | CTRL_LOGOFF_EVENT
            | CTRL_SHUTDOWN_EVENT
    );
    if handle {
        let host = HOST_HWND.load(Ordering::SeqCst);
        if host != 0 {
            let _ = PostMessageW(
                Some(HWND(host as *mut c_void)),
                control::WM_APP_QUIT,
                WPARAM(0),
                LPARAM(0),
            );
            // For close/logoff/shutdown Windows terminates the process as soon
            // as the handler returns, so wait for the main loop to remove the
            // PID file and destroy the windows before letting go.
            if matches!(
                ctrl_type,
                CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT
            ) {
                wait_for_shutdown(SHUTDOWN_WAIT);
            }
            return BOOL(1);
        }
    }
    BOOL(0)
}

struct Dib {
    hdc: HDC,
    hbmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    width: i32,
    height: i32,
}

impl Dib {
    fn new(width: i32, height: i32) -> Result<Self, String> {
        unsafe {
            let hdc = CreateCompatibleDC(None);
            if hdc.0.is_null() {
                return Err("CreateCompatibleDC failed".into());
            }
            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = width;
            bmi.bmiHeader.biHeight = -height;
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB.0;
            let mut bits: *mut c_void = null_mut();
            let hbmp = match CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(b) => b,
                Err(e) => {
                    let _ = DeleteDC(hdc);
                    return Err(format!("CreateDIBSection failed: {e}"));
                }
            };
            let old = SelectObject(hdc, HGDIOBJ(hbmp.0));
            Ok(Self {
                hdc,
                hbmp,
                old,
                bits: bits as *mut u8,
                width,
                height,
            })
        }
    }

    fn pixels_mut(&mut self) -> &mut [u8] {
        unsafe {
            std::slice::from_raw_parts_mut(self.bits, (self.width * self.height * 4) as usize)
        }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.hdc, self.old);
            let _ = DeleteObject(HGDIOBJ(self.hbmp.0));
            let _ = DeleteDC(self.hdc);
        }
    }
}

struct OverlayWindow {
    hwnd: HWND,
    dib: Option<Dib>,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    needs_render: bool,
    needs_topmost: bool,
}

impl Drop for OverlayWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

#[derive(Clone, Debug)]
struct Monitor {
    device: String,
    rect: RECT,
    dpi: u32,
}

impl Monitor {
    fn scale(&self) -> f64 {
        self.dpi.max(48) as f64 / 96.0
    }

    fn logical_size(&self) -> (f64, f64) {
        let s = self.scale();
        (
            (self.rect.right - self.rect.left) as f64 / s,
            (self.rect.bottom - self.rect.top) as f64 / s,
        )
    }
}

struct EnumMonitorsData {
    monitors: Vec<Monitor>,
}

unsafe extern "system" fn enum_monitor_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _lprect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let data = &mut *(lparam.0 as *mut EnumMonitorsData);
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if !GetMonitorInfoW(hmonitor, &mut info.monitorInfo as *mut MONITORINFO).as_bool() {
        return BOOL(1);
    }
    let len = info
        .szDevice
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(info.szDevice.len());
    let device = String::from_utf16_lossy(&info.szDevice[..len]);
    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    let _ = GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
    let dpi = if dpi_x >= 48 { dpi_x } else { 96 };
    data.monitors.push(Monitor {
        device,
        rect: info.monitorInfo.rcMonitor,
        dpi,
    });
    BOOL(1)
}

fn enumerate_monitors() -> Vec<Monitor> {
    let mut data = EnumMonitorsData {
        monitors: Vec::new(),
    };
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitor_proc),
            LPARAM(&mut data as *mut _ as isize),
        );
    }
    data.monitors
}

fn render_pending(needs_render: impl IntoIterator<Item = bool>) -> bool {
    needs_render.into_iter().any(|pending| pending)
}

fn monitor_matches(monitor: &Monitor, name: &str) -> bool {
    let name = name.trim();
    if monitor.device.eq_ignore_ascii_case(name) {
        return true;
    }
    let tail = monitor
        .device
        .rsplit('\\')
        .next()
        .unwrap_or(&monitor.device);
    let trimmed = name
        .trim_start_matches("\\\\.\\")
        .trim_start_matches("//./");
    tail.eq_ignore_ascii_case(trimmed)
}

fn position_in(
    rect: RECT,
    scale: f64,
    pos: (f32, f32),
    off: (f32, f32),
    width: i32,
    height: i32,
) -> (i32, i32) {
    let logical_w = (rect.right - rect.left) as f64 / scale;
    let logical_h = (rect.bottom - rect.top) as f64 / scale;
    let x = if pos.0 > 0.5 {
        let edge = (logical_w * pos.0 as f64 + off.0 as f64).round();
        let margin = logical_w - edge;
        rect.right - (margin * scale).round() as i32 - width
    } else {
        let edge = (logical_w * pos.0 as f64 + off.0 as f64).round();
        rect.left + (edge * scale).round() as i32
    };
    let y = if pos.1 > 0.5 {
        let edge = (logical_h * pos.1 as f64 + off.1 as f64).round();
        let margin = logical_h - edge;
        rect.bottom - (margin * scale).round() as i32 - height
    } else {
        let edge = (logical_h * pos.1 as f64 + off.1 as f64).round();
        rect.top + (edge * scale).round() as i32
    };
    (x, y)
}

struct App {
    host: HWND,
    hinstance: HINSTANCE,
    windows: HashMap<String, OverlayWindow>,
    monitors: Option<Vec<Monitor>>,
    settings: Settings,
    cli: Cli,
    fonts: Fonts,
    display: Display,
    config_path: PathBuf,
    config_raw: String,
    last_bad_raw: Option<String>,
    prefs: smtc::SharedPrefs,
    worker_wake: std::sync::mpsc::Sender<()>,
    events_rx: async_channel::Receiver<smtc::BackendEvent>,
    last_advance: Instant,
    anim_timer: Option<u32>,
    tray: Option<tray::Tray>,
    dirty: bool,
    quit: bool,
}

impl App {
    fn update_tray_tooltip(&mut self) {
        let text = tray::tooltip_text(self.display.current.as_ref());
        if let Some(tray) = self.tray.as_mut() {
            tray.set_tooltip(&text);
        }
    }

    fn sync_tray(&mut self) {
        if self.settings.tray_icon {
            if self.tray.is_some() {
                self.update_tray_tooltip();
                return;
            }
            let tooltip = tray::tooltip_text(self.display.current.as_ref());
            match tray::create_icon().and_then(|icon| tray::Tray::add(self.host, icon, &tooltip)) {
                Ok(tray) => {
                    eprintln!("deltatune: tray icon added");
                    self.tray = Some(tray);
                }
                Err(e) => eprintln!("deltatune: failed to add tray icon: {e}"),
            }
        } else if self.tray.is_some() {
            self.tray = None;
            eprintln!("deltatune: tray icon removed");
        }
    }

    fn post_to_host(&self, msg: u32) {
        unsafe {
            let _ = PostMessageW(Some(self.host), msg, WPARAM(0), LPARAM(0));
        }
    }

    fn show_tray_menu(&mut self, x: i32, y: i32) {
        let installed = startup::is_installed();
        MENU_ACTIVE.store(true, Ordering::SeqCst);
        let action = tray::show_menu(self.host, x, y, self.display.visible_override, installed);
        MENU_ACTIVE.store(false, Ordering::SeqCst);
        repost_deferred(self.host);
        let Some(action) = action else {
            return;
        };
        match action {
            tray::MenuAction::ToggleOverlay => self.post_to_host(control::WM_APP_TOGGLE),
            tray::MenuAction::ReloadSettings => self.post_to_host(control::WM_APP_RELOAD),
            tray::MenuAction::Quit => self.post_to_host(control::WM_APP_QUIT),
            tray::MenuAction::OpenSettings => {
                if let Err(e) = tray::open_path_or_folder(self.host, &self.config_path) {
                    eprintln!("deltatune: failed to open settings file: {e}");
                }
            }
            tray::MenuAction::OpenLog => {
                let path = crate::logfile::default_log_path();
                if let Err(e) = tray::open_path_or_folder(self.host, &path) {
                    eprintln!("deltatune: failed to open log file: {e}");
                }
            }
            tray::MenuAction::ToggleStartup => {
                let result = if installed {
                    startup::uninstall()
                } else {
                    startup::install()
                };
                match result {
                    Ok(message) => eprintln!("deltatune: {message}"),
                    Err(e) => eprintln!("deltatune: {e}"),
                }
            }
        }
    }

    fn advance_to(&mut self, now: Instant) {
        let dt = now
            .saturating_duration_since(self.last_advance)
            .as_secs_f64();
        self.last_advance = now;
        if dt > 0.0 && self.display.tick(dt, &self.settings) {
            self.dirty = true;
        }
    }

    fn on_media(&mut self, media: Option<MediaInfo>) {
        self.advance_to(Instant::now());
        if self.display.on_media(media, &self.settings, &self.fonts) {
            self.dirty = true;
        }
        self.update_tray_tooltip();
    }

    fn on_progress(&mut self, info: smtc::ProgressInfo) {
        self.advance_to(Instant::now());
        if self.display.update_progress(
            &info.player,
            info.position_us,
            info.duration_us,
            info.playback_rate,
            &self.settings,
            &self.fonts,
        ) {
            self.dirty = true;
        }
    }

    fn push_prefs(&self) {
        {
            let mut prefs = self.prefs.lock().unwrap();
            prefs.preferred = self.settings.preferred_players.clone();
            prefs.ignore = self.settings.ignore_players.clone();
        }
        let _ = self.worker_wake.send(());
    }

    fn reload_palette(&mut self) {
        let old = self.settings.stylix_palette;
        self.settings.refresh_stylix();
        if self.settings.stylix_palette != old {
            if self
                .display
                .refresh_for_settings(&self.settings, &self.fonts)
            {
                self.dirty = true;
            }
            self.dirty = true;
        }
    }

    fn reload_settings(&mut self) {
        let Ok(raw) = std::fs::read_to_string(&self.config_path) else {
            return;
        };
        if raw == self.config_raw {
            return;
        }
        match serde_json::from_str::<Settings>(&raw) {
            Ok(mut settings) => {
                settings.normalize();
                self.cli.apply_overrides(&mut settings);
                self.settings = settings;
                self.monitors = None;
                self.config_raw = raw;
                self.last_bad_raw = None;
                self.push_prefs();
                if self
                    .display
                    .refresh_for_settings(&self.settings, &self.fonts)
                {
                    self.dirty = true;
                }
                self.sync_tray();
                self.dirty = true;
            }
            Err(e) => {
                if self.last_bad_raw.as_deref() != Some(raw.as_str()) {
                    eprintln!("deltatune: ignoring invalid settings: {e}");
                    self.last_bad_raw = Some(raw);
                }
            }
        }
    }

    fn poll_config(&mut self) {
        if theme::is_stylix(&self.settings.theme) {
            self.reload_palette();
        }
        self.reload_settings();
    }

    fn toggle_visible(&mut self) {
        self.advance_to(Instant::now());
        let _ = self.display.toggle_visible(&self.settings, &self.fonts);
        self.dirty = true;
    }

    fn position_for(&self, monitor: &Monitor, width: i32, height: i32) -> (i32, i32) {
        let pos = self.settings.position;
        let off = self.settings.offset;
        position_in(
            monitor.rect,
            monitor.scale(),
            (pos.x, pos.y),
            (off.x, off.y),
            width,
            height,
        )
    }

    fn sync_surfaces(&mut self) {
        if !self.display.is_visible() {
            self.windows.clear();
            self.dirty = false;
            return;
        }
        if self.monitors.is_none() {
            self.monitors = Some(enumerate_monitors());
        }
        let screen = self.settings.screen_name.clone();
        let selected: Vec<Monitor> = self
            .monitors
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .filter(|m| screen.is_empty() || monitor_matches(m, &screen))
            .cloned()
            .collect();
        if selected.is_empty() {
            self.windows.clear();
            self.dirty = false;
            return;
        }
        let min_logical_w = selected
            .iter()
            .map(|m| m.logical_size().0.floor() as i32)
            .min();
        let limit = render::max_text_width(&self.settings, min_logical_w);
        if self
            .display
            .set_max_text_width(limit, &self.settings, &self.fonts)
        {
            self.dirty = true;
        }
        let desired = render::logical_size(&self.display, &self.settings, &self.fonts);
        let eligible: HashSet<String> = selected.iter().map(|m| m.device.clone()).collect();
        self.windows.retain(|id, _| eligible.contains(id));

        let global_dirty = self.dirty;
        for monitor in &selected {
            let scale = monitor.scale();
            let width = ((desired.width as f64 * scale).ceil() as i32).max(1);
            let height = ((desired.height as f64 * scale).ceil() as i32).max(1);
            let (x, y) = self.position_for(monitor, width, height);

            if !self.windows.contains_key(&monitor.device) {
                match create_overlay_window(self.hinstance, x, y, width, height) {
                    Ok(hwnd) => {
                        self.windows.insert(
                            monitor.device.clone(),
                            OverlayWindow {
                                hwnd,
                                dib: None,
                                x,
                                y,
                                width,
                                height,
                                needs_render: true,
                                needs_topmost: true,
                            },
                        );
                    }
                    Err(e) => {
                        eprintln!("deltatune: failed to create overlay window: {e}");
                        continue;
                    }
                }
            }

            let display = &self.display;
            let settings = &self.settings;
            let fonts = &self.fonts;
            let Some(window) = self.windows.get_mut(&monitor.device) else {
                continue;
            };
            if window.x != x || window.y != y || window.width != width || window.height != height {
                if window.width != width || window.height != height {
                    window.dib = None;
                }
                window.x = x;
                window.y = y;
                window.width = width;
                window.height = height;
                unsafe {
                    let _ = SetWindowPos(
                        window.hwnd,
                        Some(HWND_TOPMOST),
                        x,
                        y,
                        width,
                        height,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
                window.needs_render = true;
            }
            if global_dirty {
                window.needs_render = true;
            }
            if !window.needs_render {
                continue;
            }
            if window.dib.is_none() {
                match Dib::new(width, height) {
                    Ok(dib) => window.dib = Some(dib),
                    Err(e) => {
                        eprintln!("deltatune: {e}");
                        continue;
                    }
                }
            }
            let Some(dib) = window.dib.as_mut() else {
                continue;
            };
            render::render(
                dib.pixels_mut(),
                width as u32,
                height as u32,
                display,
                settings,
                fonts,
                scale,
            );
            if window.needs_topmost {
                assert_topmost(window.hwnd);
                window.needs_topmost = false;
            }
            match update_layered(window.hwnd, dib, x, y) {
                Ok(()) => window.needs_render = false,
                Err(e) => eprintln!("deltatune: UpdateLayeredWindow failed: {e}"),
            }
        }
        // Keep dirty while any window still needs a render (e.g. Dib::new or
        // UpdateLayeredWindow failed). The loop blocks in GetMessageW between
        // attempts, so TIMER_POLL (250 ms) bounds the retry rate.
        self.dirty = render_pending(self.windows.values().map(|w| w.needs_render));
    }

    fn rearm_timer(&mut self) {
        // Deadlines are relative to the last animation advance, which may be
        // older than "now" if unrelated messages woke the loop since then.
        let stale = self.last_advance.elapsed().as_secs_f64();
        let ms = self
            .display
            .next_deadline(&self.settings)
            .map(|secs| (((secs - stale) * 1000.0).ceil() as i64).clamp(1, 60_000) as u32);
        match (self.anim_timer, ms) {
            (Some(prev), Some(next)) if prev.abs_diff(next) <= 1 => {}
            (_, Some(next)) => {
                if unsafe { SetTimer(Some(self.host), TIMER_ANIM, next, None) } != 0 {
                    self.anim_timer = Some(next);
                }
            }
            (Some(_), None) => {
                unsafe {
                    let _ = KillTimer(Some(self.host), TIMER_ANIM);
                }
                self.anim_timer = None;
            }
            (None, None) => {}
        }
    }

    fn handle_message(&mut self, msg: &MSG) {
        let now = Instant::now();
        match msg.message {
            WM_TIMER => {
                self.advance_to(now);
                let id = msg.wParam.0;
                if id == TIMER_POLL {
                    self.poll_config();
                }
            }
            x if x == control::WM_APP_MEDIA => {
                self.advance_to(now);
                while let Ok(event) = self.events_rx.try_recv() {
                    match event {
                        smtc::BackendEvent::Media(media) => self.on_media(media),
                        smtc::BackendEvent::Progress(info) => self.on_progress(info),
                    }
                }
            }
            x if x == control::WM_APP_RELAYOUT => {
                self.monitors = None;
                self.dirty = true;
            }
            x if x == control::WM_APP_TOGGLE && msg.hwnd == self.host => {
                self.toggle_visible();
            }
            x if x == control::WM_APP_RELOAD && msg.hwnd == self.host => {
                self.advance_to(now);
                self.config_raw.clear();
                self.reload_settings();
                if theme::is_stylix(&self.settings.theme) {
                    self.reload_palette();
                }
            }
            x if x == control::WM_APP_QUIT && msg.hwnd == self.host => {
                self.quit = true;
            }
            x if x == WM_APP_TASKBAR_CREATED && msg.hwnd == self.host => {
                match self.tray.as_mut() {
                    Some(tray) => {
                        if let Err(e) = tray.readd() {
                            eprintln!("deltatune: failed to restore tray icon: {e}");
                        }
                    }
                    // Started before the taskbar existed (e.g. from the Run
                    // key at login): the first add failed, so try again now.
                    None => self.sync_tray(),
                }
            }
            x if x == tray::WM_APP_TRAY_EVENT && msg.hwnd == self.host => {
                let event = (msg.lParam.0 & 0xFFFF) as u32;
                let x = (msg.wParam.0 & 0xFFFF) as u16 as i16 as i32;
                let y = ((msg.wParam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
                match tray::tray_action(event) {
                    Some(tray::TrayEvent::Toggle) => self.toggle_visible(),
                    Some(tray::TrayEvent::ContextMenu) => self.show_tray_menu(x, y),
                    None => {}
                }
            }
            _ => {}
        }
    }
}

fn register_window_classes(hinstance: HINSTANCE) -> Result<(), String> {
    for class_name in [control::HOST_CLASS, OVERLAY_CLASS] {
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: Default::default(),
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: Default::default(),
            hCursor: Default::default(),
            hbrBackground: Default::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: class_name,
            hIconSm: Default::default(),
        };
        let atom = unsafe { RegisterClassExW(&wc) };
        if atom == 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(1410) {
                return Err(format!("RegisterClassExW failed: {err}"));
            }
        }
    }
    Ok(())
}

fn create_overlay_window(
    hinstance: HINSTANCE,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> Result<HWND, String> {
    let ex_style =
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE;
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            OVERLAY_CLASS,
            w!("DeltaTune"),
            WS_POPUP,
            x,
            y,
            width,
            height,
            None,
            None,
            Some(hinstance),
            None,
        )
    }
    .map_err(|e| e.to_string())?;
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            x,
            y,
            width,
            height,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }
    Ok(hwnd)
}

fn assert_topmost(hwnd: HWND) {
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

fn update_layered(hwnd: HWND, dib: &Dib, x: i32, y: i32) -> Result<(), String> {
    unsafe {
        let screen = GetDC(None);
        let dst = POINT { x, y };
        let size = SIZE {
            cx: dib.width,
            cy: dib.height,
        };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let result = UpdateLayeredWindow(
            hwnd,
            Some(screen),
            Some(&dst),
            Some(&size),
            Some(dib.hdc),
            Some(&src),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        let _ = ReleaseDC(None, screen);
        result.map_err(|e| e.to_string())
    }
}

/// Detach from the console if nobody else uses it, i.e. when the overlay was
/// started from Explorer, a shortcut or the Startup folder rather than from a
/// terminal. Without this, a console window would sit open next to the
/// overlay and closing it would kill the service. Use --detach to background
/// the overlay from a terminal.
#[allow(dead_code)]
pub fn hide_own_console() {
    let mut pids = [0u32; 2];
    let count = unsafe { GetConsoleProcessList(&mut pids) };
    if count == 1 {
        unsafe {
            let _ = FreeConsole();
        }
    }
}

fn set_dpi_awareness() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

pub fn doctor_platform(settings: &Settings) -> bool {
    set_dpi_awareness();
    let mut failed = false;
    if theme::is_stylix(&settings.theme) {
        if settings.stylix_palette.is_some() {
            let location = theme::stylix_palette_path()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "(unknown path)".to_string());
            println!("[ok] stylix palette: found at {location}");
        } else {
            println!("[warn] stylix palette: not found, falling back to solitude");
        }
    }

    let monitors = enumerate_monitors();
    if monitors.is_empty() {
        println!("[warn] displays: no monitors reported");
    } else {
        for m in &monitors {
            println!(
                "[ok] display {}: {}x{} at {} DPI",
                m.device,
                m.rect.right - m.rect.left,
                m.rect.bottom - m.rect.top,
                m.dpi
            );
        }
    }

    match smtc::list_players() {
        Ok(players) => {
            if players.is_empty() {
                println!("[warn] SMTC: available, no media sessions");
            } else {
                println!("[ok] SMTC: sessions: {}", players.join(", "));
            }
        }
        Err(e) => {
            println!("[fail] SMTC: {e}");
            failed = true;
        }
    }
    failed
}

pub fn run(
    cli: Cli,
    config_path: PathBuf,
    settings: Settings,
    config_raw: String,
    _config_name: std::ffi::OsString,
    fonts: Fonts,
) -> i32 {
    set_dpi_awareness();

    let hmodule: HMODULE = match unsafe { GetModuleHandleW(None) } {
        Ok(m) => m,
        Err(e) => {
            eprintln!("deltatune: GetModuleHandleW failed: {e}");
            return 1;
        }
    };
    let hinstance = HINSTANCE(hmodule.0);
    if let Err(e) = register_window_classes(hinstance) {
        eprintln!("deltatune: {e}");
        return 1;
    }

    let host = match unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            control::HOST_CLASS,
            w!("DeltaTune"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance),
            None,
        )
    } {
        Ok(h) => h,
        Err(e) => {
            eprintln!("deltatune: failed to create host window: {e}");
            return 1;
        }
    };
    HOST_HWND.store(host.0 as isize, Ordering::SeqCst);
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    TASKBAR_CREATED.store(taskbar_created, Ordering::SeqCst);
    // Explorer broadcasts TaskbarCreated and sends tray callbacks from a
    // lower integrity level; allow them through UIPI when running elevated.
    unsafe {
        if taskbar_created != 0 {
            let _ = ChangeWindowMessageFilterEx(host, taskbar_created, MSGFLT_ALLOW, None);
        }
        let _ = ChangeWindowMessageFilterEx(host, tray::WM_APP_TRAY, MSGFLT_ALLOW, None);
    }
    reset_shutdown_signal();
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(console_ctrl_handler), true);
    }

    let prefs = smtc::new_prefs_handle();
    {
        let mut p = prefs.lock().unwrap();
        p.preferred = settings.preferred_players.clone();
        p.ignore = settings.ignore_players.clone();
    }
    let (events_tx, events_rx) = async_channel::unbounded::<smtc::BackendEvent>();
    let host_raw = host.0 as isize;
    let wake = Arc::new(move || unsafe {
        let _ = PostMessageW(
            Some(HWND(host_raw as *mut c_void)),
            control::WM_APP_MEDIA,
            WPARAM(0),
            LPARAM(0),
        );
    });
    let worker_wake = smtc::spawn(prefs.clone(), events_tx, wake);

    let mut app = App {
        host,
        hinstance,
        windows: HashMap::new(),
        monitors: None,
        settings,
        cli,
        fonts,
        display: Display::new(),
        config_path,
        config_raw,
        last_bad_raw: None,
        prefs,
        worker_wake,
        events_rx,
        last_advance: Instant::now(),
        anim_timer: None,
        tray: None,
        dirty: true,
        quit: false,
    };
    app.sync_tray();

    unsafe {
        SetTimer(Some(host), TIMER_POLL, POLL_INTERVAL_MS, None);
    }

    let pidfile = match PidFile::create(control::pidfile_path()) {
        Ok(p) => p,
        Err(e) => {
            eprintln!(
                "deltatune: failed to write PID file {}: {e}",
                control::pidfile_path().display()
            );
            mark_shutdown_complete();
            return 1;
        }
    };

    unsafe {
        let _ = ShowWindow(host, SW_HIDE);
    }
    loop {
        if app.dirty {
            app.sync_surfaces();
        }
        if app.quit {
            break;
        }
        app.rearm_timer();
        let mut msg = MSG::default();
        // 0 = WM_QUIT, -1 = error; either way the loop is over.
        if unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 <= 0 {
            break;
        }
        app.handle_message(&msg);
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    app.windows.clear();
    // Drop the tray (NIM_DELETE + DestroyIcon) before destroying the host window.
    app.tray = None;
    drop(app);
    pidfile.cleanup();
    drop(pidfile);
    unsafe {
        let _ = KillTimer(Some(host), TIMER_ANIM);
        let _ = KillTimer(Some(host), TIMER_POLL);
        let _ = DestroyWindow(host);
    }
    HOST_HWND.store(0, Ordering::SeqCst);
    mark_shutdown_complete();
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_monitor(
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        dpi: u32,
        device: &str,
    ) -> Monitor {
        Monitor {
            device: device.to_string(),
            rect: RECT {
                left,
                top,
                right,
                bottom,
            },
            dpi,
        }
    }

    fn assert_inside(rect: RECT, x: i32, y: i32, width: i32, height: i32) {
        assert!(x >= rect.left, "x={x} < left={}", rect.left);
        assert!(y >= rect.top, "y={y} < top={}", rect.top);
        assert!(
            x + width <= rect.right,
            "right {} > {}",
            x + width,
            rect.right
        );
        assert!(
            y + height <= rect.bottom,
            "bottom {} > {}",
            y + height,
            rect.bottom
        );
    }

    #[test]
    fn monitor_matches_device_names() {
        let m = test_monitor(0, 0, 1920, 1080, 96, r"\\.\DISPLAY1");
        assert!(monitor_matches(&m, r"\\.\DISPLAY1"));
        assert!(monitor_matches(&m, "DISPLAY1"));
        assert!(monitor_matches(&m, "display1"));
        assert!(monitor_matches(&m, "  display1  "));
        assert!(!monitor_matches(&m, "DISPLAY2"));
        assert!(!monitor_matches(&m, r"\\.\DISPLAY2"));
        assert!(!monitor_matches(&m, ""));
    }

    #[test]
    fn positions_on_primary_monitor() {
        let rect = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let (w, h) = (240, 60);
        // 100% scale: logical size equals physical pixels.
        let tl = position_in(rect, 1.0, (0.0, 0.0), (0.0, 0.0), w, h);
        assert_eq!(tl, (0, 0));
        let br = position_in(rect, 1.0, (1.0, 1.0), (0.0, 0.0), w, h);
        assert_eq!(br, (1680, 1020));
        assert_inside(rect, tl.0, tl.1, w, h);
        assert_inside(rect, br.0, br.1, w, h);

        // 150% scale: logical size is 1280x720, the physical window is larger.
        let (sw, sh) = (360, 90);
        let tl150 = position_in(rect, 1.5, (0.0, 0.0), (0.0, 0.0), sw, sh);
        assert_eq!(tl150, (0, 0));
        let br150 = position_in(rect, 1.5, (1.0, 1.0), (0.0, 0.0), sw, sh);
        assert_eq!(br150, (1560, 990));
        assert_inside(rect, tl150.0, tl150.1, sw, sh);
        assert_inside(rect, br150.0, br150.1, sw, sh);
        // A non-anchor position is a logical offset scaled to physical pixels.
        let mid150 = position_in(rect, 1.5, (0.5, 0.5), (0.0, 0.0), sw, sh);
        assert_eq!(mid150, (960, 540));
    }

    #[test]
    fn positions_on_monitor_left_of_primary() {
        let rect = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        let (w, h) = (240, 60);
        let tl = position_in(rect, 1.0, (0.0, 0.0), (0.0, 0.0), w, h);
        assert_eq!(tl, (-1920, 0));
        let br = position_in(rect, 1.0, (1.0, 1.0), (0.0, 0.0), w, h);
        assert_eq!(br, (-240, 1020));
        assert_inside(rect, tl.0, tl.1, w, h);
        assert_inside(rect, br.0, br.1, w, h);

        let (sw, sh) = (360, 90);
        let tl150 = position_in(rect, 1.5, (0.0, 0.0), (0.0, 0.0), sw, sh);
        assert_eq!(tl150, (-1920, 0));
        let br150 = position_in(rect, 1.5, (1.0, 1.0), (0.0, 0.0), sw, sh);
        assert_eq!(br150, (-360, 990));
        assert_inside(rect, tl150.0, tl150.1, sw, sh);
        assert_inside(rect, br150.0, br150.1, sw, sh);
    }

    #[test]
    fn positioned_overlays_stay_inside_monitor() {
        let rects = [
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            RECT {
                left: -1920,
                top: 0,
                right: 0,
                bottom: 1080,
            },
            RECT {
                left: 1920,
                top: -200,
                right: 3840,
                bottom: 880,
            },
        ];
        let positions = [
            (0.0, 0.0),
            (0.0, 1.0),
            (1.0, 0.0),
            (1.0, 1.0),
            (0.975, 0.025),
        ];
        for rect in rects {
            for scale in [1.0, 1.5] {
                let (w, h) = ((240.0 * scale) as i32, (60.0 * scale) as i32);
                for pos in positions {
                    let (x, y) = position_in(rect, scale, pos, (0.0, 0.0), w, h);
                    assert_inside(rect, x, y, w, h);
                }
            }
        }
    }

    #[test]
    fn render_pending_keeps_dirty_until_all_windows_rendered() {
        assert!(!render_pending(std::iter::empty()));
        assert!(!render_pending([false, false]));
        assert!(render_pending([false, true]));
        assert!(render_pending([true, false]));
        assert!(render_pending([true, true]));
    }

    #[test]
    fn monitor_scale_uses_dpi() {
        let normal = test_monitor(0, 0, 1920, 1080, 96, "DISPLAY1");
        let scaled = test_monitor(0, 0, 1920, 1080, 144, "DISPLAY1");
        assert!((normal.scale() - 1.0).abs() < f64::EPSILON);
        assert!((scaled.scale() - 1.5).abs() < f64::EPSILON);
    }
}
