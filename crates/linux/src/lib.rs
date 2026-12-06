#![cfg(target_os = "linux")]

mod diagnostics;
mod gst_capturer;
mod portal;
#[cfg(target_arch = "x86_64")]
mod unixlib;

use std::os::fd::{BorrowedFd, RawFd};
use std::slice::from_raw_parts_mut;
use std::sync::{Mutex, TryLockError};
use std::sync::atomic::AtomicU32;

use anyhow::{Context, Result, ensure};
use bridge_common::{CaptureStatus, FRAME_BYTES, FrameLayout};
use gst_capturer::GstCapturer;
use portal::{PortalStream, was_cancelled};

static CAPTURE: Mutex<Option<GstCapturer>> = Mutex::new(None);

#[unsafe(no_mangle)]
pub extern "C" fn start_capture() -> CaptureStatus {
    start_with(GstCapturer::start)
}

/// Opens the desktop chooser and starts an authorized screen or window stream.
/// Call from a control thread: this call waits for the user's selection.
#[unsafe(no_mangle)]
pub extern "C" fn start_portal_capture() -> CaptureStatus {
    start_portal(None)
}

fn start_portal(prepare_state: Option<&AtomicU32>) -> CaptureStatus {
    start_with(|| GstCapturer::start_portal(prepare_state))
}

/// Starts capture from an already authorized ScreenCast Portal remote and stream node.
/// The caller must keep the Portal session open. The bridge duplicates the descriptor.
///
/// # Safety
/// A nonnegative `fd` must be a live PipeWire remote descriptor for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn start_pipewire_capture(fd: RawFd, node: u32) -> CaptureStatus {
    start_with(|| {
        ensure!(
            fd >= 0 && node != u32::MAX,
            "invalid PipeWire remote or node"
        );
        let remote = unsafe { BorrowedFd::borrow_raw(fd) }
            .try_clone_to_owned()
            .context("duplicate PipeWire remote descriptor")?;
        GstCapturer::start_pipewire(PortalStream {
            remote,
            node,
            serial: None,
        })
    })
}

fn start_with(start: impl FnOnce() -> Result<GstCapturer>) -> CaptureStatus {
    let Ok(mut capture) = CAPTURE.lock() else {
        return CaptureStatus::PipelineError;
    };
    if capture.is_some() {
        return CaptureStatus::AlreadyRunning;
    }
    match start() {
        Ok(pipeline) => {
            *capture = Some(pipeline);
            CaptureStatus::Ok
        }
        Err(error) if was_cancelled(&error) => CaptureStatus::Cancelled,
        Err(error) => {
            eprintln!("Could not start capture: {error:#}");
            CaptureStatus::PipelineError
        }
    }
}

/// Copies a fixed-size color-bar frame when one is ready.
///
/// # Safety
/// A non-null `destination` with enough capacity must point to at least
/// `FRAME_BYTES` initialized, writable bytes exclusively borrowed for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn poll_frame(destination: *mut u8, capacity: u32) -> CaptureStatus {
    if destination.is_null() || (capacity as usize) < FRAME_BYTES {
        return CaptureStatus::InvalidBuffer;
    }
    let destination = unsafe { from_raw_parts_mut(destination, FRAME_BYTES) };
    poll_into(destination, &mut FrameLayout::default(), true)
}

/// Polls for a packed BGRx frame. A null destination with zero capacity queries the next frame size.
/// `BufferTooSmall` reports the required layout without writing pixels and retains that sample for retry.
///
/// # Safety
/// `layout` must be writable. Nonzero capacity must describe initialized, writable bytes.
/// Both outputs must be exclusively borrowed and must not overlap.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn poll_frame_with_layout(
    destination: *mut u8,
    capacity: u32,
    layout: *mut FrameLayout,
) -> CaptureStatus {
    if layout.is_null()
        || (capacity != 0 && destination.is_null())
        || capacity as usize > isize::MAX as usize
    {
        return CaptureStatus::InvalidBuffer;
    }
    let destination = if capacity == 0 {
        &mut []
    } else {
        unsafe { from_raw_parts_mut(destination, capacity as usize) }
    };
    let mut frame = FrameLayout::default();
    let status = poll_into(destination, &mut frame, false);
    unsafe { layout.write(frame) };
    status
}

fn poll_into(
    destination: &mut [u8],
    layout: &mut FrameLayout,
    color_bars_only: bool,
) -> CaptureStatus {
    let mut capture = match CAPTURE.try_lock() {
        Ok(capture) => capture,
        Err(TryLockError::WouldBlock) => return CaptureStatus::NoFrame,
        Err(TryLockError::Poisoned(_)) => return CaptureStatus::PipelineError,
    };
    let Some(pipeline) = capture.as_mut() else {
        return CaptureStatus::Stopped;
    };
    if color_bars_only && !pipeline.is_color_bars() {
        return CaptureStatus::InvalidBuffer;
    }
    match pipeline.poll(destination, layout) {
        Ok(status) => status,
        Err(error) => {
            eprintln!("Could not poll capture: {error:#}");
            CaptureStatus::PipelineError
        }
    }
}

fn capture_state() -> CaptureStatus {
    let mut capture = match CAPTURE.try_lock() {
        Ok(capture) => capture,
        Err(TryLockError::WouldBlock) => return CaptureStatus::NoFrame,
        Err(TryLockError::Poisoned(_)) => return CaptureStatus::PipelineError,
    };
    let Some(pipeline) = capture.as_mut() else {
        return CaptureStatus::Stopped;
    };
    match pipeline.state() {
        Ok(status) => status,
        Err(error) => {
            eprintln!("Could not check capture state: {error:#}");
            CaptureStatus::PipelineError
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn stop_capture() -> CaptureStatus {
    let Ok(mut capture) = CAPTURE.lock() else {
        return CaptureStatus::PipelineError;
    };
    if capture.take().is_some() {
        CaptureStatus::Ok
    } else {
        CaptureStatus::Stopped
    }
}
