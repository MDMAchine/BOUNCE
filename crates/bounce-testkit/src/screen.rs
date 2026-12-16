// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Real-screen capture of an app window and the blank-frame check every screenshot test uses.
//! A capture copies the actual screen pixels of the window rect (what the user sees); PrintWindow
//! cannot read a GPU-composited Flutter surface reliably.

use std::path::Path;

/// Top-down 24-bit RGB frame.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

#[derive(Debug, Clone, Copy)]
pub struct PixelStats {
    pub mean: f64,
    pub stddev: f64,
    /// Fraction of pixels with luminance >= 245 (near white).
    pub white_frac: f64,
    /// Fraction of pixels with luminance <= 10 (near black).
    pub black_frac: f64,
}

/// A frame is BLANK when it is (nearly) one flat level: almost no luminance variance, or almost all
/// near-white, or almost all near-black. A blank white or black frame must fail every screenshot test.
pub const MIN_STDDEV: f64 = 10.0;
pub const MAX_FLAT_FRAC: f64 = 0.97;

impl PixelStats {
    pub fn is_blank(&self) -> bool {
        self.stddev < MIN_STDDEV || self.white_frac > MAX_FLAT_FRAC || self.black_frac > MAX_FLAT_FRAC
    }
}

impl Frame {
    /// Stats over rows `skip_top..height` (skip the title bar, which follows the user's accent colour).
    pub fn stats(&self, skip_top: u32) -> PixelStats {
        let (w, h) = (self.width as usize, self.height as usize);
        let y0 = (skip_top as usize).min(h.saturating_sub(1));
        let (mut n, mut sum, mut sq, mut white, mut black) = (0f64, 0f64, 0f64, 0f64, 0f64);
        for y in y0..h {
            for p in self.rgb[y * w * 3..(y + 1) * w * 3].chunks_exact(3) {
                let l = 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
                n += 1.0;
                sum += l;
                sq += l * l;
                if l >= 245.0 {
                    white += 1.0;
                }
                if l <= 10.0 {
                    black += 1.0;
                }
            }
        }
        let n = n.max(1.0);
        let mean = sum / n;
        PixelStats { mean, stddev: (sq / n - mean * mean).max(0.0).sqrt(), white_frac: white / n, black_frac: black / n }
    }

    /// Writes a 24-bit BMP.
    pub fn write_bmp(&self, path: &Path) -> std::io::Result<()> {
        let (w, h) = (self.width as usize, self.height as usize);
        let stride = (w * 3 + 3) & !3;
        let size = 54 + stride * h;
        let mut f = Vec::with_capacity(size);
        f.extend_from_slice(b"BM");
        f.extend_from_slice(&(size as u32).to_le_bytes());
        f.extend_from_slice(&[0; 4]);
        f.extend_from_slice(&54u32.to_le_bytes());
        f.extend_from_slice(&40u32.to_le_bytes());
        f.extend_from_slice(&(w as i32).to_le_bytes());
        f.extend_from_slice(&(h as i32).to_le_bytes()); // positive = bottom-up rows
        f.extend_from_slice(&1u16.to_le_bytes());
        f.extend_from_slice(&24u16.to_le_bytes());
        f.extend_from_slice(&[0u8; 24]);
        for y in (0..h).rev() {
            let row = &self.rgb[y * w * 3..(y + 1) * w * 3];
            for p in row.chunks_exact(3) {
                f.extend_from_slice(&[p[2], p[1], p[0]]);
            }
            f.extend(std::iter::repeat(0u8).take(stride - w * 3));
        }
        std::fs::write(path, f)
    }
}

#[cfg(windows)]
mod sys {
    #[link(name = "user32")]
    extern "system" {
        pub fn EnumWindows(cb: unsafe extern "system" fn(isize, isize) -> i32, lp: isize) -> i32;
        pub fn GetWindowThreadProcessId(w: isize, pid: *mut u32) -> u32;
        pub fn IsWindowVisible(w: isize) -> i32;
        pub fn GetWindowTextW(w: isize, buf: *mut u16, n: i32) -> i32;
        pub fn GetWindowRect(w: isize, r: *mut [i32; 4]) -> i32;
        pub fn GetDC(w: isize) -> isize;
        pub fn ReleaseDC(w: isize, dc: isize) -> i32;
        pub fn SetForegroundWindow(w: isize) -> i32;
    }
    #[link(name = "dwmapi")]
    extern "system" {
        pub fn DwmGetWindowAttribute(w: isize, attr: u32, out: *mut [i32; 4], size: u32) -> i32;
    }
    #[link(name = "gdi32")]
    extern "system" {
        pub fn CreateCompatibleDC(dc: isize) -> isize;
        pub fn CreateCompatibleBitmap(dc: isize, w: i32, h: i32) -> isize;
        pub fn SelectObject(dc: isize, o: isize) -> isize;
        pub fn BitBlt(dst: isize, x: i32, y: i32, w: i32, h: i32, src: isize, sx: i32, sy: i32, rop: u32) -> i32;
        pub fn GetDIBits(dc: isize, bmp: isize, start: u32, lines: u32, bits: *mut u8, bi: *mut BitmapInfoHeader, usage: u32) -> i32;
        pub fn DeleteObject(o: isize) -> i32;
        pub fn DeleteDC(dc: isize) -> i32;
    }
    #[repr(C)]
    pub struct BitmapInfoHeader {
        pub size: u32,
        pub width: i32,
        pub height: i32,
        pub planes: u16,
        pub bit_count: u16,
        pub compression: u32,
        pub size_image: u32,
        pub xppm: i32,
        pub yppm: i32,
        pub clr_used: u32,
        pub clr_important: u32,
    }
}

