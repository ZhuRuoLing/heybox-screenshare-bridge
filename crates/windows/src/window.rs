use std::arch::global_asm;
use std::ptr::null_mut;
use std::sync::Mutex;
use std::sync::atomic::AtomicU32;
use std::thread::sleep;
use std::time::{Duration, Instant};

use bridge_common::{CaptureStatus, FrameLayout, diagnostics_enabled, prepare_cancelled};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{COLOR_WINDOW, GetSysColorBrush};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, IDC_ARROW,
    LoadCursorW, MSG, PostMessageW, PostQuitMessage, RegisterClassW, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOZORDER, SetTimer, SetWindowPos, TranslateMessage, UnregisterClassW, WM_APP, WM_CLOSE,
    WM_TIMER, WNDCLASSW, WNDPROC, WS_POPUP,
};
use windows_sys::w;

use crate::capture::{bridge_poll_frame_with_layout, bridge_stop_capture, capture_state};
use crate::print_window::bridge_set_target;
use crate::user32::write_stdout;

mod picker;

const CLASS: *const u16 = w!("HeyboxScreenshareBridge");
const TITLE: *const u16 = w!("Heybox Screenshare Bridge");
const WATCH_TIMER: usize = 1;
const RESIZE_REQUEST: u32 = WM_APP + 2;
static WINDOW_SESSION: Mutex<()> = Mutex::new(());

global_asm!(
    ".section .drectve, \"yn\"",
    ".ascii \" -export:bridge_run_window\"",
    ".text",
);

#[unsafe(no_mangle)]
/// Run the transfer window on a dedicated Win32 thread after capture starts.
pub extern "system" fn bridge_run_window() -> i32 {
    let Ok(_session) = WINDOW_SESSION.try_lock() else {
        return CaptureStatus::AlreadyRunning as i32;
    };
    let status = wait_for_layout(None).and_then(run_window);
    let cleanup = bridge_stop_capture();
    match status {
        Err(status) if status != CaptureStatus::Stopped as i32 => status,
        _ if cleanup != CaptureStatus::Stopped as i32 => cleanup,
        _ => CaptureStatus::Ok as i32,
    }
}

fn wait_for_layout(prepare_state: Option<&AtomicU32>) -> Result<FrameLayout, i32> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if prepare_cancelled(prepare_state) {
            return Err(CaptureStatus::Cancelled as i32);
        }
        let mut layout = FrameLayout::default();
        let status = unsafe { bridge_poll_frame_with_layout(null_mut(), 0, &mut layout) };
        if status == CaptureStatus::BufferTooSmall as i32 {
            return Ok(layout);
        }
        if status != CaptureStatus::NoFrame as i32 {
            return Err(status);
        }
        if Instant::now() >= deadline {
            return Err(CaptureStatus::PipelineError as i32);
        }
        sleep(Duration::from_millis(15));
    }
}

fn window_dimensions(layout: FrameLayout) -> Result<(i32, i32), i32> {
    let failure = CaptureStatus::PipelineError as i32;
    let width = i32::try_from(layout.width).map_err(|_| failure)?;
    let height = i32::try_from(layout.height).map_err(|_| failure)?;
    if width <= 0 || height <= 0 {
        return Err(failure);
    }
    Ok((width, height))
}

pub(crate) fn request_resize(window: HWND, layout: FrameLayout) -> bool {
    unsafe { PostMessageW(window, RESIZE_REQUEST, layout.width as WPARAM, layout.height as LPARAM) != 0 }
}

fn resize_window(window: HWND, width: WPARAM, height: LPARAM) -> bool {
    let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
        return false;
    };
    let layout = FrameLayout { width, height, ..Default::default() };
    let Ok((outer_width, outer_height)) = window_dimensions(layout) else {
        return false;
    };
    let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
    let resized = unsafe { SetWindowPos(window, null_mut(), 0, 0, outer_width, outer_height, flags) != 0 };
    if resized && diagnostics_enabled() {
        write_stdout(format!("[bridge] Transfer window resized to {width}x{height}\r\n").as_bytes());
    }
    resized
}

fn register_class(name: *const u16, proc: WNDPROC) -> Result<HINSTANCE, i32> {
    let instance = unsafe { GetModuleHandleW(null_mut()) };
    let class = WNDCLASSW {
        hInstance: instance,
        lpfnWndProc: proc,
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        hbrBackground: unsafe { GetSysColorBrush(COLOR_WINDOW) },
        lpszClassName: name,
        ..Default::default()
    };
    if unsafe { RegisterClassW(&class) } == 0 {
        return Err(CaptureStatus::PipelineError as i32);
    }
    Ok(instance)
}

fn create_window(
    instance: HINSTANCE,
    class: *const u16,
    title: *const u16,
    width: i32,
    height: i32,
) -> HWND {
    unsafe {
        CreateWindowExW(
            0,
            class,
            title,
            WS_POPUP,
            0,
            0,
            width,
            height,
            null_mut(),
            null_mut(),
            instance,
            null_mut(),
        )
    }
}

fn run_window(layout: FrameLayout) -> Result<(), i32> {
    let failure = CaptureStatus::PipelineError as i32;
    let (width, height) = window_dimensions(layout)?;
    let instance = register_class(CLASS, Some(window_proc))?;
    let window = create_window(instance, CLASS, TITLE, width, height);
    let result = if window.is_null() {
        Err(failure)
    } else {
        let result = watch_window(window);
        bridge_set_target(0);
        if unsafe { DestroyWindow(window) } == 0 {
            Err(failure)
        } else {
            result
        }
    };
    unsafe { UnregisterClassW(CLASS, instance) };
    result
}

fn watch_window(window: HWND) -> Result<(), i32> {
    let failure = CaptureStatus::PipelineError as i32;
    if bridge_set_target(window as usize) == 0
        || unsafe { SetTimer(window, WATCH_TIMER, 100, None) } == 0
    {
        return Err(failure);
    }
    if diagnostics_enabled() {
        write_stdout(b"[bridge] Hidden transfer HWND is ready; stop sharing from the Portal.\r\n");
    }
    let mut message = MSG::default();
    loop {
        match unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } {
            -1 => return Err(failure),
            0 => return Ok(()),
            _ => {}
        }
        if message.hwnd == window && message.message == WM_TIMER && message.wParam == WATCH_TIMER {
            let state = capture_state();
            if state == CaptureStatus::Stopped as i32 {
                return Ok(());
            }
            if state != CaptureStatus::Ok as i32 && state != CaptureStatus::NoFrame as i32 {
                return Err(state);
            }
        } else {
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_CLOSE {
        unsafe { PostQuitMessage(0) };
        return 0;
    }
    if message == RESIZE_REQUEST {
        return LRESULT::from(resize_window(window, wparam, lparam));
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}
