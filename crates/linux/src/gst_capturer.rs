use std::error::Error;
use std::fmt::{self, Display, Formatter};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::sync::atomic::AtomicU32;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use bridge_common::{CaptureStatus, FRAME_HEIGHT, FRAME_RATE, FRAME_WIDTH, FrameLayout};
use gstreamer as gst;
use gstreamer::glib::Type;
use gstreamer::prelude::*;
use gstreamer::{
    Bus, Caps, ClockTime, Element, ElementFactory, Fraction, List, MessageType, MessageView,
    Pipeline, Sample, State,
};
use gstreamer_app::AppSink;
use gstreamer_video::{VideoCropMeta, VideoFormat, VideoInfo, VideoMeta};

use crate::diagnostics::CaptureDiagnostics;
use crate::portal::{PortalSession, PortalStream};

pub(super) struct GstCapturer {
    pipeline: Pipeline,
    sink: AppSink,
    bus: Bus,
    terminal: Option<CaptureStatus>,
    remote: Option<OwnedFd>,
    pending: Option<Sample>,
    portal: Option<PortalSession>,
    truncated_since: Option<Instant>,
    diagnostics: Option<CaptureDiagnostics>,
}

impl GstCapturer {
    pub(super) fn start() -> Result<Self> {
        gst::init().context("initialize GStreamer")?;

        let source = ElementFactory::make("videotestsrc")
            .property("is-live", true)
            .property_from_str("pattern", "smpte")
            .build()
            .context("create videotestsrc")?;

        let caps = Caps::builder("video/x-raw")
            .field("format", VideoFormat::Bgrx.to_str())
            .field("width", FRAME_WIDTH as i32)
            .field("height", FRAME_HEIGHT as i32)
            .field("framerate", Fraction::new(FRAME_RATE as i32, 1))
            .build();

        Self::start_pipeline(source, caps, None, None)
    }

    pub(super) fn start_portal(prepare_state: Option<&AtomicU32>) -> Result<Self> {
        gst::init().context("initialize GStreamer")?;
        ensure!(
            ElementFactory::find("pipewiresrc").is_some(),
            "GStreamer pipewiresrc plugin is unavailable"
        );
        let (session, stream) = PortalSession::open(prepare_state)?;
        let mut capture = Self::start_pipewire(stream)?;
        capture.portal = Some(session);
        Ok(capture)
    }

    pub(super) fn start_pipewire(
        PortalStream {
            remote,
            node,
            serial,
        }: PortalStream,
    ) -> Result<Self> {
        gst::init().context("initialize GStreamer")?;

        let source = pipewire_source(remote.as_raw_fd(), node, serial)?;
        let diagnostics = CaptureDiagnostics::attach(&source, node, serial)?;

        let caps = Caps::builder("video/x-raw")
            .field(
                "format",
                List::new([VideoFormat::Bgrx.to_str(), VideoFormat::Bgra.to_str()]),
            )
            .build();

        Self::start_pipeline(source, caps, Some(remote), diagnostics)
    }

    fn start_pipeline(
        source: Element,
        caps: Caps,
        remote: Option<OwnedFd>,
        diagnostics: Option<CaptureDiagnostics>,
    ) -> Result<Self> {
        let sink = AppSink::builder()
            .name("frames")
            .caps(&caps)
            .max_buffers(1)
            .drop(true)
            .sync(false)
            .enable_last_sample(false)
            .wait_on_eos(false)
            .build();

        let pipeline = Pipeline::new();
        let elements = [&source, sink.upcast_ref::<Element>()];

        pipeline
            .add_many(elements)
            .context("add capture pipeline elements")?;
        Element::link_many(elements).context("link capture pipeline elements")?;

        let bus = pipeline.bus().context("get capture pipeline bus")?;
        let capture = Self {
            pipeline,
            sink,
            bus,
            terminal: None,
            remote,
            pending: None,
            portal: None,
            truncated_since: None,
            diagnostics,
        };

        capture
            .pipeline
            .set_state(State::Playing)
            .context("set capture pipeline to Playing")?;
        Ok(capture)
    }

    pub(super) fn is_color_bars(&self) -> bool {
        self.remote.is_none()
    }

