mod test_window;

use std::env::{args_os, current_exe};
use std::fs::OpenOptions;
use std::io::{Error, Write};
use std::iter::once;
use std::mem::transmute;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use bridge_common::{
    CaptureStatus, FRAME_BYTES, FRAME_HEIGHT, FRAME_RATE, FRAME_STRIDE, FRAME_WIDTH, FrameLayout,
};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

use test_window::TestWindow;

type Control = unsafe extern "system" fn() -> i32;
type Open = unsafe extern "system" fn(*const u16, u32) -> i32;
type Poll = unsafe extern "system" fn(*mut u8, u32) -> i32;
type PollWithLayout = unsafe extern "system" fn(*mut u8, u32, *mut FrameLayout) -> i32;

enum PortalAction {
    FirstFrame,
    Save(PathBuf),
    WaitForRevoke,
    Reopen,
    Motion,
    TransferWindow,
}

pub(super) fn run() -> Result<(), String> {
    let mut arguments = args_os().skip(1);
    let usage =
        "Usage: bridge-smoke.exe NT_LIBRARY_PATH [--portal [--save-bmp PATH | --wait-revoke | --reopen | --motion | --window]]";
    let path = arguments.next().ok_or(usage)?;
    let portal = match arguments.next() {
        None => None,
        Some(option) if option == "--portal" => {
            let action = match arguments.next() {
                None => PortalAction::FirstFrame,
                Some(option) if option == "--save-bmp" => {
                    PortalAction::Save(PathBuf::from(arguments.next().ok_or(usage)?))
                }
                Some(option) if option == "--wait-revoke" => PortalAction::WaitForRevoke,
                Some(option) if option == "--reopen" => PortalAction::Reopen,
                Some(option) if option == "--motion" => PortalAction::Motion,
                Some(option) if option == "--window" => PortalAction::TransferWindow,
                _ => return Err(usage.into()),
            };
            Some(action)
        }
        _ => return Err(usage.into()),
    };
    if arguments.next().is_some() {
        return Err(usage.into());
    }
    let path: Vec<u16> = path.encode_wide().collect();
    let length = u32::try_from(path.len()).map_err(|error| error.to_string())?;
    let dll = current_exe()
        .map_err(|error| error.to_string())?
        .with_file_name("bridge_windows.dll");
    let dll_path: Vec<u16> = dll.as_os_str().encode_wide().chain(once(0)).collect();
    let module = unsafe { LoadLibraryW(dll_path.as_ptr()) };
    if module.is_null() {
        return Err(format!(
            "load {}: {}",
            dll.display(),
            Error::last_os_error()
        ));
    }

    macro_rules! load {
        ($name:literal, $signature:ty) => {{
            let symbol = unsafe { GetProcAddress(module, $name.as_ptr().cast()) }
                .ok_or_else(|| format!("missing export {:?}", $name))?;
            unsafe { transmute::<unsafe extern "system" fn() -> isize, $signature>(symbol) }
        }};
    }

    let available = load!(c"bridge_wine_available", Control);
    let open = load!(c"bridge_open", Open);
    let start = load!(c"bridge_start_capture", Control);
    let poll = load!(c"bridge_poll_frame", Poll);
    let poll_with_layout = load!(c"bridge_poll_frame_with_layout", PollWithLayout);
    let stop = load!(c"bridge_stop_capture", Control);
    let close = load!(c"bridge_close", Control);

    if unsafe { available() } != 1 {
        return Err("Wine unixlib exports are unavailable".into());
    }
    expect_status(
        "open",
        unsafe { open(path.as_ptr(), length) },
        CaptureStatus::Ok,
    )?;
    let test_result = if matches!(&portal, Some(PortalAction::TransferWindow)) {
        run_transfer_window(
            load!(c"bridge_start_portal_capture", Control),
            load!(c"bridge_run_window", Control),
        )
    } else if matches!(&portal, Some(PortalAction::Reopen)) {
        verify_reopen(load!(c"bridge_start_portal_capture", Control), poll_with_layout, stop)
    } else if let Some(action) = &portal {
        verify_portal(
            load!(c"bridge_start_portal_capture", Control),
            poll_with_layout,
            stop,
            action,
        )
    } else {
        verify_capture(start, poll, poll_with_layout, stop)
    };
    let close_result = expect_status("close", unsafe { close() }, CaptureStatus::Ok);
    if let (Err(test), Err(close)) = (&test_result, &close_result) {
        return Err(format!("{test}; cleanup also failed: {close}"));
    }
    test_result?;
    close_result?;
    if portal.is_none() {
        println!(
            "PASS: Wine unixlib open, SMPTE frames, layout retry, fast/slow polling, stop and close"
        );
    }
    Ok(())
}

