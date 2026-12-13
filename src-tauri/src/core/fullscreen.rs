//! Fullscreen detection for the active window (roadmap item 8).
//!
//! `active-win-pos-rs` reports the focused window's handle as the Debug
//! formatting of an `HWND` in `window_id` — a lowercase, unpadded hex
//! address (e.g. `HWND(0x7ff6e3a0b2c0)`); uppercase or zero-padded
//! variants are accepted too, since parsing goes through `from_str_radix`.
//! We parse that handle back and compare the window rectangle against the
//! monitor it sits on: a window that exactly covers its monitor counts as
//! fullscreen — exclusive fullscreen (games) and borderless-fullscreen
//! video both qualify, while a maximized window does not, because it
//! leaves the taskbar area uncovered.
//!
//! Known limitation: for UWP apps active-win-pos-rs keeps the
//! `ApplicationFrameHost.exe` handle in `window_id` even though it
//! swaps in the real app's name and path, so a fullscreen UWP video is
//! measured against the frame host's rectangle and usually does not
//! qualify. The audio signal still rescues such playback, and the
//! failure degrades safely.
//!
//! The OS-level calls stay outside the test seam, exactly like the idle
//! and audio calls: the pure handle parsing is unit-tested, and any
//! failure degrades to "not fullscreen" for one tick rather than failing
//! the sample.

use tracing::debug;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

/// Parses the HWND address out of active-win-pos-rs' `window_id` — the
/// Debug formatting of an `HWND` via a raw pointer: lowercase and
/// unpadded (`HWND(0x7ff6e3a0b2c0)`), the shape this crate actually
/// emits. Returns `None` for anything that is not that shape (including
/// a changed upstream format), so callers degrade to "not fullscreen"
/// instead of failing the tick.
pub(crate) fn parse_window_hwnd(window_id: &str) -> Option<isize> {
    let inner = window_id
        .strip_prefix("HWND(")?
        .strip_suffix(')')?
        .strip_prefix("0x")?;
    let address = usize::from_str_radix(inner, 16).ok()?;
    Some(address as isize)
}

/// True when the window with this handle exactly covers the monitor it
/// sits on (exclusive fullscreen, borderless-fullscreen video).
fn is_fullscreen_handle(hwnd: isize) -> bool {
    unsafe {
        let hwnd = HWND(hwnd as *mut core::ffi::c_void);
        let mut window_rect = RECT::default();
        if GetWindowRect(hwnd, &mut window_rect).is_err() {
            return false;
        }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            rcMonitor: RECT::default(),
            rcWork: RECT::default(),
            dwFlags: 0,
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return false;
        }
        window_rect == info.rcMonitor
    }
}

/// True when the window identified by active-win-pos-rs' `window_id`
/// currently covers its monitor exactly. Never fails the tick: an
/// unparseable handle or an unreadable window rectangle degrades to
/// `false` (the audio signal still applies).
pub fn is_active_window_fullscreen(window_id: &str) -> bool {
    match parse_window_hwnd(window_id) {
        Some(hwnd) => is_fullscreen_handle(hwnd),
        None => {
            debug!(
                "Could not parse a window handle from window_id {window_id:?}; assuming not fullscreen"
            );
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_window_hwnd;

    #[test]
    fn parses_the_debug_format_of_an_hwnd() {
        // The shape active-win-pos-rs 0.9.1 actually emits: windows 0.48's
        // `Debug for HWND` is debug_tuple over a raw pointer, i.e.
        // lowercase and unpadded.
        assert_eq!(
            parse_window_hwnd("HWND(0x7ff6e3a0b2c0)"),
            Some(0x7ff6e3a0b2c0)
        );
        // Uppercase and zero-padded variants are accepted as hardening
        // against a formatting change upstream.
        assert_eq!(
            parse_window_hwnd("HWND(0x00007FF6E3A0B2C0)"),
            Some(0x00007FF6E3A0B2C0)
        );
        assert_eq!(parse_window_hwnd("HWND(0xabc)"), Some(0xabc));
    }

    #[test]
    fn rejects_anything_that_is_not_that_format() {
        // A changed upstream format, garbage, or a bare hex string all
        // degrade to "not fullscreen" instead of being guessed at.
        assert_eq!(parse_window_hwnd(""), None);
        assert_eq!(parse_window_hwnd("HWND("), None);
        assert_eq!(parse_window_hwnd("HWND)"), None);
        assert_eq!(parse_window_hwnd("HWND(0x)"), None);
        assert_eq!(parse_window_hwnd("HWND(0xzz)"), None);
        assert_eq!(parse_window_hwnd("HWND(123)"), None);
        assert_eq!(parse_window_hwnd("not a handle"), None);
        assert_eq!(
            parse_window_hwnd("HWND(0x1000000000000000000)"),
            None,
            "an address that overflows usize must be rejected, not truncated"
        );
    }
}
