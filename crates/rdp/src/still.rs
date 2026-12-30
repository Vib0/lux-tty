//! A picture of the desktop as it is on the screen, for the time in which it is covered. It is only
//! ever kept in memory.

/// Red, green, blue and an opaque alpha for each pixel, rows from the top.
pub struct Still {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Takes a picture of what shows in `parent`, the window that a desktop was given. `None` when
/// there is nothing to see.
#[cfg(windows)]
pub fn still(parent: i64) -> Option<Still> {
    taking::still(parent)
}

#[cfg(not(windows))]
pub fn still(_: i64) -> Option<Still> {
    None
}

/// Windows has blue first, and leaves the fourth byte as it likes.
#[cfg_attr(not(windows), allow(dead_code))]
fn to_rgba(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
}

/// One colour all over is what comes of a window that does not give its picture away.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_blank(pixels: &[u8]) -> bool {
    let pixels = pixels.as_chunks::<4>().0;
    pixels.iter().all(|p| Some(p) == pixels.first())
}

/// Whether most of two pictures is the same. What lies over a desktop hides less than a quarter of
/// it, as a rule.
#[cfg_attr(not(windows), allow(dead_code))]
fn are_alike(one: &[u8], other: &[u8]) -> bool {
    let (one, other) = (one.as_chunks::<4>().0, other.as_chunks::<4>().0);
    let same = one.iter().zip(other).filter(|(a, b)| a[..3] == b[..3]);
    same.count() * 4 >= one.len() * 3
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod taking {
    use std::ffi::c_void;

    use windows::Win32::Foundation::{HWND, POINT, RECT};
    use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, ClientToScreen,
        CreateCompatibleDC, CreateDIBSection, DCX_CACHE, DIB_RGB_COLORS, DeleteDC, DeleteObject,
        GdiFlush, GetDC, GetDCEx, HDC, IntersectRect, ReleaseDC, SRCCOPY, SelectObject,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GA_ROOT, GW_CHILD, GW_HWNDPREV, GWL_EXSTYLE, GetAncestor, GetClientRect, GetSystemMetrics,
        GetWindow, GetWindowLongPtrW, GetWindowRect, IsWindowVisible, SM_CXVIRTUALSCREEN,
        SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WS_EX_TRANSPARENT,
    };

    use super::{Still, are_alike, is_blank, to_rgba};

    /// More pixels on a side than any screen has.
    const LARGEST: i32 = 16384;
    /// The order of windows can change while it is read, so reading it has an end.
    const MOST_WINDOWS: usize = 2000;

    pub fn still(parent: i64) -> Option<Still> {
        let place = HWND(parent as isize as *mut _);
        let mut room = RECT::default();
        let mut at = POINT::default();
        // SAFETY: plain calls, which fail for a window that is gone.
        unsafe {
            GetClientRect(place, &mut room).ok()?;
            if !IsWindowVisible(place).as_bool() || !ClientToScreen(place, &mut at).as_bool() {
                return None;
            }
        }
        let (width, height) = (room.right, room.bottom);
        // A desktop without a picture has a place of one pixel.
        if !(2..=LARGEST).contains(&width) || !(2..=LARGEST).contains(&height) {
            return None;
        }
        let on_screen = RECT {
            left: at.x,
            top: at.y,
            right: at.x + width,
            bottom: at.y + height,
        };
        // SAFETY: plain calls, as above. Without a flag for it, the windows inside are not left
        // out.
        let own = unsafe {
            let window = GetWindow(place, GW_CHILD).ok()?;
            let from = GetDCEx(Some(window), None, DCX_CACHE);
            copy(Some(window), from, POINT::default(), width, height)
        };
        let own = own.filter(|own| !is_blank(own));
        // The screen has what the user sees, but also what is drawn over the desktop, by Lux too.
        let screen = is_in_sight(place, &on_screen).then(|| {
            // SAFETY: a plain call. `copy` gives it back.
            let from = unsafe { GetDC(None) };
            copy(None, from, at, width, height)
        });
        let rgba = match (own, screen.flatten()) {
            (Some(own), Some(screen)) if !are_alike(&own, &screen) => screen,
            (Some(own), _) => own,
            (None, screen) => screen?,
        };
        Some(done(width, height, rgba))
    }

    fn done(width: i32, height: i32, mut rgba: Vec<u8>) -> Still {
        to_rgba(&mut rgba);
        Still {
            width: width as u32,
            height: height as u32,
            rgba,
        }
    }

    /// Whether all of `area` is on the screen, with nothing of another program over it.
    fn is_in_sight(place: HWND, area: &RECT) -> bool {
        // SAFETY: plain calls, also for windows that go meanwhile.
        unsafe {
            let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let right = left + GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let bottom = top + GetSystemMetrics(SM_CYVIRTUALSCREEN);
            if area.left < left || area.top < top || area.right > right || area.bottom > bottom {
                return false;
            }
            let mut window = GetAncestor(place, GA_ROOT);
            for _ in 0..MOST_WINDOWS {
                match GetWindow(window, GW_HWNDPREV) {
                    Ok(above) if !above.is_invalid() => window = above,
                    _ => return true,
                }
                if is_over(window, area) {
                    return false;
                }
            }
        }
        false
    }

    /// Whether a window hides some of `area`.
    fn is_over(window: HWND, area: &RECT) -> bool {
        let (mut its, mut both, mut cloaked) = (RECT::default(), RECT::default(), 0u32);
        // SAFETY: plain calls. What they write to outlives them and has the size they are told.
        unsafe {
            if !IsWindowVisible(window).as_bool()
                // Clicks go through it, as with the overlays of graphics drivers.
                || GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT.0 != 0
                || GetWindowRect(window, &mut its).is_err()
                || !IntersectRect(&mut both, &its, area).as_bool()
            {
                return false;
            }
            // Windows keeps some open that nobody sees, as those of another virtual desktop.
            let _ = DwmGetWindowAttribute(
                window,
                DWMWA_CLOAKED,
                (&raw mut cloaked).cast::<c_void>(),
                size_of::<u32>() as u32,
            );
        }
        cloaked == 0
    }

    /// The pixels at `at` of `from`, which is given back to `window` in any case.
    fn copy(
        window: Option<HWND>,
        from: HDC,
        at: POINT,
        width: i32,
        height: i32,
    ) -> Option<Vec<u8>> {
        if from.is_invalid() {
            return None;
        }
        let about = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // From the top.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        // SAFETY: everything made here is let go of here. `bits` has four bytes for each pixel for
        // as long as its bitmap is there, and nothing draws there after `GdiFlush`.
        unsafe {
            let to = CreateCompatibleDC(Some(from));
            let bitmap = CreateDIBSection(Some(from), &about, DIB_RGB_COLORS, &mut bits, None, 0);
            let mut pixels = None;
            if let Ok(bitmap) = bitmap {
                let before = SelectObject(to, bitmap.into());
                // The desktop's window is a layered one, which is left out without `CAPTUREBLT`.
                let how = SRCCOPY | CAPTUREBLT;
                let copied = BitBlt(to, 0, 0, width, height, Some(from), at.x, at.y, how);
                let _ = GdiFlush();
                if copied.is_ok() && !bits.is_null() {
                    let long = width as usize * height as usize * 4;
                    pixels = Some(std::slice::from_raw_parts(bits.cast::<u8>(), long).to_vec());
                }
                SelectObject(to, before);
                let _ = DeleteObject(bitmap.into());
            }
            let _ = DeleteDC(to);
            ReleaseDC(window, from);
            pixels
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn red_comes_first_and_nothing_shows_through() {
        let mut pixels = vec![1, 2, 3, 0, 4, 5, 6, 7];
        to_rgba(&mut pixels);
        assert_eq!(pixels, [3, 2, 1, 255, 6, 5, 4, 255]);
    }

    #[test]
    fn one_colour_is_no_picture() {
        assert!(is_blank(&[1, 2, 3, 0, 1, 2, 3, 0]));
        assert!(!is_blank(&[1, 2, 3, 0, 1, 2, 4, 0]));
    }

    #[test]
    fn a_quarter_may_be_hidden() {
        let own = [1; 16];
        let mut screen = own;
        screen[12..].fill(9);
        assert!(are_alike(&own, &screen));
        screen[8..].fill(9);
        assert!(!are_alike(&own, &screen));
    }
}