fn verify_reopen(start: Control, poll: PollWithLayout, stop: Control) -> Result<(), String> {
    println!("[1/3] Select a real window, wait for its first frame, then stop sharing from the GNOME indicator.");
    verify_portal(start, poll, stop, &PortalAction::WaitForRevoke)?;
    println!("[2/3] Cancel the next Portal chooser without selecting a source.");
    expect_status("cancel second chooser", unsafe { start() }, CaptureStatus::Cancelled)?;
    expect_status("stop after chooser cancellation", unsafe { stop() }, CaptureStatus::Stopped)?;
    println!("[3/3] Select the same real window again, then stop from the GNOME indicator.");
    verify_portal(start, poll, stop, &PortalAction::WaitForRevoke)?;
    println!("PASS: captured twice in one process after revocation and chooser cancellation");
    Ok(())
}

fn run_transfer_window(start: Control, run_window: Control) -> Result<(), String> {
    println!("Select a desktop window in the Portal, then stop sharing from the GNOME indicator.");
    let status = unsafe { start() };
    if status == CaptureStatus::Cancelled as i32 {
        println!("Portal cancelled; no transfer window created.");
        return Ok(());
    }
    expect_status("start Portal capture", status, CaptureStatus::Ok)?;
    expect_status("transfer window", unsafe { run_window() }, CaptureStatus::Ok)?;
    println!("PASS: transfer window closed and capture stopped");
    Ok(())
}

fn verify_portal(
    start: Control,
    poll: PollWithLayout,
    stop: Control,
    action: &PortalAction,
) -> Result<(), String> {
    println!("Select a screen/window in the Portal, or cancel to check cancellation.");
    let status = unsafe { start() };
    if status == CaptureStatus::Cancelled as i32 {
        expect_status(
            "stop after cancellation",
            unsafe { stop() },
            CaptureStatus::Stopped,
        )?;
        if !matches!(action, PortalAction::FirstFrame) {
            return Err("Portal selection cancelled before the test could run".into());
        }
        println!("PASS: Portal cancellation left no capture running");
        return Ok(());
    }
    expect_status("start Portal capture", status, CaptureStatus::Ok)?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut layout = FrameLayout::default();
    let mut pixels = Vec::new();
    while Instant::now() < deadline {
        let status = unsafe { poll(pixels.as_mut_ptr(), pixels.len() as u32, &raw mut layout) };
        if status == CaptureStatus::NoFrame as i32 {
            sleep(Duration::from_millis(5));
            continue;
        }
        if status != CaptureStatus::BufferTooSmall as i32 {
            expect_status("Portal frame", status, CaptureStatus::Ok)?;
        }
        if layout.width == 0
            || layout.height == 0
            || layout.width.checked_mul(4) != Some(layout.stride)
            || layout.height.checked_mul(layout.stride) != Some(layout.bytes)
        {
            return Err(format!("unexpected Portal frame layout: {layout:?}"));
        }
        if status == CaptureStatus::BufferTooSmall as i32 {
            pixels.resize(layout.bytes as usize, 0);
        } else {
            let frame = layout;
            if matches!(action, PortalAction::WaitForRevoke) {
                verify_revocation(poll, &mut pixels, frame)?;
            }
            if matches!(action, PortalAction::Motion) {
                verify_motion(poll, &mut pixels, frame)?;
            }
            expect_status("stop Portal capture", unsafe { stop() }, CaptureStatus::Ok)?;
            expect_status(
                "poll after Portal stop",
                unsafe { poll(pixels.as_mut_ptr(), frame.bytes, &raw mut layout) },
                CaptureStatus::Stopped,
            )?;
            if let PortalAction::Save(path) = action {
                save_bmp(path, frame, &pixels)?;
                println!("Saved {}", path.display());
            }
            println!(
                "PASS: Portal frame {}x{}, stride {}; stopped",
                frame.width, frame.height, frame.stride
            );
            return Ok(());
        }
    }
    Err("Portal capture produced no frame before the deadline".into())
}

