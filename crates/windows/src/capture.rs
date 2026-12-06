use core::ptr::null_mut;
use core::slice::from_raw_parts;
use std::sync::{Mutex, TryLockError};
use std::sync::atomic::AtomicU32;

use bridge_common::{
    CAPTURE_STATE, CaptureCall, CaptureStatus, FRAME_BYTES, FrameCall, FrameLayout, POLL_FRAME,
    POLL_FRAME_WITH_LAYOUT, PipeWireCall, PortalCall, START_CANCELLABLE_PORTAL_CAPTURE,
    START_CAPTURE, START_PIPEWIRE_CAPTURE, START_PORTAL_CAPTURE, STOP_CAPTURE,
};
use windows_sys::Win32::Foundation::{STATUS_INVALID_PARAMETER, STATUS_NOT_SUPPORTED};

use crate::print_window::bridge_set_target;
use crate::wine::{Unixlib, WineImports};

static UNIXLIB: Mutex<Option<Unixlib>> = Mutex::new(None);

/// Loads the matching bridge `.so` using a counted UTF-16 NT path.
///
/// # Safety
/// `path` must point to `length` readable UTF-16 code units. It must name a trusted
/// bridge `.so` with the same Unix call table ABI as this DLL.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn bridge_open(path: *const u16, length: u32) -> i32 {
    if path.is_null() || length == 0 || length > u32::from(u16::MAX) / 2 {
        return STATUS_INVALID_PARAMETER;
    }
    let path = unsafe { from_raw_parts(path, length as usize) };
    if path.contains(&0) {
        return STATUS_INVALID_PARAMETER;
    }
    let Ok(mut slot) = UNIXLIB.lock() else {
        return CaptureStatus::PipelineError as i32;
    };
    if slot.is_some() {
        return CaptureStatus::AlreadyRunning as i32;
    }
    let Some(imports) = WineImports::resolve() else {
        return STATUS_NOT_SUPPORTED;
    };
    match Unixlib::load(imports, path) {
        Ok(library) => {
            *slot = Some(library);
            CaptureStatus::Ok as i32
        }
        Err(status) => status,
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn bridge_start_capture() -> i32 {
    capture_control(START_CAPTURE)
}

/// Opens the desktop screen/window chooser. Call from a control thread, not drawing code.
#[unsafe(no_mangle)]
pub extern "system" fn bridge_start_portal_capture() -> i32 {
    capture_control(START_PORTAL_CAPTURE)
}

pub(crate) fn start_cancellable_portal_capture(prepare_state: &AtomicU32) -> i32 {
    control_with(|library| {
        let mut args = PortalCall {
            prepare_state,
            status: CaptureStatus::PipelineError as i32,
        };
        let status = unsafe { library.dispatch(START_CANCELLABLE_PORTAL_CAPTURE, &mut args) };
        if status == 0 { args.status } else { status }
    })
}

/// Polls for a new fixed-size color-bar frame without waiting for one.
///
/// # Safety
/// A non-null destination with enough capacity must point to at least
/// `FRAME_BYTES` initialized, writable bytes exclusively borrowed for this call.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn bridge_poll_frame(destination: *mut u8, capacity: u32) -> i32 {
    if destination.is_null() || (capacity as usize) < FRAME_BYTES {
        return CaptureStatus::InvalidBuffer as i32;
    }
    poll_with(|library| unsafe { library.call(POLL_FRAME, destination, capacity) })
}

/// Starts capture with an already authorized, same-process Unix PipeWire remote descriptor.
///
/// # Safety
/// A nonnegative `fd` must remain a live PipeWire remote descriptor for the duration of this call.
/// The caller must keep the Portal session open while capturing.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn bridge_start_pipewire_capture(fd: i32, node: u32) -> i32 {
    let Ok(slot) = UNIXLIB.lock() else {
        return CaptureStatus::PipelineError as i32;
    };
    let Some(library) = slot.as_ref() else {
        return CaptureStatus::Stopped as i32;
    };
    let mut args = PipeWireCall {
        fd,
        node,
        status: CaptureStatus::PipelineError as i32,
    };
    let status = unsafe { library.dispatch(START_PIPEWIRE_CAPTURE, &mut args) };
    if status == 0 { args.status } else { status }
}

/// Polls for a packed BGRx frame. `BufferTooSmall` reports the required layout without writing pixels.
///
/// # Safety
/// `layout` must be writable. Nonzero capacity must describe initialized, writable bytes.
/// Both outputs must be exclusively borrowed and must not overlap.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn bridge_poll_frame_with_layout(
    destination: *mut u8,
    capacity: u32,
    layout: *mut FrameLayout,
) -> i32 {
    if layout.is_null() || (capacity != 0 && destination.is_null()) {
        return CaptureStatus::InvalidBuffer as i32;
    }
    let mut args = FrameCall {
        capture: CaptureCall {
            destination,
            capacity,
            status: CaptureStatus::PipelineError as i32,
        },
        layout: FrameLayout::default(),
    };
    let status = poll_with(|library| {
        let status = unsafe { library.dispatch(POLL_FRAME_WITH_LAYOUT, &mut args) };
        if status == 0 {
            args.capture.status
        } else {
            status
        }
    });
    unsafe { layout.write(args.layout) };
    status
}

#[unsafe(no_mangle)]
pub extern "system" fn bridge_stop_capture() -> i32 {
    bridge_set_target(0);
    capture_control(STOP_CAPTURE)
}

#[unsafe(no_mangle)]
pub extern "system" fn bridge_close() -> i32 {
    bridge_set_target(0);
    let Ok(mut slot) = UNIXLIB.lock() else {
        return CaptureStatus::PipelineError as i32;
    };
    let Some(library) = slot.as_ref() else {
        return CaptureStatus::Stopped as i32;
    };
    let status = unsafe { library.call(STOP_CAPTURE, null_mut(), 0) };
    if status != CaptureStatus::Ok as i32 && status != CaptureStatus::Stopped as i32 {
        return status;
    }
    let status = library.unload();
    if status == 0 {
        *slot = None;
    }
    status
}

fn capture_control(code: u32) -> i32 {
    control_with(|library| unsafe { library.call(code, null_mut(), 0) })
}

fn control_with(control: impl FnOnce(&Unixlib) -> i32) -> i32 {
    let Ok(slot) = UNIXLIB.lock() else {
        return CaptureStatus::PipelineError as i32;
    };
    slot.as_ref().map_or(CaptureStatus::Stopped as i32, control)
}

fn poll_with(poll: impl FnOnce(&Unixlib) -> i32) -> i32 {
    let slot = match UNIXLIB.try_lock() {
        Ok(slot) => slot,
        Err(TryLockError::WouldBlock) => return CaptureStatus::NoFrame as i32,
        Err(TryLockError::Poisoned(_)) => return CaptureStatus::PipelineError as i32,
    };
    slot.as_ref().map_or(CaptureStatus::Stopped as i32, poll)
}

pub(crate) fn capture_state() -> i32 {
    poll_with(|library| unsafe { library.call(CAPTURE_STATE, null_mut(), 0) })
}