    pub(super) fn state(&mut self) -> Result<CaptureStatus> {
        if self.portal.as_ref().is_some_and(PortalSession::is_closed) {
            self.pending = None;
            self.terminal = Some(CaptureStatus::Stopped);
        }
        if let Some(status) = self.terminal {
            return Ok(status);
        }
        if let Some(message) = self
            .bus
            .pop_filtered(&[MessageType::Error, MessageType::Eos])
        {
            self.pending = None;
            if let MessageView::Error(error) = message.view() {
                self.terminal = Some(CaptureStatus::PipelineError);
                return Err(error.error()).with_context(|| {
                    let debug = error.debug();
                    format!(
                        "capture pipeline error ({})",
                        debug.as_deref().unwrap_or("no debug details")
                    )
                });
            }
            self.terminal = Some(CaptureStatus::Stopped);
            return Ok(CaptureStatus::Stopped);
        }
        Ok(CaptureStatus::Ok)
    }

    pub(super) fn poll(
        &mut self,
        destination: &mut [u8],
        layout: &mut FrameLayout,
    ) -> Result<CaptureStatus> {
        let result = self.poll_sample(destination, layout);
        if let Some(diagnostics) = self.diagnostics.as_mut() {
            if matches!(result, Ok(CaptureStatus::Ok)) {
                diagnostics.copied += 1;
            }
            diagnostics.report(false);
        }
        result
    }

    fn poll_sample(
        &mut self,
        destination: &mut [u8],
        layout: &mut FrameLayout,
    ) -> Result<CaptureStatus> {
        let state = self.state()?;
        if state != CaptureStatus::Ok {
            return Ok(state);
        }
        let Some(sample) = self
            .pending
            .take()
            .or_else(|| {
                self.sink.try_pull_sample(ClockTime::ZERO).inspect(|_| {
                    if let Some(diagnostics) = self.diagnostics.as_mut() {
                        diagnostics.pulled += 1;
                    }
                })
            })
        else {
            return Ok(CaptureStatus::NoFrame);
        };
        match copy_sample(&sample, destination, layout) {
            Ok(CaptureStatus::NoFrame) => Ok(CaptureStatus::NoFrame),
            Ok(CaptureStatus::BufferTooSmall) => {
                self.pending = Some(sample);
                Ok(CaptureStatus::BufferTooSmall)
            }
            Ok(status) => {
                self.truncated_since = None;
                Ok(status)
            }
            Err(error) => {
                if error.is::<TruncatedFrame>() {
                    let now = Instant::now();
                    if self.diagnostics.is_some() && self.truncated_since.is_none() {
                        eprintln!("[bridge] Dropping incomplete frame: {error}");
                    }
                    let since = self.truncated_since.get_or_insert(now);
                    if now.duration_since(*since) < Duration::from_secs(3) {
                        return Ok(CaptureStatus::NoFrame);
                    }
                }
                self.terminal = Some(CaptureStatus::PipelineError);
                Err(error).context("copy captured sample")
            }
        }
    }
}

impl Drop for GstCapturer {
    fn drop(&mut self) {
        self.pending = None;
        if let Err(error) = self
            .pipeline
            .set_state(State::Null)
            .context("set capture pipeline to Null")
        {
            eprintln!("Could not stop capture: {error:#}");
        }
        if let Some(diagnostics) = self.diagnostics.as_mut() {
            diagnostics.report(true);
        }
    }
}

#[derive(Debug)]
struct TruncatedFrame {
    available: usize,
    required: usize,
    stride: usize,
    offset: usize,
    crop: (usize, usize, u32, usize),
    negotiated: (u32, u32),
}

impl Display for TruncatedFrame {
    fn fmt(&self, output: &mut Formatter<'_>) -> fmt::Result {
        write!(output, "packed buffer: {} bytes, need {}; layout={:?} crop={:?} stride={} offset={}",
            self.available, self.required, self.negotiated, self.crop, self.stride, self.offset)
    }
}

impl Error for TruncatedFrame {}

