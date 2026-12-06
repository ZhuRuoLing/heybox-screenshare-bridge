use std::env::var_os;
use std::ffi::OsStr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

pub fn diagnostics_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| diagnostic_setting(var_os("HEYBOX_BRIDGE_DIAGNOSTICS").as_deref()))
}

fn diagnostic_setting(value: Option<&OsStr>) -> bool {
    match value.and_then(OsStr::to_str) {
        Some("1") => true,
        Some("0") => false,
        _ => cfg!(debug_assertions),
    }
}

pub const FRAME_WIDTH: u32 = 854;
pub const FRAME_HEIGHT: u32 = 480;
pub const FRAME_RATE: u32 = 15;
pub const FRAME_STRIDE: usize = FRAME_WIDTH as usize * 4;
pub const FRAME_BYTES: usize = FRAME_STRIDE * FRAME_HEIGHT as usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum CaptureStatus {
    Ok = 0,
    NoFrame = 1,
    Stopped = 2,
    AlreadyRunning = 3,
    BufferTooSmall = 4,
    Cancelled = 5,
    InvalidBuffer = -1,
    PipelineError = -2,
}

pub const START_CAPTURE: u32 = 0;
pub const POLL_FRAME: u32 = 1;
pub const STOP_CAPTURE: u32 = 2;
pub const POLL_FRAME_WITH_LAYOUT: u32 = 3;
pub const START_PIPEWIRE_CAPTURE: u32 = 4;
pub const START_PORTAL_CAPTURE: u32 = 5;
pub const CAPTURE_STATE: u32 = 6;
pub const START_CANCELLABLE_PORTAL_CAPTURE: u32 = 7;
pub const UNIX_CALL_COUNT: usize = 8;
const PREPARE_CANCELLED: u32 = 1;

pub fn prepare_cancelled(state: Option<&AtomicU32>) -> bool {
    state.is_some_and(|state| state.load(Ordering::Acquire) == PREPARE_CANCELLED)
}

#[repr(C)]
pub struct PortalCall {
    pub prepare_state: *const AtomicU32,
    pub status: i32,
}

#[repr(C)]
pub struct CaptureCall {
    pub destination: *mut u8,
    pub capacity: u32,
    pub status: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct FrameLayout {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub bytes: u32,
}

#[repr(C)]
pub struct FrameCall {
    pub capture: CaptureCall,
    pub layout: FrameLayout,
}

#[repr(C)]
pub struct PipeWireCall {
    pub fd: i32,
    pub node: u32,
    pub status: i32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_defaults_to_the_build_profile_and_accepts_explicit_overrides() {
        assert_eq!(diagnostic_setting(None), cfg!(debug_assertions));
        assert!(diagnostic_setting(Some(OsStr::new("1"))));
        assert!(!diagnostic_setting(Some(OsStr::new("0"))));
        assert_eq!(diagnostic_setting(Some(OsStr::new("invalid"))), cfg!(debug_assertions));
    }
}
