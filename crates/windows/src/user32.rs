use std::arch::{global_asm, naked_asm};
use std::env::var_os;
use std::ffi::CStr;
use std::process::abort;
use std::sync::OnceLock;
use std::{ptr::null_mut, slice::from_raw_parts};

use windows_sys::Win32::Foundation::{
    FARPROC, GetLastError, HMODULE, INVALID_HANDLE_VALUE, SetLastError,
};
use windows_sys::Win32::Storage::FileSystem::WriteFile;
use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE, STD_OUTPUT_HANDLE};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleHandleExW, GetProcAddress,
};

#[link(name = "user32")]
unsafe extern "system" {}

pub(crate) fn write_stdout(bytes: &[u8]) {
    write_log(STD_OUTPUT_HANDLE, bytes);
}

pub(crate) fn trace_user32(line: &[u8]) {
    static TRACE: OnceLock<bool> = OnceLock::new();
    if *TRACE.get_or_init(|| var_os("HEYBOX_BRIDGE_TRACE_USER32").is_some_and(|value| value == "1")) {
        write_stdout(line);
    }
}

fn write_log(handle: STD_HANDLE, bytes: &[u8]) {
    unsafe {
        let output = GetStdHandle(handle);
        if !output.is_null() && output != INVALID_HANDLE_VALUE {
            let mut written = 0;
            WriteFile(
                output,
                bytes.as_ptr(),
                bytes.len() as u32,
                &mut written,
                null_mut(),
            );
        }
    }
}

extern "system" fn log_and_resolve(
    name: *const u8,
    line: *const u8,
    line_len: usize,
    user32_address: *const u16,
) -> FARPROC {
    unsafe {
        let last_error = GetLastError();
        let mut module: HMODULE = null_mut();
        let found = GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            user32_address,
            &mut module,
        );
        trace_user32(from_raw_parts(line, line_len));
        if found != 0 {
            if let Some(target) = GetProcAddress(module, name) {
                SetLastError(last_error);
                return Some(target);
            }
        }
        let name = CStr::from_ptr(name.cast()).to_string_lossy();
        write_log(STD_ERROR_HANDLE, format!("[bridge] Could not resolve USER32!{name}\r\n").as_bytes());
        abort();
    }
}

global_asm!(
    ".text",
    ".seh_proc bridge_user32_dispatch",
    "bridge_user32_dispatch:",
    "sub rsp, 0x88",
    ".seh_stackalloc 0x88",
    ".seh_endprologue",
    "mov [rsp + 0x20], rcx",
    "mov [rsp + 0x28], rdx",
    "mov [rsp + 0x30], r8",
    "mov [rsp + 0x38], r9",
    "movaps [rsp + 0x40], xmm0",
    "movaps [rsp + 0x50], xmm1",
    "movaps [rsp + 0x60], xmm2",
    "movaps [rsp + 0x70], xmm3",
    "mov rcx, r10",
    "mov rdx, r11",
    "mov r8d, eax",
    "mov r9, [rip + __imp_GetProcessWindowStation]",
    "call {resolve}",
    "mov rcx, [rsp + 0x20]",
    "mov rdx, [rsp + 0x28]",
    "mov r8, [rsp + 0x30]",
    "mov r9, [rsp + 0x38]",
    "movaps xmm0, [rsp + 0x40]",
    "movaps xmm1, [rsp + 0x50]",
    "movaps xmm2, [rsp + 0x60]",
    "movaps xmm3, [rsp + 0x70]",
    "add rsp, 0x88",
    "rex64 jmp rax",
    ".seh_endproc",
    resolve = sym log_and_resolve,
);

macro_rules! user32_exports {
    ($($name:ident),+ $(,)?) => { $(
        global_asm!(
            ".section .drectve, \"yn\"",
            concat!(".ascii \" -export:", stringify!($name), "\""),
            ".text",
        );
        #[unsafe(naked)]
        #[unsafe(no_mangle)]
        #[allow(non_snake_case)]
        pub unsafe extern "system" fn $name() {
            naked_asm!(
                "lea r10, [rip + {name}]",
                "lea r11, [rip + {line}]",
                "mov eax, {len}",
                "jmp bridge_user32_dispatch",
                name = sym NAME,
                line = sym LINE,
                len = const LINE.len(),
            );
            static NAME: [u8; concat!(stringify!($name), "\0").len()] =
                *concat!(stringify!($name), "\0").as_bytes().first_chunk().unwrap();
            static LINE: [u8; concat!("[bridge] USER32!", stringify!($name), "\r\n").len()] =
                *concat!("[bridge] USER32!", stringify!($name), "\r\n").as_bytes().first_chunk().unwrap();
        }
    )+ };
}

#[rustfmt::skip]
user32_exports!(
    AttachThreadInput, BeginPaint, BringWindowToTop, CharUpperW, CloseDesktop, CloseWindow, CopyImage, CreateWindowExA,
    CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow, DispatchMessageW, DrawIconEx, EndPaint, EnumChildWindows,
    EnumDisplayDevicesW, EnumDisplayMonitors, EnumDisplaySettingsExW, EnumWindows, EqualRect, FillRect, FindWindowExW,
    FindWindowW, GetAncestor, GetClassInfoW, GetClassLongPtrW, GetClassNameW, GetClientRect, GetCursorInfo, GetDC,
    GetDesktopWindow, GetForegroundWindow, GetIconInfo, GetLastActivePopup, GetLayeredWindowAttributes, GetMessageA,
    GetMessageW, GetMonitorInfoA, GetMonitorInfoW, GetParent, GetSystemMetrics, GetThreadDesktop, GetUserObjectInformationW,
    GetWindow, GetWindowDC, GetWindowLongPtrW, GetWindowLongW, GetWindowPlacement, GetWindowRect, GetWindowRgn,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, InternalGetWindowText, IntersectRect, InvalidateRect,
    IsIconic, IsWindow, IsZoomed, KillTimer, LoadCursorW, LoadIconW, LogicalToPhysicalPoint, MessageBoxA,
    MessageBoxW, MonitorFromRect, MonitorFromWindow, MoveWindow, OpenDesktopW, OpenIcon, OpenInputDesktop, PeekMessageW,
    PostMessageW, PostQuitMessage, PostThreadMessageW, PrivateExtractIconsW, RegisterClassExW, RegisterClassW,
    RegisterDeviceNotificationW, ReleaseDC, SendMessageTimeoutW, SendMessageW, SetClassLongPtrW, SetForegroundWindow,
    SetLayeredWindowAttributes, SetThreadDesktop, SetTimer, SetWinEventHook, SetWindowDisplayAffinity, SetWindowLongPtrW,
    SetWindowPos, SetWindowRgn, SetWindowTextW, ShowWindow, SwitchToThisWindow, TranslateMessage, UnhookWinEvent,
    UnregisterClassW, UnregisterDeviceNotification, UpdateWindow, WindowFromPoint, wsprintfW,
);
