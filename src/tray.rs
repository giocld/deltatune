use std::ffi::c_void;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null_mut;

use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NOTIFYICONDATAW, NOTIFYICON_VERSION_4,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos,
    GetSystemMetrics, PostMessageW, SetForegroundWindow, TrackPopupMenu, HICON, ICONINFO,
    MF_CHECKED, MF_SEPARATOR, MF_STRING, SM_CXSMICON, SW_SHOWNORMAL, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_APP, WM_CONTEXTMENU, WM_NULL,
};

/// Callback message sent to the host window for tray icon events.
pub const WM_APP_TRAY: u32 = WM_APP + 6;
/// `WM_APP_TRAY` re-posted into our own queue. Explorer *sends* tray
/// callbacks straight to the window procedure, so the main loop would never
/// see them; the window procedure forwards them under this id instead.
pub const WM_APP_TRAY_EVENT: u32 = WM_APP + 7;
/// Keyboard selection notification (NIN_KEYSELECT, missing from windows 0.61).
pub const NIN_KEYSELECT: u32 = 1025;

const TRAY_UID: u32 = 1;
const TIP_UNITS: usize = 128;

const ID_TOGGLE: u32 = 1;
const ID_RELOAD: u32 = 2;
const ID_OPEN_SETTINGS: u32 = 3;
const ID_OPEN_LOG: u32 = 4;
const ID_STARTUP: u32 = 5;
const ID_QUIT: u32 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    Toggle,
    ContextMenu,
}

