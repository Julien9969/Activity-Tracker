//! Fullscreen detection for the active window (roadmap item 8).
#[cfg(target_os = "windows")]
mod windows {
    use active_win_pos_rs::ActiveWindow;
    use tracing::debug;
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

    /// Parses the HWND address out of active-win-pos-rs' `window_id` debug
    /// representation. Invalid or changed formats fail closed.
    pub(crate) fn parse_window_hwnd(window_id: &str) -> Option<isize> {
        let inner = window_id
            .strip_prefix("HWND(")?
            .strip_suffix(')')?
            .strip_prefix("0x")?;
        let address = usize::from_str_radix(inner, 16).ok()?;
        Some(address as isize)
    }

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

    pub fn is_active_window_fullscreen(window: &ActiveWindow) -> bool {
        match parse_window_hwnd(&window.window_id) {
            Some(hwnd) => is_fullscreen_handle(hwnd),
            None => {
                debug!(
                    "Could not parse a window handle from window_id {:?}; assuming not fullscreen",
                    window.window_id
                );
                false
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub use windows::is_active_window_fullscreen;

#[cfg(all(test, target_os = "windows"))]
pub(crate) use windows::parse_window_hwnd;

#[cfg(target_os = "macos")]
mod macos {
    use active_win_pos_rs::{ActiveWindow, WindowPosition};
    use core_graphics::display::{CGDirectDisplayID, CGDisplayBounds, CGGetActiveDisplayList};
    use core_graphics::geometry::CGRect;
    use std::ptr;
    use tracing::warn;

    const BOUNDS_TOLERANCE: f64 = 1.0;

    fn matches_bounds(position: &WindowPosition, bounds: CGRect) -> bool {
        (position.x - bounds.origin.x).abs() <= BOUNDS_TOLERANCE
            && (position.y - bounds.origin.y).abs() <= BOUNDS_TOLERANCE
            && (position.width - bounds.size.width).abs() <= BOUNDS_TOLERANCE
            && (position.height - bounds.size.height).abs() <= BOUNDS_TOLERANCE
    }

    fn matches_display(window: &ActiveWindow, display: CGDirectDisplayID) -> bool {
        matches_bounds(&window.position, unsafe { CGDisplayBounds(display) })
    }

    pub fn is_active_window_fullscreen(window: &ActiveWindow) -> bool {
        let mut count = 0;
        let result = unsafe { CGGetActiveDisplayList(0, ptr::null_mut(), &mut count) };
        if result != 0 || count == 0 {
            warn!("Could not enumerate macOS displays for fullscreen detection: {result}");
            return false;
        }

        let capacity = count;
        let mut displays = vec![0; capacity as usize];
        let result = unsafe { CGGetActiveDisplayList(capacity, displays.as_mut_ptr(), &mut count) };
        if result != 0 {
            warn!("Could not read macOS displays for fullscreen detection: {result}");
            return false;
        }
        displays.truncate(count as usize);

        displays
            .into_iter()
            .any(|display| matches_display(window, display))
    }

    #[cfg(test)]
    mod tests {
        use super::matches_bounds;
        use active_win_pos_rs::WindowPosition;
        use core_graphics::geometry::{CGPoint, CGRect, CGSize};

        #[test]
        fn only_a_window_matching_the_entire_display_is_fullscreen() {
            let display = CGRect::new(&CGPoint::new(0.0, 0.0), &CGSize::new(1440.0, 900.0));
            assert!(matches_bounds(
                &WindowPosition::new(0.0, 0.0, 1440.0, 900.0),
                display
            ));
            assert!(!matches_bounds(
                &WindowPosition::new(0.0, 0.0, 1440.0, 860.0),
                display
            ));
        }
    }
}

#[cfg(target_os = "macos")]
pub use macos::is_active_window_fullscreen;

#[cfg(all(test, target_os = "windows"))]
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
