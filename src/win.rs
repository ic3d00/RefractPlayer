//! Win32 pieces: the child window mpv draws the picture into, rounded corners, and the check for a
//! game in front.
//!
//! Layers inside the RefractPlayer window, bottom to top:
//! 1. HyperGlass, a DirectComposition target made with `topmost = false` (behind child windows);
//! 2. the video child window (mpv's DirectX swap chain);
//! 3. egui, a DirectComposition target made with `topmost = true` (patched wgpu-hal), cleared to
//!    nothing, so controls float over the picture and the glass shows where nothing is painted.

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetStockObject, HBRUSH, BLACK_BRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, EnumChildWindows, GWL_EXSTYLE, GWL_STYLE, RegisterClassW, SetParent,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, SW_HIDE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, WINDOW_EX_STYLE, WINDOW_STYLE, WNDCLASSW, WS_CHILD,
    WS_CLIPSIBLINGS, WS_DISABLED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::w;

/// The child window the picture is drawn into. It is disabled, and so are mpv's own windows inside
/// it, so the mouse falls through to the RefractPlayer window and egui sees every click and move.
pub struct VideoWindow {
    pub hwnd: isize,
    shown: Option<RECT>,
}

extern "system" fn video_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: default handling for a window of our own class.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

impl VideoWindow {
    pub fn new(parent: isize) -> Option<Self> {
        Self::create(Some(parent))
    }

    /// A hidden, never-activated window to start mpv in before the main window exists (opening a
    /// file then overlaps with the GPU driver start-up of the interface); `adopt` moves it in.
    pub fn new_detached() -> Option<Self> {
        Self::create(None)
    }

    /// Make a detached video window a child of `parent`.
    pub fn adopt(&self, parent: isize) {
        let h = HWND(self.hwnd as *mut _);
        // SAFETY: restyling and re-parenting our own window into our own top-level window.
        unsafe {
            let _ = SetWindowLongPtrW(h, GWL_EXSTYLE, 0);
            let _ = SetWindowLongPtrW(h, GWL_STYLE, (WS_CHILD | WS_DISABLED | WS_CLIPSIBLINGS).0 as isize);
            let _ = SetParent(h, Some(HWND(parent as *mut _)));
            let _ = SetWindowPos(h, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED);
        }
    }

    fn create(parent: Option<isize>) -> Option<Self> {
        // SAFETY: registering a class and creating a window of our own (a child of our own
        // top-level window, or a hidden tool window that is adopted later).
        unsafe {
            let hinstance = GetModuleHandleW(None).ok()?;
            let class = WNDCLASSW {
                lpfnWndProc: Some(video_proc),
                hInstance: hinstance.into(),
                lpszClassName: w!("RefractVideo"),
                hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
                ..Default::default()
            };
            RegisterClassW(&class);
            let (ex, style): (WINDOW_EX_STYLE, WINDOW_STYLE) = match parent {
                Some(_) => (WINDOW_EX_STYLE(0), WS_CHILD | WS_DISABLED | WS_CLIPSIBLINGS),
                None => (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, WS_POPUP | WS_DISABLED),
            };
            let hwnd = CreateWindowExW(
                ex,
                w!("RefractVideo"),
                w!(""),
                style,
                0,
                0,
                16,
                16,
                parent.map(|p| HWND(p as *mut _)),
                None,
                Some(hinstance.into()),
                None,
            )
            .ok()?;
            Some(VideoWindow { hwnd: hwnd.0 as isize, shown: None })
        }
    }

    /// Show the picture in `r` (physical pixels, client coordinates), or hide it with `None`.
    pub fn place(&mut self, r: Option<RECT>) {
        if r.map(|r| (r.left, r.top, r.right, r.bottom)) == self.shown.map(|r| (r.left, r.top, r.right, r.bottom)) {
            return;
        }
        self.shown = r;
        let h = HWND(self.hwnd as *mut _);
        // SAFETY: moving and showing our own child window.
        unsafe {
            match r {
                Some(r) => {
                    let _ = SetWindowPos(
                        h,
                        None,
                        r.left,
                        r.top,
                        (r.right - r.left).max(1),
                        (r.bottom - r.top).max(1),
                        SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
                    );
                }
                None => {
                    let _ = ShowWindow(h, SW_HIDE);
                }
            }
        }
    }

    /// mpv makes its own window inside ours; keep it disabled so it never takes the mouse.
    pub fn disable_children(&self) {
        extern "system" fn each(h: HWND, _: LPARAM) -> windows::core::BOOL {
            // SAFETY: disabling a child window of our own video window.
            unsafe {
                let _ = EnableWindow(h, false);
            }
            true.into()
        }
        // SAFETY: enumerating the children of our own window with a callback that only disables them.
        unsafe {
            let _ = EnumChildWindows(Some(HWND(self.hwnd as *mut _)), Some(each), LPARAM(0));
        }
    }
}

/// Windows 11 rounded corners for the frameless window.
pub fn round_corners(hwnd: isize) {
    use windows::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
    let pref = DWMWCP_ROUND;
    // SAFETY: a correctly sized value for our own window.
    unsafe {
        let _ = DwmSetWindowAttribute(
            HWND(hwnd as *mut _),
            DWMWA_WINDOW_CORNER_PREFERENCE,
            std::ptr::from_ref(&pref).cast(),
            std::mem::size_of_val(&pref) as u32,
        );
    }
}

/// The window in front belongs to another program and covers its whole monitor (a game, full
/// screen or borderless).
pub fn game_in_front() -> bool {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
    use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId};
    // SAFETY: read-only queries about the foreground window with correctly sized buffers.
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        if pid == std::process::id() {
            return false;
        }
        let mut class = [0u16; 64];
        let n = GetClassNameW(fg, &mut class).max(0) as usize;
        let class = String::from_utf16_lossy(&class[..n]);
        if matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
            return false;
        }
        let mut r = RECT::default();
        if GetWindowRect(fg, &mut r).is_err() {
            return false;
        }
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() {
            return false;
        }
        let m = mi.rcMonitor;
        r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

/// Hide a window without touching focus (used when closing).
pub fn hide(hwnd: isize) {
    if hwnd != 0 {
        // SAFETY: hiding our own window.
        unsafe {
            let _ = ShowWindow(HWND(hwnd as *mut _), SW_HIDE);
        }
    }
}

/// Handle any messages waiting for this thread's windows, so a background thread that sends
/// them one (mpv closing its video output) is never stuck waiting.
pub fn pump_messages() {
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage};
    let mut msg = MSG::default();
    // SAFETY: the standard message loop on the current thread.
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// File names in Explorer's order: numbers by value, so "Episode 2" comes before "Episode 10".
pub fn compare_names(a: &std::ffi::OsStr, b: &std::ffi::OsStr) -> std::cmp::Ordering {
    use std::os::windows::ffi::OsStrExt;
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let (wa, wb) = (wide(a), wide(b));
    // SAFETY: both strings are null-terminated and outlive the call.
    let r = unsafe { windows::Win32::UI::Shell::StrCmpLogicalW(windows::core::PCWSTR(wa.as_ptr()), windows::core::PCWSTR(wb.as_ptr())) };
    r.cmp(&0).then_with(|| a.cmp(b))
}
