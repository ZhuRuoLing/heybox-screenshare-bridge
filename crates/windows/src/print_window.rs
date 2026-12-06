use std::arch::global_asm;
use std::ffi::CStr;
use std::mem::{size_of, transmute};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, TryLockError};
use std::time::{Duration, Instant};

use bridge_common::{CaptureStatus, FrameLayout, diagnostics_enabled};
use windows_sys::Win32::Foundation::{FARPROC, GetLastError, HWND, RECT, SetLastError};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HDC, SRCCOPY, StretchDIBits,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetWindowRect};
use windows_sys::w;

use crate::capture::bridge_poll_frame_with_layout;
use crate::user32::{trace_user32, write_stdout};
use crate::window::request_resize;

#[derive(Default)]
struct Frame {
    bytes: Vec<u8>,
    layout: FrameLayout,
    requested_size: (i32, i32),
    diagnostics: Option<FrameDiagnostics>,
}

struct FrameDiagnostics {
    since: Instant,
    previous: Vec<u8>,
    previous_layout: FrameLayout,
    fresh: usize,
    cached: usize,
    failed: usize,
}

const PW_CLIENTONLY: u32 = 1;
static TARGET: AtomicUsize = AtomicUsize::new(0);
static FRAME: Mutex<Frame> = Mutex::new(Frame {
    bytes: Vec::new(),
    layout: FrameLayout {
        width: 0,
        height: 0,
        stride: 0,
        bytes: 0,
    },
    requested_size: (0, 0),
    diagnostics: None,
});

global_asm!(
    ".section .drectve, \"yn\"",
    ".ascii \" -export:PrintWindow -export:IsWindowVisible -export:bridge_set_target\"",
    ".ascii \" -export:bridge_wine_available -export:bridge_open -export:bridge_close\"",
    ".ascii \" -export:bridge_start_capture -export:bridge_stop_capture -export:bridge_poll_frame\"",
    ".ascii \" -export:bridge_start_portal_capture -export:bridge_start_pipewire_capture -export:bridge_poll_frame_with_layout\"",
    ".text",
);

#[unsafe(no_mangle)]
pub extern "system" fn bridge_set_target(window: usize) -> i32 {
    let Ok(mut frame) = FRAME.lock() else {
        return 0;
    };
    if window != 0 {
        type WindowOwner = unsafe extern "system" fn(HWND, *mut u32) -> u32;
        let Some(symbol) = system_user32(c"GetWindowThreadProcessId") else {
            return 0;
        };
        let window_owner =
            unsafe { transmute::<unsafe extern "system" fn() -> isize, WindowOwner>(symbol) };
        let mut process = 0;
        if unsafe { window_owner(window as HWND, &mut process) } == 0
            || process != unsafe { GetCurrentProcessId() }
        {
            return 0;
        }
    }
    *frame = Frame::default();
    if window != 0 && diagnostics_enabled() {
        frame.diagnostics = Some(FrameDiagnostics {
            since: Instant::now(),
            previous: Vec::new(),
            previous_layout: FrameLayout::default(),
            fresh: 0,
            cached: 0,
            failed: 0,
        });
    }
    TARGET.store(window, Ordering::Release);
    1
}

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub unsafe extern "system" fn IsWindowVisible(window: HWND) -> i32 {
    type SystemIsWindowVisible = unsafe extern "system" fn(HWND) -> i32;

    let last_error = unsafe { GetLastError() };
    trace_user32(b"[bridge] USER32!IsWindowVisible\r\n");
    if is_target(window) {
        return unsafe { finish(last_error, 1) };
    }
    let Some(symbol) = system_user32(c"IsWindowVisible") else {
        return unsafe { finish(last_error, 0) };
    };
    let system_is_visible = unsafe { transmute::<unsafe extern "system" fn() -> isize, SystemIsWindowVisible>(symbol) };
    unsafe {
        SetLastError(last_error);
        system_is_visible(window)
    }
}

#[unsafe(no_mangle)]
#[allow(non_snake_case)]
pub unsafe extern "system" fn PrintWindow(window: HWND, dc: HDC, flags: u32) -> i32 {
    type SystemPrintWindow = unsafe extern "system" fn(HWND, HDC, u32) -> i32;

    let last_error = unsafe { GetLastError() };
    trace_user32(b"[bridge] USER32!PrintWindow\r\n");
    if is_target(window) {
        match FRAME.try_lock() {
            Ok(mut frame) if is_target(window) => {
                let result = i32::from(unsafe { frame.draw(window, dc, flags) });
                return unsafe { finish(last_error, result) };
            }
            Ok(_) => {}
            Err(TryLockError::WouldBlock | TryLockError::Poisoned(_)) => {
                return unsafe { finish(last_error, 0) };
            }
        }
    }

    unsafe {
        let Some(symbol) = system_user32(c"PrintWindow") else {
            return finish(last_error, 0);
        };
        let system_print_window =
            transmute::<unsafe extern "system" fn() -> isize, SystemPrintWindow>(symbol);
        SetLastError(last_error);
        system_print_window(window, dc, flags)
    }
}

fn system_user32(name: &CStr) -> FARPROC {
    unsafe {
        let module = GetModuleHandleW(w!("user32.dll"));
        if module.is_null() {
            return None;
        }
        GetProcAddress(module, name.as_ptr().cast())
    }
}

