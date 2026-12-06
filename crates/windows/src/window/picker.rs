use std::arch::global_asm;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::thread::Builder;

use bridge_common::{CaptureStatus, FrameLayout, prepare_cancelled};
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, MSG, PostMessageW, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOZORDER, SetTimer, SetWindowPos, TranslateMessage, UnregisterClassW, WM_APP,
    WM_CLOSE, WM_TIMER,
};
use windows_sys::w;

use super::{RESIZE_REQUEST, TITLE, create_window, register_class, resize_window, wait_for_layout, window_dimensions};
use crate::capture::{bridge_start_portal_capture, bridge_stop_capture, capture_state, start_cancellable_portal_capture};
use crate::print_window::bridge_set_target;

const CLASS: *const u16 = w!("HeyboxScreensharePicker");
const WATCH_TIMER: usize = 1;
const CLOSE_REQUEST: u32 = WM_APP + 1;
const FAILURE: i32 = CaptureStatus::PipelineError as i32;
static WINDOW: AtomicUsize = AtomicUsize::new(0);
static START: Mutex<()> = Mutex::new(());
static PREPARE: Mutex<()> = Mutex::new(());
static COMMANDS: OnceLock<Sender<Command>> = OnceLock::new();

enum Command {
    Activate {
        hwnd: usize,
        layout: FrameLayout,
        reply: Sender<Result<u64, i32>>,
    },
    Release {
        token: u64,
        reply: Sender<i32>,
    },
}

#[repr(C)]
pub struct Prepared {
    width: u32,
    height: u32,
    token: u64,
}

global_asm!(
    ".section .drectve, \"yn\"",
    ".ascii \" -export:bridge_picker_init -export:bridge_picker_hwnd -export:bridge_picker_prepare -export:bridge_picker_release\"",
    ".ascii \" -export:bridge_picker_prepare_cancellable\"",
    ".text",
);

