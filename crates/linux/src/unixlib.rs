use core::ffi::c_void;

use bridge_common::{
    CAPTURE_STATE, CaptureCall, FrameCall, POLL_FRAME, POLL_FRAME_WITH_LAYOUT, PipeWireCall,
    PortalCall, START_CANCELLABLE_PORTAL_CAPTURE, START_CAPTURE, START_PIPEWIRE_CAPTURE,
    START_PORTAL_CAPTURE, STOP_CAPTURE, UNIX_CALL_COUNT,
};

use crate::{
    capture_state, poll_frame, poll_frame_with_layout, start_capture, start_pipewire_capture,
    start_portal, start_portal_capture, stop_capture,
};

type UnixEntry = unsafe extern "C" fn(*mut c_void) -> i32;

#[unsafe(no_mangle)]
static __wine_unix_call_funcs: [UnixEntry; UNIX_CALL_COUNT] = {
    let mut entries = [start_entry as UnixEntry; UNIX_CALL_COUNT];
    entries[START_CAPTURE as usize] = start_entry;
    entries[POLL_FRAME as usize] = poll_entry;
    entries[STOP_CAPTURE as usize] = stop_entry;
    entries[POLL_FRAME_WITH_LAYOUT as usize] = poll_with_layout_entry;
    entries[START_PIPEWIRE_CAPTURE as usize] = start_pipewire_entry;
    entries[START_PORTAL_CAPTURE as usize] = start_portal_entry;
    entries[CAPTURE_STATE as usize] = capture_state_entry;
    entries[START_CANCELLABLE_PORTAL_CAPTURE as usize] = start_cancellable_portal_entry;
    entries
};

unsafe extern "C" fn start_entry(args: *mut c_void) -> i32 {
    let Some(call) = (unsafe { args.cast::<CaptureCall>().as_mut() }) else {
        return STATUS_INVALID_PARAMETER;
    };
    call.status = start_capture() as i32;
    0
}

unsafe extern "C" fn poll_entry(args: *mut c_void) -> i32 {
    let Some(call) = (unsafe { args.cast::<CaptureCall>().as_mut() }) else {
        return STATUS_INVALID_PARAMETER;
    };
    call.status = unsafe { poll_frame(call.destination, call.capacity) } as i32;
    0
}

unsafe extern "C" fn stop_entry(args: *mut c_void) -> i32 {
    let Some(call) = (unsafe { args.cast::<CaptureCall>().as_mut() }) else {
        return STATUS_INVALID_PARAMETER;
    };
    call.status = stop_capture() as i32;
    0
}

unsafe extern "C" fn poll_with_layout_entry(args: *mut c_void) -> i32 {
    let Some(call) = (unsafe { args.cast::<FrameCall>().as_mut() }) else {
        return STATUS_INVALID_PARAMETER;
    };
    call.capture.status = unsafe {
        poll_frame_with_layout(
            call.capture.destination,
            call.capture.capacity,
            &raw mut call.layout,
        )
    } as i32;
    0
}

unsafe extern "C" fn start_pipewire_entry(args: *mut c_void) -> i32 {
    let Some(call) = (unsafe { args.cast::<PipeWireCall>().as_mut() }) else {
        return STATUS_INVALID_PARAMETER;
    };
    call.status = unsafe { start_pipewire_capture(call.fd, call.node) } as i32;
    0
}

unsafe extern "C" fn start_portal_entry(args: *mut c_void) -> i32 {
    let Some(call) = (unsafe { args.cast::<CaptureCall>().as_mut() }) else {
        return STATUS_INVALID_PARAMETER;
    };
    call.status = start_portal_capture() as i32;
    0
}

unsafe extern "C" fn start_cancellable_portal_entry(args: *mut c_void) -> i32 {
    let Some(call) = (unsafe { args.cast::<PortalCall>().as_mut() }) else {
        return STATUS_INVALID_PARAMETER;
    };
    let Some(prepare_state) = (unsafe { call.prepare_state.as_ref() }) else {
        return STATUS_INVALID_PARAMETER;
    };
    call.status = start_portal(Some(prepare_state)) as i32;
    0
}

unsafe extern "C" fn capture_state_entry(args: *mut c_void) -> i32 {
    let Some(call) = (unsafe { args.cast::<CaptureCall>().as_mut() }) else {
        return STATUS_INVALID_PARAMETER;
    };
    call.status = capture_state() as i32;
    0
}

const STATUS_INVALID_PARAMETER: i32 = 0xC000_000D_u32 as i32;