fn verify_motion(poll: PollWithLayout, pixels: &mut Vec<u8>, mut layout: FrameLayout) -> Result<(), String> {
    let mut previous = pixels.clone();
    let mut previous_layout = layout;
    let mut changes = 0;
    for interval in 1..=5 {
        let deadline = Instant::now() + Duration::from_secs(1);
        let (mut fresh, mut changed) = (0, 0);
        while Instant::now() < deadline {
            let status = unsafe { poll(pixels.as_mut_ptr(), pixels.len() as u32, &raw mut layout) };
            if status == CaptureStatus::BufferTooSmall as i32 {
                pixels.resize(layout.bytes as usize, 0);
            } else if status != CaptureStatus::NoFrame as i32 {
                expect_status("motion frame", status, CaptureStatus::Ok)?;
                fresh += 1;
                let sample = &pixels[..layout.bytes as usize];
                if previous_layout != layout || previous != sample {
                    changed += 1;
                    previous.clear();
                    previous.extend_from_slice(sample);
                    previous_layout = layout;
                }
            }
            sleep(Duration::from_millis(15));
        }
        changes += changed;
        println!("motion interval {interval}: fresh={fresh} changed={changed}");
    }
    if changes == 0 {
        return Err("no pixel changes in five seconds".into());
    }
    Ok(())
}

fn verify_revocation(
    poll: PollWithLayout,
    pixels: &mut Vec<u8>,
    frame: FrameLayout,
) -> Result<(), String> {
    let window = TestWindow::show()?;
    println!(
        "First frame {}x{}. Stop sharing from the desktop indicator within 60 seconds.",
        frame.width, frame.height
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut layout = frame;
    while Instant::now() < deadline {
        window.pump_messages()?;
        let status = unsafe { poll(pixels.as_mut_ptr(), pixels.len() as u32, &raw mut layout) };
        if status == CaptureStatus::Stopped as i32 {
            if layout != FrameLayout::default() {
                return Err(format!(
                    "revoked capture returned a nonempty layout: {layout:?}"
                ));
            }
            window.destroy()?;
            pixels.fill(0xa5);
            for _ in 0..3 {
                sleep(Duration::from_millis(10));
                expect_status(
                    "poll again after desktop revocation",
                    unsafe { poll(pixels.as_mut_ptr(), pixels.len() as u32, &raw mut layout) },
                    CaptureStatus::Stopped,
                )?;
                if layout != FrameLayout::default() || pixels.iter().any(|byte| *byte != 0xa5) {
                    return Err("revoked capture wrote a frame or nonempty layout".into());
                }
            }
            println!(
                "PASS: desktop revocation returned Stopped, destroyed the test HWND, and subsequent polls wrote no frame"
            );
            return Ok(());
        }
        if status == CaptureStatus::BufferTooSmall as i32 {
            pixels.resize(layout.bytes as usize, 0);
        } else if status != CaptureStatus::NoFrame as i32 {
            expect_status(
                "poll while waiting for revocation",
                status,
                CaptureStatus::Ok,
            )?;
        }
        sleep(Duration::from_millis(5));
    }
    Err("timed out waiting for desktop revocation".into())
}

fn save_bmp(path: &Path, frame: FrameLayout, pixels: &[u8]) -> Result<(), String> {
    let width = i32::try_from(frame.width).map_err(|error| error.to_string())?;
    let height = i32::try_from(frame.height).map_err(|error| error.to_string())?;
    let file_size = frame
        .bytes
        .checked_add(54)
        .ok_or("BMP file size overflow")?;
    let pixels = pixels
        .get(..frame.bytes as usize)
        .ok_or("incomplete BMP pixel buffer")?;
    let mut header = [0; 54];
    header[..2].copy_from_slice(b"BM");
    header[2..6].copy_from_slice(&file_size.to_le_bytes());
    header[10..14].copy_from_slice(&54u32.to_le_bytes());
    header[14..18].copy_from_slice(&40u32.to_le_bytes());
    header[18..22].copy_from_slice(&width.to_le_bytes());
    header[22..26].copy_from_slice(&(-height).to_le_bytes());
    header[26..28].copy_from_slice(&1u16.to_le_bytes());
    header[28..30].copy_from_slice(&32u16.to_le_bytes());
    header[34..38].copy_from_slice(&frame.bytes.to_le_bytes());
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut file| {
            file.write_all(&header)
                .and_then(|()| file.write_all(pixels))
        })
        .map_err(|error| format!("save {}: {error}", path.display()))
}