/// Decode the `lParam` notification from a `WM_APP_TRAY_EVENT` message.
///
/// With `NOTIFYICON_VERSION_4`, a left click produces both `WM_LBUTTONUP` and
/// `NIN_SELECT`; only the latter (and `NIN_KEYSELECT`) should toggle so a
/// single click does not toggle twice.
pub fn tray_action(event: u32) -> Option<TrayEvent> {
    match event {
        NIN_SELECT | NIN_KEYSELECT => Some(TrayEvent::Toggle),
        WM_CONTEXTMENU => Some(TrayEvent::ContextMenu),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    ToggleOverlay,
    ReloadSettings,
    OpenSettings,
    OpenLog,
    ToggleStartup,
    Quit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuItem {
    pub id: u32,
    pub label: String,
    pub checked: bool,
    pub separator: bool,
}

impl MenuItem {
    fn entry(id: u32, label: &str, checked: bool) -> Self {
        Self {
            id,
            label: label.to_string(),
            checked,
            separator: false,
        }
    }

    fn sep() -> Self {
        Self {
            id: 0,
            label: String::new(),
            checked: false,
            separator: true,
        }
    }
}

/// The tray context menu contents for the current overlay and startup state.
pub fn menu_items(overlay_visible: bool, startup_installed: bool) -> Vec<MenuItem> {
    let toggle_label = if overlay_visible {
        "Hide overlay"
    } else {
        "Show overlay"
    };
    vec![
        MenuItem::entry(ID_TOGGLE, toggle_label, false),
        MenuItem::entry(ID_RELOAD, "Reload settings", false),
        MenuItem::sep(),
        MenuItem::entry(ID_OPEN_SETTINGS, "Open settings file", false),
        MenuItem::entry(ID_OPEN_LOG, "Open log file", false),
        MenuItem::sep(),
        MenuItem::entry(ID_STARTUP, "Start at login", startup_installed),
        MenuItem::sep(),
        MenuItem::entry(ID_QUIT, "Quit", false),
    ]
}

pub fn menu_action(id: u32) -> Option<MenuAction> {
    match id {
        ID_TOGGLE => Some(MenuAction::ToggleOverlay),
        ID_RELOAD => Some(MenuAction::ReloadSettings),
        ID_OPEN_SETTINGS => Some(MenuAction::OpenSettings),
        ID_OPEN_LOG => Some(MenuAction::OpenLog),
        ID_STARTUP => Some(MenuAction::ToggleStartup),
        ID_QUIT => Some(MenuAction::Quit),
        _ => None,
    }
}

/// Tooltip shown when hovering over the tray icon.
pub fn tooltip_text(media: Option<&crate::display::MediaInfo>) -> String {
    const PREFIX: &str = "DeltaTune \u{2014} ";
    let Some(media) = media else {
        return format!("{PREFIX}nothing playing");
    };
    let artist = media.artist.trim();
    let title = media.title.trim();
    match (artist.is_empty(), title.is_empty()) {
        (false, false) => format!("{PREFIX}{artist} \u{2013} {title}"),
        (false, true) => format!("{PREFIX}{artist}"),
        (true, false) => format!("{PREFIX}{title}"),
        (true, true) => format!("{PREFIX}nothing playing"),
    }
}

/// Encode a tooltip into the fixed `szTip` buffer (at most 127 UTF-16 units
/// plus NUL), truncating on a code point boundary with an ellipsis.
pub fn to_tip_buffer(text: &str) -> [u16; TIP_UNITS] {
    let mut buf = [0u16; TIP_UNITS];
    let units: Vec<u16> = text.encode_utf16().collect();
    let max_units = TIP_UNITS - 1;
    if units.len() <= max_units {
        buf[..units.len()].copy_from_slice(&units);
        return buf;
    }
    // Leave one unit for the ellipsis and avoid cutting a surrogate pair.
    let mut len = max_units - 1;
    if (0xD800..0xDC00).contains(&units[len - 1]) {
        len -= 1;
    }
    buf[..len].copy_from_slice(&units[..len]);
    buf[len] = 0x2026; // horizontal ellipsis
    buf
}

pub struct Tray {
    nid: NOTIFYICONDATAW,
    icon: HICON,
    tooltip: String,
    added: bool,
}

impl Tray {
    pub fn add(host: HWND, icon: HICON, tooltip: &str) -> Result<Self, String> {
        let nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: host,
            uID: TRAY_UID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: WM_APP_TRAY,
            hIcon: icon,
            szTip: to_tip_buffer(tooltip),
            ..Default::default()
        };
        if !unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool() {
            unsafe {
                let _ = DestroyIcon(icon);
            }
            return Err("Shell_NotifyIconW(NIM_ADD) failed".into());
        }
        set_notify_version(&nid);
        Ok(Self {
            nid,
            icon,
            tooltip: tooltip.to_string(),
            added: true,
        })
    }

    pub fn set_tooltip(&mut self, text: &str) {
        if self.tooltip == text {
            return;
        }
        let mut nid = self.nid;
        nid.uFlags = NIF_TIP | NIF_SHOWTIP;
        nid.szTip = to_tip_buffer(text);
        if self.added {
            let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
        }
        self.nid.szTip = nid.szTip;
        self.tooltip = text.to_string();
    }

    pub fn remove(&mut self) {
        if self.added {
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &self.nid) };
            self.added = false;
        }
    }

    /// Re-add the icon after Explorer has restarted and broadcast TaskbarCreated.
    pub fn readd(&mut self) -> Result<(), String> {
        self.added = false;
        let nid = NOTIFYICONDATAW {
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            ..self.nid
        };
        if !unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool() {
            return Err("Shell_NotifyIconW(NIM_ADD) failed".into());
        }
        set_notify_version(&nid);
        self.added = true;
        Ok(())
    }
}

/// Remove the tray icon from `Shell_NotifyIconW` without needing the `Tray`
/// handle (used for synchronous cleanup during `WM_ENDSESSION`).
pub fn delete_icon_for(host: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: host,
        uID: TRAY_UID,
        ..Default::default()
    };
    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
}

fn set_notify_version(nid: &NOTIFYICONDATAW) {
    let mut version = *nid;
    version.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    let _ = unsafe { Shell_NotifyIconW(NIM_SETVERSION, &version) };
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove();
        if !self.icon.0.is_null() {
            let _ = unsafe { DestroyIcon(self.icon) };
        }
    }
}