fn is_target(window: HWND) -> bool {
    !window.is_null() && TARGET.load(Ordering::Acquire) == window as usize
}

unsafe fn finish(last_error: u32, result: i32) -> i32 {
    unsafe { SetLastError(last_error) };
    result
}

impl Frame {
    fn poll(&mut self) -> Option<bool> {
        let mut layout = FrameLayout::default();
        let mut status = self.read(&mut layout);
        if status == CaptureStatus::BufferTooSmall as i32 {
            let size = layout.bytes as usize;
            if size <= self.bytes.len()
                || !valid_layout(layout)
                || self.bytes.try_reserve(size - self.bytes.len()).is_err()
            {
                self.layout = FrameLayout::default();
                return None;
            }
            self.bytes.resize(size, 0);
            status = self.read(&mut layout);
        }
        match status {
            status
                if status == CaptureStatus::Ok as i32
                    && valid_layout(layout)
                    && layout.bytes as usize <= self.bytes.len() =>
            {
                self.layout = layout;
                Some(true)
            }
            status if status == CaptureStatus::NoFrame as i32 && self.layout.bytes != 0 => Some(false),
            _ => {
                self.layout = FrameLayout::default();
                None
            }
        }
    }

    fn read(&mut self, layout: &mut FrameLayout) -> i32 {
        unsafe {
            bridge_poll_frame_with_layout(self.bytes.as_mut_ptr(), self.bytes.len() as u32, layout)
        }
    }

    unsafe fn draw(&mut self, window: HWND, dc: HDC, flags: u32) -> bool {
        let outcome = unsafe { self.draw_frame(window, dc, flags) };
        if let Some(diagnostics) = self.diagnostics.as_mut() {
            diagnostics.record(window, outcome, self.layout, &self.bytes);
        }
        outcome.is_some()
    }

    unsafe fn draw_frame(&mut self, window: HWND, dc: HDC, flags: u32) -> Option<bool> {
        if dc.is_null() {
            return None;
        }
        let fresh = self.poll()?;
        let source_width = self.layout.width as i32;
        let source_height = self.layout.height as i32;
        let mut bounds = RECT::default();
        if unsafe { GetClientRect(window, &mut bounds) } == 0 {
            return None;
        }
        let client_size = (bounds.right - bounds.left, bounds.bottom - bounds.top);
        let source_size = (source_width, source_height);
        if self.requested_size != source_size
            && ((self.requested_size == (0, 0) && client_size == source_size) || request_resize(window, self.layout))
        {
            self.requested_size = source_size;
        }
        if client_size != source_size {
            return None;
        }
        if flags & PW_CLIENTONLY == 0 && unsafe { GetWindowRect(window, &mut bounds) } == 0 {
            return None;
        }
        let width = bounds.right.saturating_sub(bounds.left);
        let height = bounds.bottom.saturating_sub(bounds.top);
        if width <= 0 || height <= 0 {
            return None;
        }
        let bitmap = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: source_width,
                biHeight: -source_height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: self.layout.bytes,
                ..Default::default()
            },
            ..Default::default()
        };
        let drawn = unsafe {
            StretchDIBits(
                dc,
                0,
                0,
                width,
                height,
                0,
                0,
                source_width,
                source_height,
                self.bytes.as_ptr().cast(),
                &bitmap,
                DIB_RGB_COLORS,
                SRCCOPY,
            ) > 0
        };
        drawn.then_some(fresh)
    }
}

impl FrameDiagnostics {
    fn record(&mut self, window: HWND, outcome: Option<bool>, layout: FrameLayout, bytes: &[u8]) {
        match outcome {
            Some(true) => self.fresh += 1,
            Some(false) => self.cached += 1,
            None => self.failed += 1,
        }
        let now = Instant::now();
        let elapsed = now.duration_since(self.since);
        if elapsed < Duration::from_secs(1) {
            return;
        }
        let comparison = if outcome.is_some() {
            let sample = &bytes[..layout.bytes as usize];
            let comparison = if self.previous.is_empty() {
                "baseline"
            } else if self.previous_layout != layout || self.previous != sample {
                "changed"
            } else {
                "same"
            };
            if comparison != "same" {
                self.previous.clear();
                if self.previous.try_reserve(sample.len()).is_ok() {
                    self.previous.extend_from_slice(sample);
                    self.previous_layout = layout;
                }
            }
            comparison
        } else {
            "no-successful-sample"
        };
        let line = format!(
            "[bridge] Frame stats hwnd={:#x} interval_ms={} fresh={} cached={} failed={} sample={} layout={}x{}\r\n",
            window as usize, elapsed.as_millis(), self.fresh, self.cached, self.failed, comparison, layout.width, layout.height,
        );
        write_stdout(line.as_bytes());
        self.since = now;
        self.fresh = 0;
        self.cached = 0;
        self.failed = 0;
    }
}

fn valid_layout(layout: FrameLayout) -> bool {
    (1..=i32::MAX as u32).contains(&layout.width)
        && (1..=i32::MAX as u32).contains(&layout.height)
        && layout.width.checked_mul(4) == Some(layout.stride)
        && layout.height.checked_mul(layout.stride) == Some(layout.bytes)
}
