use std::io::Error;
use std::iter::once;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CreateWindowExW, DestroyWindow, DispatchMessageW, IsWindow, IsWindowVisible,
    MSG, PM_REMOVE, PeekMessageW, TranslateMessage, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

pub(super) struct TestWindow(HWND);

impl TestWindow {
    pub(super) fn show() -> Result<Self, String> {
        let class: Vec<u16> = "STATIC".encode_utf16().chain(once(0)).collect();
        let title: Vec<u16> = "Heybox Bridge - revoke from GNOME, not this window"
            .encode_utf16()
            .chain(once(0))
            .collect();
        let handle = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                410,
                140,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if handle.is_null() {
            return Err(format!("create test window: {}", Error::last_os_error()));
        }
        let window = Self(handle);
        if unsafe { IsWindowVisible(handle) } == 0 {
            return Err("test window is not visible".into());
        }
        Ok(window)
    }

    pub(super) fn pump_messages(&self) -> Result<(), String> {
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&mut message, self.0, 0, 0, PM_REMOVE) } != 0 {
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if unsafe { IsWindow(self.0) } == 0 {
            return Err("test HWND was closed manually; revoke the Portal share instead".into());
        }
        Ok(())
    }

    pub(super) fn destroy(mut self) -> Result<(), String> {
        if unsafe { DestroyWindow(self.0) } == 0 {
            return Err(format!("destroy test window: {}", Error::last_os_error()));
        }
        let handle = self.0;
        self.0 = null_mut();
        if unsafe { IsWindow(handle) } != 0 {
            return Err("test HWND was still valid after DestroyWindow".into());
        }
        Ok(())
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        if !self.0.is_null() && unsafe { IsWindow(self.0) } != 0 {
            unsafe { DestroyWindow(self.0) };
        }
    }
}