/// Build a popup menu from the menu model, show it at the anchor position and
/// return the chosen action.
pub fn show_menu(
    host: HWND,
    x: i32,
    y: i32,
    overlay_visible: bool,
    startup_installed: bool,
) -> Option<MenuAction> {
    let items = menu_items(overlay_visible, startup_installed);
    let menu = unsafe { CreatePopupMenu() }.ok()?;
    for item in &items {
        let result = if item.separator {
            unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) }
        } else {
            let label: Vec<u16> = item
                .label
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let mut flags = MF_STRING;
            if item.checked {
                flags |= MF_CHECKED;
            }
            unsafe { AppendMenuW(menu, flags, item.id as usize, PCWSTR(label.as_ptr())) }
        };
        if let Err(e) = result {
            eprintln!("deltatune: failed to add tray menu item: {e}");
        }
    }
    unsafe {
        let (mut x, mut y) = (x, y);
        if x == -1 && y == -1 {
            let mut pt = windows::Win32::Foundation::POINT::default();
            if GetCursorPos(&mut pt).is_ok() {
                x = pt.x;
                y = pt.y;
            }
        }
        let _ = SetForegroundWindow(host);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            x,
            y,
            None,
            host,
            None,
        );
        let _ = PostMessageW(Some(host), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        menu_action((cmd.0 as u32) & 0xFFFF)
    }
}

/// Open a file with its default application, or its folder if it is missing.
pub fn open_path_or_folder(hwnd: HWND, path: &Path) -> Result<(), String> {
    if path.exists() {
        return shell_open(hwnd, path);
    }
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if !dir.exists() {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    shell_open(hwnd, dir)
}

fn shell_open(hwnd: HWND, path: &Path) -> Result<(), String> {
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let result = unsafe {
        ShellExecuteW(
            Some(hwnd),
            w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecuteW returns a value greater than 32 on success.
    let code = result.0 as isize;
    if code > 32 {
        Ok(())
    } else {
        Err(format!("ShellExecuteW failed (code {code})"))
    }
}

/// Create the tray icon at the system small-icon size.
pub fn create_icon() -> Result<HICON, String> {
    let size = unsafe {
        let cx = GetSystemMetrics(SM_CXSMICON);
        if cx > 0 {
            cx as u32
        } else {
            32
        }
    };
    let size = size.clamp(16, 64);
    create_icon_from_pixels(size, &icon_pixels(size))
}

fn create_icon_from_pixels(size: u32, pixels: &[u8]) -> Result<HICON, String> {
    if pixels.len() != (size as usize) * (size as usize) * 4 {
        return Err("icon pixel buffer has the wrong size".into());
    }
    unsafe {
        let hdc = CreateCompatibleDC(None);
        if hdc.0.is_null() {
            return Err("CreateCompatibleDC failed".into());
        }
        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        bmi.bmiHeader.biWidth = size as i32;
        bmi.bmiHeader.biHeight = -(size as i32);
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB.0;
        let mut bits: *mut c_void = null_mut();
        let color = match CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(bitmap) => bitmap,
            Err(e) => {
                let _ = DeleteDC(hdc);
                return Err(format!("CreateDIBSection failed: {e}"));
            }
        };
        if bits.is_null() {
            let _ = DeleteObject(HGDIOBJ(color.0));
            let _ = DeleteDC(hdc);
            return Err("CreateDIBSection returned no pixel buffer".into());
        }
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());

        let stride = (size as usize).div_ceil(16) * 2;
        let mask_bits = vec![0u8; stride * size as usize];
        let mask = CreateBitmap(
            size as i32,
            size as i32,
            1,
            1,
            Some(mask_bits.as_ptr() as *const c_void),
        );
        if mask.0.is_null() {
            let _ = DeleteObject(HGDIOBJ(color.0));
            let _ = DeleteDC(hdc);
            return Err("CreateBitmap failed".into());
        }
        let info = ICONINFO {
            fIcon: BOOL(1),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&info);
        let _ = DeleteObject(HGDIOBJ(mask.0));
        let _ = DeleteObject(HGDIOBJ(color.0));
        let _ = DeleteDC(hdc);
        icon.map_err(|e| format!("CreateIconIndirect failed: {e}"))
    }
}

/// Render a white eighth note with a dark outline into a premultiplied BGRA
/// buffer of `size` x `size` pixels.
fn icon_pixels(size: u32) -> Vec<u8> {
    const SS: u32 = 4;
    let size = size.max(1);
    let grid = size * SS;
    let mut fill = vec![false; (grid * grid) as usize];
    let inv = 1.0 / grid as f32;
    for gy in 0..grid {
        for gx in 0..grid {
            let x = (gx as f32 + 0.5) * inv;
            let y = (gy as f32 + 0.5) * inv;
            fill[(gy * grid + gx) as usize] = in_note_shape(x, y);
        }
    }

    // Dilate the shape to produce the dark outline behind it.
    let outline_px = (size as f32 / 26.0).max(1.0);
    let radius = (outline_px * SS as f32).round() as i32;
    let radius_sq = radius * radius;
    let mut outline = fill.clone();
    if radius > 0 {
        let grid_i = grid as i32;
        for gy in 0..grid_i {
            for gx in 0..grid_i {
                let idx = (gy as u32 * grid + gx as u32) as usize;
                if fill[idx] {
                    continue;
                }
                'search: for dy in -radius..=radius {
                    let ny = gy + dy;
                    if ny < 0 || ny >= grid_i {
                        continue;
                    }
                    for dx in -radius..=radius {
                        if dx * dx + dy * dy > radius_sq {
                            continue;
                        }
                        let nx = gx + dx;
                        if nx < 0 || nx >= grid_i {
                            continue;
                        }
                        if fill[(ny as u32 * grid + nx as u32) as usize] {
                            outline[idx] = true;
                            break 'search;
                        }
                    }
                }
            }
        }
    }

    let samples = SS * SS;
    let mut out = vec![0u8; (size as usize) * (size as usize) * 4];
    for py in 0..size {
        for px in 0..size {
            let mut fill_count = 0u32;
            let mut outline_count = 0u32;
            for sy in 0..SS {
                for sx in 0..SS {
                    let idx = ((py * SS + sy) * grid + (px * SS + sx)) as usize;
                    if fill[idx] {
                        fill_count += 1;
                    }
                    if outline[idx] {
                        outline_count += 1;
                    }
                }
            }
            let a_fill = fill_count * 255 / samples;
            let a_outline = outline_count * 255 / samples;
            if a_outline == 0 {
                continue;
            }
            // White fill composited over a near-black outline, both premultiplied.
            let out_alpha = a_fill + a_outline * (255 - a_fill) / 255;
            let outline_level = 16u32;
            let outline_premul = outline_level * a_outline / 255;
            let channel = (a_fill + outline_premul * (255 - a_fill) / 255).min(out_alpha);
            let idx = ((py * size + px) * 4) as usize;
            out[idx] = channel as u8;
            out[idx + 1] = channel as u8;
            out[idx + 2] = channel as u8;
            out[idx + 3] = out_alpha as u8;
        }
    }
    out
}