fn verify_capture(
    start: Control,
    poll: Poll,
    poll_with_layout: PollWithLayout,
    stop: Control,
) -> Result<(), String> {
    let mut buffer = vec![0; FRAME_BYTES + 1];
    buffer[FRAME_BYTES] = 0xa5;
    expect_status(
        "poll before start",
        read(poll, &mut buffer),
        CaptureStatus::Stopped,
    )?;
    expect_status("start", unsafe { start() }, CaptureStatus::Ok)?;
    verify_layout(poll_with_layout, &mut buffer)?;

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut saw_frame = false;
    let mut saw_empty_after_frame = false;
    while Instant::now() < deadline && !saw_empty_after_frame {
        let status = read(poll, &mut buffer);
        if status == CaptureStatus::NoFrame as i32 {
            saw_empty_after_frame = saw_frame;
        } else {
            expect_status("fast poll", status, CaptureStatus::Ok)?;
            verify_bars(&buffer)?;
            saw_frame = true;
        }
        sleep(Duration::from_millis(5));
    }
    if !saw_empty_after_frame {
        return Err("fast polling did not observe both a frame and an empty queue".into());
    }

    for _ in 0..3 {
        sleep(Duration::from_millis(3_000 / u64::from(FRAME_RATE)));
        expect_status("slow poll", read(poll, &mut buffer), CaptureStatus::Ok)?;
        verify_bars(&buffer)?;
    }

    expect_status("stop", unsafe { stop() }, CaptureStatus::Ok)?;
    expect_status(
        "poll after stop",
        read(poll, &mut buffer),
        CaptureStatus::Stopped,
    )
}

fn verify_layout(poll: PollWithLayout, buffer: &mut [u8]) -> Result<(), String> {
    let expected = FrameLayout {
        width: FRAME_WIDTH,
        height: FRAME_HEIGHT,
        stride: FRAME_STRIDE as u32,
        bytes: FRAME_BYTES as u32,
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut layout = FrameLayout::default();
    let mut guard = [0xa5];
    loop {
        let status = unsafe { poll(guard.as_mut_ptr(), 1, &raw mut layout) };
        if status != CaptureStatus::NoFrame as i32 || Instant::now() >= deadline {
            expect_status("probe frame layout", status, CaptureStatus::BufferTooSmall)?;
            break;
        }
        sleep(Duration::from_millis(5));
    }
    if layout != expected || guard != [0xa5] {
        return Err(format!(
            "unexpected layout or short buffer changed: {layout:?}"
        ));
    }
    expect_status(
        "retry frame poll",
        unsafe { poll(buffer.as_mut_ptr(), layout.bytes, &raw mut layout) },
        CaptureStatus::Ok,
    )?;
    if layout != expected {
        return Err(format!("layout changed on retry: {layout:?}"));
    }
    verify_bars(buffer)
}

fn read(poll: Poll, buffer: &mut [u8]) -> i32 {
    unsafe { poll(buffer.as_mut_ptr(), FRAME_BYTES as u32) }
}

fn verify_bars(buffer: &[u8]) -> Result<(), String> {
    let expected = [0b111, 0b011, 0b110, 0b010, 0b101, 0b001, 0b100];
    for (index, expected) in expected.into_iter().enumerate() {
        let column = (2 * index + 1) * FRAME_WIDTH as usize / 14;
        let offset = 30 * FRAME_STRIDE + column * 4;
        let actual = buffer[offset..offset + 3]
            .iter()
            .fold(0, |bits, pixel| (bits << 1) | u8::from(*pixel > 127));
        if actual != expected {
            return Err(format!(
                "SMPTE bar {}: expected BGR {expected:03b}, got {actual:03b}",
                index + 1
            ));
        }
    }
    if buffer[FRAME_BYTES] != 0xa5 {
        return Err("poll overwrote the byte past the frame buffer".into());
    }
    Ok(())
}

fn expect_status(operation: &str, actual: i32, expected: CaptureStatus) -> Result<(), String> {
    if actual == expected as i32 {
        Ok(())
    } else {
        Err(format!(
            "{operation}: expected {expected:?}, got {actual} (0x{:08X})",
            actual as u32
        ))
    }
}