fn copy_sample(
    sample: &Sample,
    destination: &mut [u8],
    layout: &mut FrameLayout,
) -> Result<CaptureStatus> {
    let buffer = sample.buffer().context("sample has no buffer")?;
    if buffer.size() == 0 {
        return Ok(CaptureStatus::NoFrame);
    }
    let caps = sample.caps().context("sample has no caps")?;
    let info = VideoInfo::from_caps(caps).context("read video info from sample caps")?;
    ensure!(
        matches!(info.format(), VideoFormat::Bgrx | VideoFormat::Bgra),
        "expected BGRx or BGRA, got {:?}",
        info.format()
    );
    let (offset, stride) = if let Some(meta) = buffer.meta::<VideoMeta>() {
        ensure!(
            meta.format() == info.format()
                && meta.width() == info.width()
                && meta.height() == info.height()
                && meta.n_planes() == 1,
            "video metadata differs from negotiated frame layout"
        );
        (meta.offset()[0], meta.stride()[0])
    } else {
        (info.offset()[0], info.stride()[0])
    };
    let stride = usize::try_from(stride).context("frame has a negative row stride")?;
    let (left, top, width, height) = buffer
        .meta::<VideoCropMeta>()
        .map_or((0, 0, info.width(), info.height()), |meta| meta.rect());
    ensure!(
        width > 0
            && height > 0
            && left
                .checked_add(width)
                .is_some_and(|edge| edge <= info.width())
            && top
                .checked_add(height)
                .is_some_and(|edge| edge <= info.height()),
        "invalid frame crop ({left}, {top}, {width}, {height}) for {}x{}",
        info.width(),
        info.height()
    );
    let packed_width = info
        .width()
        .checked_mul(4)
        .context("packed width overflow")?;
    ensure!(
        stride >= packed_width as usize,
        "frame row stride {stride} is smaller than its packed width"
    );
    let packed_stride = width.checked_mul(4).context("packed stride overflow")?;
    let bytes = packed_stride
        .checked_mul(height)
        .context("packed frame size overflow")?;
    let (left, top, height) = (left as usize, top as usize, height as usize);
    let row_bytes = packed_stride as usize;
    let last_row_end = (top + height - 1)
        .checked_mul(stride)
        .and_then(|row| offset.checked_add(row))
        .and_then(|row| row.checked_add(left * 4 + row_bytes))
        .context("frame row offset overflow")?;
    let check_size = |available| -> Result<()> {
        if available < last_row_end {
            return Err(TruncatedFrame {
                available,
                required: last_row_end,
                stride,
                offset,
                crop: (left, top, width, height),
                negotiated: (info.width(), info.height()),
            }
            .into());
        }
        Ok(())
    };
    check_size(buffer.size())?;
    let frame_layout = FrameLayout {
        width,
        height: height as u32,
        stride: packed_stride,
        bytes,
    };
    let Some(destination) = destination.get_mut(..bytes as usize) else {
        *layout = frame_layout;
        return Ok(CaptureStatus::BufferTooSmall);
    };
    let mapping = buffer.map_readable().context("map packed video buffer")?;
    let plane = mapping.as_slice();
    check_size(plane.len())?;

    let first = offset + top * stride + left * 4;
    if stride == row_bytes {
        destination.copy_from_slice(&plane[first..last_row_end]);
    } else {
        for (row, output) in destination.chunks_exact_mut(row_bytes).enumerate() {
            let source = first + row * stride;
            output.copy_from_slice(&plane[source..source + row_bytes]);
        }
    }
    *layout = frame_layout;
    Ok(CaptureStatus::Ok)
}

fn pipewire_source(fd: RawFd, node: u32, serial: Option<u64>) -> Result<Element> {
    let source = ElementFactory::make("pipewiresrc").build().context("create pipewiresrc")?;
    ensure!(source.has_property_with_type("fd", Type::I32), "pipewiresrc does not accept a remote fd");
    source.set_property("fd", fd);
    if source.has_property_with_type("provide-clock", Type::BOOL) {
        source.set_property("provide-clock", false);
    }
    if let Some(serial) = serial.filter(|_| source.has_property_with_type("target-object", Type::STRING)) {
        source.set_property("target-object", serial.to_string());
    } else {
        ensure!(node != u32::MAX, "pipewiresrc requires a PipeWire node ID when target-object is unavailable");
        ensure!(source.has_property_with_type("path", Type::STRING), "pipewiresrc does not accept a node ID");
        source.set_property("path", node.to_string());
    }
    if source.has_property("on-disconnect") {
        source.set_property_from_str("on-disconnect", "eos");
    }
    Ok(source)
}

#[cfg(test)]
mod tests {
    use gstreamer::Buffer;
    use gstreamer_video::VideoFrameFlags;

    use super::*;