/// Whether the normalized point (x, y) lies inside the note silhouette.
fn in_note_shape(x: f32, y: f32) -> bool {
    // Tilted elliptical note head.
    let (cx, cy) = (0.37f32, 0.72f32);
    let angle = -20.0f32.to_radians();
    let (sin, cos) = angle.sin_cos();
    let dx = x - cx;
    let dy = y - cy;
    let u = (dx * cos + dy * sin) / 0.23;
    let v = (-dx * sin + dy * cos) / 0.16;
    if u * u + v * v <= 1.0 {
        return true;
    }
    // Stem.
    if (0.53..=0.63).contains(&x) && (0.10..=0.76).contains(&y) {
        return true;
    }
    // Flag: a thick quadratic Bezier stroke sweeping right from the stem top.
    near_quadratic_stroke(x, y, (0.58, 0.10), (0.90, 0.20), (0.72, 0.46), 0.055)
}

fn near_quadratic_stroke(
    x: f32,
    y: f32,
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    half_width: f32,
) -> bool {
    const SEGMENTS: u32 = 24;
    let point_at = |t: f32| -> (f32, f32) {
        let mt = 1.0 - t;
        (
            mt * mt * p0.0 + 2.0 * mt * t * p1.0 + t * t * p2.0,
            mt * mt * p0.1 + 2.0 * mt * t * p1.1 + t * t * p2.1,
        )
    };
    let limit = half_width * half_width;
    let mut prev = p0;
    for i in 1..=SEGMENTS {
        let t = i as f32 / SEGMENTS as f32;
        let cur = point_at(t);
        if dist_sq_to_segment(x, y, prev, cur) <= limit {
            return true;
        }
        prev = cur;
    }
    false
}