#[cfg(windows)]
struct Find {
    pid: u32,
    title: Vec<u16>,
    found: isize,
}

#[cfg(windows)]
unsafe extern "system" fn find_cb(w: isize, lp: isize) -> i32 {
    let f = &mut *(lp as *mut Find);
    let mut pid = 0;
    sys::GetWindowThreadProcessId(w, &mut pid);
    if pid != f.pid || sys::IsWindowVisible(w) == 0 {
        return 1;
    }
    let mut t = [0u16; 128];
    let n = sys::GetWindowTextW(w, t.as_mut_ptr(), 128);
    if t[..n as usize] == f.title[..] {
        f.found = w;
        return 0;
    }
    1
}

/// The visible top-level window of `pid` titled exactly `title`.
#[cfg(windows)]
pub fn find_window(pid: u32, title: &str) -> Option<isize> {
    let mut f = Find { pid, title: title.encode_utf16().collect(), found: 0 };
    unsafe { sys::EnumWindows(find_cb, &mut f as *mut Find as isize) };
    (f.found != 0).then_some(f.found)
}

/// Brings `hwnd` to the front and copies its window rect from the real screen.
#[cfg(windows)]
pub fn capture_window(hwnd: isize) -> Frame {
    use sys::*;
    unsafe {
        SetForegroundWindow(hwnd);
        std::thread::sleep(std::time::Duration::from_millis(600));
        // The visible frame (DWMWA_EXTENDED_FRAME_BOUNDS) excludes the invisible resize borders, which
        // would otherwise capture a strip of whatever is behind the window.
        let mut r = [0i32; 4];
        if DwmGetWindowAttribute(hwnd, 9, &mut r, 16) != 0 {
            GetWindowRect(hwnd, &mut r);
        }
        let (w, h) = (r[2] - r[0], r[3] - r[1]);
        let sdc = GetDC(0);
        let mdc = CreateCompatibleDC(sdc);
        let bmp = CreateCompatibleBitmap(sdc, w, h);
        let old = SelectObject(mdc, bmp);
        BitBlt(mdc, 0, 0, w, h, sdc, r[0], r[1], 0x00CC_0020); // SRCCOPY
        // Negative height = top-down rows; 32-bit BGRX avoids row padding.
        let mut bi = BitmapInfoHeader { size: 40, width: w, height: -h, planes: 1, bit_count: 32, compression: 0, size_image: 0, xppm: 0, yppm: 0, clr_used: 0, clr_important: 0 };
        let mut px = vec![0u8; (w * h * 4) as usize];
        GetDIBits(mdc, bmp, 0, h as u32, px.as_mut_ptr(), &mut bi, 0);
        SelectObject(mdc, old);
        DeleteObject(bmp);
        DeleteDC(mdc);
        ReleaseDC(0, sdc);
        let rgb = px.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
        Frame { width: w as u32, height: h as u32, rgb }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(v: u8) -> Frame {
        Frame { width: 64, height: 64, rgb: vec![v; 64 * 64 * 3] }
    }

    #[test]
    fn blank_white_and_black_frames_fail_and_a_ui_frame_passes() {
        let white = flat(255).stats(0);
        let black = flat(0).stats(0);
        let grey = flat(30).stats(0);
        // Dark background with a light text-like band in the middle rows.
        let mut ui = flat(24);
        for y in 20..44 {
            for x in 4..60 {
                let i = (y * 64 + x) * 3;
                ui.rgb[i..i + 3].copy_from_slice(&[220, 220, 230]);
            }
        }
        let ui = ui.stats(0);
        println!("white {white:?}\nblack {black:?}\ngrey {grey:?}\nui {ui:?}");
        assert!(white.is_blank() && black.is_blank() && grey.is_blank());
        assert!(!ui.is_blank(), "a dark UI with light content must count as rendered: {ui:?}");
    }
}