    #[test]
    fn empty_samples_keep_capture_alive_and_allow_the_next_frame() -> Result<()> {
        gst::init()?;
        let pipeline = Pipeline::new();
        let bus = pipeline.bus().context("test pipeline has no bus")?;
        let caps = VideoInfo::builder(VideoFormat::Bgra, 4, 3).build()?.to_caps()?;
        let empty_buffer = Buffer::new();
        let empty = Sample::builder().caps(&caps).buffer(&empty_buffer).build();
        let mut capture = GstCapturer {
            pipeline,
            sink: AppSink::builder().build(),
            bus,
            terminal: None,
            remote: None,
            pending: None,
            portal: None,
            truncated_since: Some(Instant::now() - Duration::from_secs(4)),
            diagnostics: None,
        };
        let previous = FrameLayout { width: 3, height: 4, stride: 12, bytes: 48 };
        let mut layout = previous;
        let mut output = [0xa5; 48];

        for _ in 0..2 {
            capture.pending = Some(empty.clone());
            assert_eq!(capture.poll(&mut output, &mut layout)?, CaptureStatus::NoFrame);
            assert_eq!(capture.state()?, CaptureStatus::Ok);
            assert_eq!(layout, previous);
            assert_eq!(output, [0xa5; 48]);
        }

        let buffer = Buffer::from_slice([0x42; 48]);
        capture.pending = Some(Sample::builder().caps(&caps).buffer(&buffer).build());
        assert_eq!(capture.poll(&mut output, &mut layout)?, CaptureStatus::Ok);
        assert_eq!(layout, FrameLayout { width: 4, height: 3, stride: 16, bytes: 48 });
        assert_eq!(output, [0x42; 48]);
        assert!(capture.truncated_since.is_none());
        Ok(())
    }

    #[test]
    fn identifies_truncated_samples_without_overwriting_the_last_frame() -> Result<()> {
        gst::init()?;
        let caps = VideoInfo::builder(VideoFormat::Bgra, 4, 3).build()?.to_caps()?;
        let buffer = Buffer::from_slice([0; 47]);
        let sample = Sample::builder().caps(&caps).buffer(&buffer).build();
        let mut output = [0xa5; 48];
        let error = copy_sample(&sample, &mut output, &mut FrameLayout::default()).unwrap_err();
        let truncated = error.downcast_ref::<TruncatedFrame>().context("expected a truncated frame")?;
        assert_eq!((truncated.available, truncated.required), (47, 48));
        assert_eq!(output, [0xa5; 48]);
        Ok(())
    }

    #[test]
    fn configures_the_installed_pipewire_source_without_starting_it() -> Result<()> {
        gst::init()?;
        if ElementFactory::find("pipewiresrc").is_none() {
            return Ok(());
        }
        let remote = std::fs::File::open("/dev/null")?;
        let source = pipewire_source(remote.as_raw_fd(), 17, Some(42))?;
        assert_eq!(source.property::<i32>("fd"), remote.as_raw_fd());
        if source.has_property_with_type("target-object", Type::STRING) {
            assert_eq!(source.property::<String>("target-object"), "42");
        } else {
            assert_eq!(source.property::<String>("path"), "17");
        }
        if source.has_property_with_type("provide-clock", Type::BOOL) {
            assert!(!source.property::<bool>("provide-clock"));
        }
        Ok(())
    }

    #[test]
    fn copies_each_crop_at_its_native_size() -> Result<()> {
        gst::init()?;
        let format = VideoFormat::Bgra;
        let caps = VideoInfo::builder(format, 4, 3).build()?.to_caps()?;
        let mut buffer = Buffer::from_mut_slice((0..64).collect::<Vec<u8>>());
        let writable = buffer.get_mut().unwrap();
        VideoMeta::add_full(
            writable,
            VideoFrameFlags::empty(),
            format,
            4,
            3,
            &[4],
            &[20],
        )?;
        let mut layout = FrameLayout::default();
        let mut output = [0xa5; 25];

        VideoCropMeta::add(writable, (1, 1, 2, 2));
        let sample = Sample::builder().caps(&caps).buffer(&buffer).build();
        assert_eq!(
            copy_sample(&sample, &mut output[..1], &mut layout)?,
            CaptureStatus::BufferTooSmall
        );
        assert_eq!(
            layout,
            FrameLayout {
                width: 2,
                height: 2,
                stride: 8,
                bytes: 16
            }
        );
        assert_eq!(output, [0xa5; 25]);
        assert_eq!(
            copy_sample(&sample, &mut output, &mut layout)?,
            CaptureStatus::Ok
        );
        assert_eq!(
            &output[..16],
            &[
                28, 29, 30, 31, 32, 33, 34, 35, 48, 49, 50, 51, 52, 53, 54, 55
            ]
        );
        assert_eq!(&output[16..], &[0xa5; 9]);
        drop(sample);

        buffer
            .get_mut()
            .unwrap()
            .meta_mut::<VideoCropMeta>()
            .unwrap()
            .set_rect((0, 0, 3, 1));
        let sample = Sample::builder().caps(&caps).buffer(&buffer).build();
        assert_eq!(
            copy_sample(&sample, &mut output, &mut layout)?,
            CaptureStatus::Ok
        );
        assert_eq!(
            layout,
            FrameLayout {
                width: 3,
                height: 1,
                stride: 12,
                bytes: 12
            }
        );
        assert_eq!(&output[..12], &[4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]);
        Ok(())
    }
}