fn dist_sq_to_segment(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let abx = b.0 - a.0;
    let aby = b.1 - a.1;
    let len_sq = abx * abx + aby * aby;
    let t = if len_sq > 0.0 {
        (((px - a.0) * abx + (py - a.1) * aby) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let cx = a.0 + t * abx;
    let cy = a.1 + t * aby;
    let dx = px - cx;
    let dy = py - cy;
    dx * dx + dy * dy
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::MediaInfo;

    #[test]
    fn menu_items_reflect_visibility_and_startup() {
        for overlay_visible in [true, false] {
            for startup_installed in [true, false] {
                let items = menu_items(overlay_visible, startup_installed);
                let expected_labels: Vec<&str> = vec![
                    if overlay_visible {
                        "Hide overlay"
                    } else {
                        "Show overlay"
                    },
                    "Reload settings",
                    "",
                    "Open settings file",
                    "Open log file",
                    "",
                    "Start at login",
                    "",
                    "Quit",
                ];
                let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
                assert_eq!(labels, expected_labels);

                let separators: Vec<bool> = items.iter().map(|i| i.separator).collect();
                assert_eq!(
                    separators,
                    vec![false, false, true, false, false, true, false, true, false]
                );
                assert!(!items[0].checked);
                assert_eq!(items[6].label, "Start at login");
                assert_eq!(items[6].checked, startup_installed);
                for item in &items {
                    if item.separator {
                        assert_eq!(item.id, 0);
                    } else {
                        assert!(menu_action(item.id).is_some());
                    }
                }

                let actions: Vec<MenuAction> = items
                    .iter()
                    .filter(|i| !i.separator)
                    .map(|i| menu_action(i.id).unwrap())
                    .collect();
                assert_eq!(
                    actions,
                    vec![
                        MenuAction::ToggleOverlay,
                        MenuAction::ReloadSettings,
                        MenuAction::OpenSettings,
                        MenuAction::OpenLog,
                        MenuAction::ToggleStartup,
                        MenuAction::Quit,
                    ]
                );
            }
        }
        assert_eq!(menu_action(0), None);
        assert_eq!(menu_action(999), None);
    }

    #[test]
    fn tray_action_decodes_notifications() {
        use windows::Win32::UI::WindowsAndMessaging::{WM_LBUTTONUP, WM_MOUSEMOVE};
        assert_eq!(tray_action(WM_LBUTTONUP), None);
        assert_eq!(tray_action(NIN_SELECT), Some(TrayEvent::Toggle));
        assert_eq!(tray_action(NIN_KEYSELECT), Some(TrayEvent::Toggle));
        assert_eq!(tray_action(WM_CONTEXTMENU), Some(TrayEvent::ContextMenu));
        assert_eq!(tray_action(WM_MOUSEMOVE), None);
    }

    #[test]
    fn tooltip_text_formats_media() {
        assert_eq!(tooltip_text(None), "DeltaTune \u{2014} nothing playing");

        let media = MediaInfo {
            artist: "Artist".into(),
            title: "Song".into(),
            ..MediaInfo::default()
        };
        assert_eq!(
            tooltip_text(Some(&media)),
            "DeltaTune \u{2014} Artist \u{2013} Song"
        );

        let no_artist = MediaInfo {
            artist: String::new(),
            title: "Song".into(),
            ..MediaInfo::default()
        };
        assert_eq!(tooltip_text(Some(&no_artist)), "DeltaTune \u{2014} Song");

        let no_title = MediaInfo {
            artist: "Artist".into(),
            title: String::new(),
            ..MediaInfo::default()
        };
        assert_eq!(tooltip_text(Some(&no_title)), "DeltaTune \u{2014} Artist");

        let empty = MediaInfo::default();
        assert_eq!(
            tooltip_text(Some(&empty)),
            "DeltaTune \u{2014} nothing playing"
        );
    }

    fn tip_string(buf: &[u16; 128]) -> String {
        let len = buf.iter().position(|&u| u == 0).unwrap();
        assert!(len <= 127, "buffer must be NUL-terminated within bounds");
        assert!(buf[len..].iter().all(|&u| u == 0));
        String::from_utf16(&buf[..len]).unwrap()
    }

    #[test]
    fn to_tip_buffer_handles_exact_and_long_text() {
        let short = to_tip_buffer("hello");
        assert_eq!(
            &short[..5],
            &[
                b'h' as u16,
                b'e' as u16,
                b'l' as u16,
                b'l' as u16,
                b'o' as u16
            ]
        );
        assert_eq!(short[5], 0);
        assert!(short[6..].iter().all(|&u| u == 0));

        let exact: String = "a".repeat(127);
        let buf = to_tip_buffer(&exact);
        assert_eq!(tip_string(&buf), exact);
        assert_eq!(buf[127], 0);

        let one_short: String = "b".repeat(126);
        let buf = to_tip_buffer(&one_short);
        assert_eq!(tip_string(&buf), one_short);

        let over: String = "c".repeat(128);
        let buf = to_tip_buffer(&over);
        let text = tip_string(&buf);
        assert_eq!(text, format!("{}\u{2026}", "c".repeat(126)));

        let long = "d".repeat(500);
        let buf = to_tip_buffer(&long);
        let text = tip_string(&buf);
        assert_eq!(text.chars().count(), 127);
        assert!(text.ends_with('\u{2026}'));
    }

    #[test]
    fn to_tip_buffer_does_not_split_surrogate_pairs() {
        // The emoji straddles the 126-unit cutoff (units 125 and 126).
        let straddling = format!("{}😀tail", "a".repeat(125));
        let buf = to_tip_buffer(&straddling);
        let text = tip_string(&buf);
        assert_eq!(text, format!("{}\u{2026}", "a".repeat(125)));
        assert!(!text.contains('\u{FFFD}'));

        // The emoji fits just before the cutoff and must be kept intact.
        let fitting = format!("{}😀{}", "a".repeat(120), "b".repeat(10));
        let buf = to_tip_buffer(&fitting);
        let text = tip_string(&buf);
        assert_eq!(text, format!("{}😀bbbb\u{2026}", "a".repeat(120)));
        assert_eq!(text.encode_utf16().count(), 127);
        assert!(String::from_utf16(&buf[..127]).is_ok());

        // Only emoji: every truncation point has to remain valid UTF-16.
        let emojis = "🎵".repeat(100);
        let buf = to_tip_buffer(&emojis);
        let text = tip_string(&buf);
        assert_eq!(text.encode_utf16().count(), 127);
        assert!(text.ends_with('\u{2026}'));
    }

    #[test]
    fn icon_pixels_are_premultiplied_and_transparent_at_corners() {
        let size = 32u32;
        let pixels = icon_pixels(size);
        assert_eq!(pixels.len(), (size * size * 4) as usize);

        let mut opaque = 0;
        let mut outlined = 0;
        for px in pixels.as_chunks::<4>().0 {
            let (b, g, r, a) = (px[0], px[1], px[2], px[3]);
            assert!(
                r <= a && g <= a && b <= a,
                "premultiplied invariant violated: {px:?}"
            );
            if a == 255 {
                opaque += 1;
            }
            if a > 0 && r < a && g < a && b < a {
                outlined += 1;
            }
        }
        assert!(opaque > 20, "expected opaque note pixels, got {opaque}");
        assert!(outlined > 0, "expected some dark outline pixels");

        for (x, y) in [(0, 0), (31, 0), (0, 31), (31, 31)] {
            let idx = ((y * size + x) * 4) as usize;
            assert_eq!(&pixels[idx..idx + 4], &[0, 0, 0, 0], "corner ({x},{y})");
        }
    }

    #[test]
    fn icon_pixels_other_sizes_have_expected_layout() {
        for size in [16u32, 24, 32, 48] {
            let pixels = icon_pixels(size);
            assert_eq!(pixels.len(), (size * size * 4) as usize);
            for px in pixels.as_chunks::<4>().0 {
                assert!(px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3]);
            }
            for (x, y) in [(0, 0), (size - 1, 0), (0, size - 1), (size - 1, size - 1)] {
                let idx = ((y * size + x) * 4) as usize;
                assert_eq!(px_a(&pixels, idx), 0, "corner ({x},{y}) at size {size}");
            }
        }
    }

    fn px_a(pixels: &[u8], idx: usize) -> u8 {
        pixels[idx + 3]
    }
}