#[unsafe(no_mangle)]
pub extern "system" fn bridge_picker_init() -> i32 {
    let Ok(_start) = START.lock() else {
        return FAILURE;
    };
    if COMMANDS.get().is_some() {
        return if bridge_picker_hwnd() != 0 {
            CaptureStatus::Ok as i32
        } else {
            FAILURE
        };
    }
    let (commands, inbox) = channel();
    let (ready, result) = channel();
    if Builder::new()
        .name("heybox-picker".into())
        .spawn(move || run(inbox, ready))
        .is_err()
    {
        return FAILURE;
    }
    match result.recv() {
        Ok(Ok(())) if COMMANDS.set(commands).is_ok() => CaptureStatus::Ok as i32,
        _ => FAILURE,
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn bridge_picker_hwnd() -> usize {
    WINDOW.load(Ordering::Acquire)
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn bridge_picker_prepare(hwnd: usize, output: *mut Prepared) -> i32 {
    prepare(hwnd, output, None)
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn bridge_picker_prepare_cancellable(
    hwnd: usize,
    output: *mut Prepared,
    prepare_state: *const AtomicU32,
) -> i32 {
    let Some(prepare_state) = (unsafe { prepare_state.as_ref() }) else {
        return CaptureStatus::InvalidBuffer as i32;
    };
    prepare(hwnd, output, Some(prepare_state))
}

fn prepare(hwnd: usize, output: *mut Prepared, prepare_state: Option<&AtomicU32>) -> i32 {
    if output.is_null() || hwnd == 0 {
        return CaptureStatus::InvalidBuffer as i32;
    }
    let Ok(_prepare) = PREPARE.try_lock() else {
        return CaptureStatus::AlreadyRunning as i32;
    };
    let Some(commands) = COMMANDS.get() else {
        return FAILURE;
    };
    if bridge_picker_hwnd() != hwnd || prepare_cancelled(prepare_state) {
        return CaptureStatus::Cancelled as i32;
    }
    let status = match prepare_state {
        Some(state) => start_cancellable_portal_capture(state),
        None => bridge_start_portal_capture(),
    };
    if status != CaptureStatus::Ok as i32 {
        return status;
    }
    let result = wait_for_layout(prepare_state).and_then(|layout| {
        let (reply, response) = channel();
        commands
            .send(Command::Activate {
                hwnd,
                layout,
                reply,
            })
            .map_err(|_| FAILURE)?;
        let token = response.recv().map_err(|_| FAILURE)??;
        Ok(Prepared {
            width: layout.width,
            height: layout.height,
            token,
        })
    });
    match result {
        Ok(prepared) => {
            unsafe { output.write(prepared) };
            CaptureStatus::Ok as i32
        }
        Err(status) => {
            bridge_stop_capture();
            if status == CaptureStatus::Stopped as i32 {
                CaptureStatus::Cancelled as i32
            } else {
                status
            }
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn bridge_picker_release(token: u64) -> i32 {
    let Some(commands) = COMMANDS.get() else {
        return CaptureStatus::Ok as i32;
    };
    let (reply, response) = channel();
    if commands.send(Command::Release { token, reply }).is_err() {
        return FAILURE;
    }
    response.recv().unwrap_or(FAILURE)
}

fn run(inbox: Receiver<Command>, ready: Sender<Result<(), i32>>) {
    let Ok(instance) = register_class(CLASS, Some(window_proc)) else {
        let _ = ready.send(Err(FAILURE));
        return;
    };
    if let Ok(window) = create_idle(instance) {
        let mut picker = Picker {
            window,
            instance,
            token: 0,
            sequence: 0,
        };
        if ready.send(Ok(())).is_ok() {
            picker.run(inbox);
        }
        picker.destroy();
    } else {
        let _ = ready.send(Err(FAILURE));
    }
    unsafe { UnregisterClassW(CLASS, instance) };
}

fn create_idle(instance: HINSTANCE) -> Result<HWND, i32> {
    let (width, height) = window_dimensions(FrameLayout {
        width: 480,
        height: 160,
        ..Default::default()
    })?;
    let window = create_window(instance, CLASS, TITLE, width, height);
    if window.is_null() {
        return Err(FAILURE);
    }
    if unsafe { SetTimer(window, WATCH_TIMER, 100, None) } == 0 {
        unsafe { DestroyWindow(window) };
        return Err(FAILURE);
    }
    WINDOW.store(window as usize, Ordering::Release);
    Ok(window)
}

struct Picker {
    window: HWND,
    instance: HINSTANCE,
    token: u64,
    sequence: u64,
}

impl Picker {
    fn run(&mut self, inbox: Receiver<Command>) {
        let mut message = MSG::default();
        while unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } > 0 {
            if message.hwnd == self.window
                && message.message == WM_TIMER
                && message.wParam == WATCH_TIMER
            {
                if self.token != 0 && !capture_alive() && self.reset().is_err() {
                    return;
                }
                while let Ok(command) = inbox.try_recv() {
                    match command {
                        Command::Activate {
                            hwnd,
                            layout,
                            reply,
                        } => {
                            let _ = reply.send(self.activate(hwnd, layout));
                        }
                        Command::Release { token, reply } => {
                            let status = if self.token != 0 && self.token == token {
                                self.reset()
                            } else {
                                Ok(())
                            };
                            let _ = reply.send(status.err().unwrap_or(CaptureStatus::Ok as i32));
                            if self.window.is_null() {
                                return;
                            }
                        }
                    }
                }
            } else if message.hwnd == self.window && message.message == CLOSE_REQUEST {
                if self.token != 0 && self.reset().is_err() {
                    return;
                }
            } else {
                unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        }
    }

    fn activate(&mut self, hwnd: usize, layout: FrameLayout) -> Result<u64, i32> {
        if self.window as usize != hwnd || !capture_alive() {
            return Err(CaptureStatus::Cancelled as i32);
        }
        let token = self.sequence.checked_add(1).ok_or(FAILURE)?;
        let (width, height) = window_dimensions(layout)?;
        let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
        if unsafe { SetWindowPos(self.window, null_mut(), 0, 0, width, height, flags) } == 0
            || bridge_set_target(hwnd) == 0
        {
            return Err(FAILURE);
        }
        self.sequence = token;
        self.token = token;
        Ok(token)
    }

    fn destroy(&mut self) -> i32 {
        WINDOW.store(0, Ordering::Release);
        if self.token != 0 {
            bridge_set_target(0);
        }
        if !self.window.is_null() {
            unsafe { DestroyWindow(self.window) };
            self.window = null_mut();
        }
        if self.token != 0 {
            self.token = 0;
            bridge_stop_capture()
        } else {
            CaptureStatus::Stopped as i32
        }
    }

    fn reset(&mut self) -> Result<(), i32> {
        let status = self.destroy();
        self.window = create_idle(self.instance)?;
        if status == CaptureStatus::Ok as i32 || status == CaptureStatus::Stopped as i32 {
            Ok(())
        } else {
            Err(status)
        }
    }
}

fn capture_alive() -> bool {
    let status = capture_state();
    status == CaptureStatus::Ok as i32 || status == CaptureStatus::NoFrame as i32
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_CLOSE => unsafe {
            PostMessageW(window, CLOSE_REQUEST, 0, 0);
        },
        RESIZE_REQUEST => return LRESULT::from(resize_window(window, wparam, lparam)),
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::print_window::IsWindowVisible as sdk_is_window_visible;
    use crate::window::request_resize;
    use std::mem::transmute;
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetWindowRect, IsWindow};

    #[test]
    fn picker_stays_hidden_and_keeps_its_hwnd_when_resized() {
        let instance = register_class(CLASS, Some(window_proc)).unwrap();
        let window = create_idle(instance).unwrap();
        let mut picker = Picker { window, instance, token: 0, sequence: 0 };
        assert_bounds(window, 480, 160);
        assert_eq!(unsafe { sdk_is_window_visible(window) }, 0);

        for (width, height) in [(854, 1752), (2190, 538), (32, 24), (1336, 778)] {
            let layout = FrameLayout { width, height, ..Default::default() };
            assert!(request_resize(window, layout));
            let mut message = MSG::default();
            assert!(unsafe { GetMessageW(&mut message, window, RESIZE_REQUEST, RESIZE_REQUEST) } > 0);
            assert_ne!(unsafe { DispatchMessageW(&message) }, 0);
            assert_bounds(window, width as i32, height as i32);
        }

        let other = create_window(instance, CLASS, TITLE, 80, 60);
        assert!(!other.is_null());
        assert_ne!(bridge_set_target(window as usize), 0);
        assert_ne!(unsafe { sdk_is_window_visible(window) }, 0);
        assert_bounds(window, 1336, 778);
        assert_eq!(unsafe { sdk_is_window_visible(other) }, 0);
        assert_ne!(unsafe { DestroyWindow(other) }, 0);
        assert_ne!(bridge_set_target(0), 0);
        assert_eq!(unsafe { sdk_is_window_visible(window) }, 0);

        picker.reset().unwrap();
        assert_eq!(unsafe { IsWindow(window) }, 0);
        assert_bounds(picker.window, 480, 160);
        picker.destroy();
        assert_ne!(unsafe { UnregisterClassW(CLASS, instance) }, 0);
    }

    fn assert_bounds(window: HWND, width: i32, height: i32) {
        assert_eq!(bridge_picker_hwnd(), window as usize);
        let user32 = unsafe { GetModuleHandleW(w!("user32.dll")) };
        let symbol = unsafe { GetProcAddress(user32, c"IsWindowVisible".as_ptr().cast()) }.unwrap();
        let is_window_visible = unsafe { transmute::<_, unsafe extern "system" fn(HWND) -> i32>(symbol) };
        assert_eq!(unsafe { is_window_visible(window) }, 0);
        let mut bounds = RECT::default();
        assert_ne!(unsafe { GetClientRect(window, &mut bounds) }, 0);
        assert_eq!((bounds.right, bounds.bottom), (width, height));
        assert_ne!(unsafe { GetWindowRect(window, &mut bounds) }, 0);
        assert_eq!((bounds.right - bounds.left, bounds.bottom - bounds.top), (width, height));
    }
}
