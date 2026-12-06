use std::array::from_fn;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use bridge_common::diagnostics_enabled;
use gstreamer::prelude::*;
use gstreamer::{
    Element, EventView, PadProbeData, PadProbeReturn, PadProbeType, version as gst_version,
};

pub(super) struct CaptureDiagnostics {
    source: Arc<SourceBuffers>,
    pub(super) pulled: u64,
    pub(super) copied: u64,
    last: (Instant, [u64; 4]),
}

#[derive(Default)]
struct SourceBuffers {
    nonempty: AtomicU64,
    empty: AtomicU64,
}

impl CaptureDiagnostics {
    pub(super) fn attach(source: &Element, node: u32, serial: Option<u64>) -> Result<Option<Self>> {
        if !diagnostics_enabled() {
            return Ok(None);
        }
        let runtime = gst_version();
        let plugin = source.factory().and_then(|factory| factory.plugin());
        let plugin_path = plugin.as_ref().and_then(|plugin| plugin.filename());
        let plugin_version = plugin.as_ref().map(|plugin| plugin.version());
        eprintln!(
            "[bridge] PipeWire node={node} serial={serial:?} gst={runtime:?} plugin={plugin_version:?} path={plugin_path:?}"
        );

        let counters = Arc::new(SourceBuffers::default());
        let probe_counters = Arc::clone(&counters);
        let pad = source
            .static_pad("src")
            .context("get PipeWire source pad")?;
        pad.add_probe(PadProbeType::BUFFER | PadProbeType::EVENT_DOWNSTREAM, move |_, info| {
            match info.data.as_ref() {
                Some(PadProbeData::Buffer(buffer)) => {
                    let bytes = buffer.size();
                    let count = if bytes == 0 {
                        &probe_counters.empty
                    } else {
                        &probe_counters.nonempty
                    };
                    if count.fetch_add(1, Relaxed) == 0 {
                        let memory = (buffer.n_memory() > 0)
                            .then(|| buffer.peek_memory(0).allocator().map(|allocator| allocator.memory_type()))
                            .flatten();
                        eprintln!("[bridge] PipeWire first source buffer bytes={bytes} memory={memory:?}");
                    }
                }
                Some(PadProbeData::Event(event)) => {
                    if let EventView::Caps(caps) = event.view() {
                        eprintln!("[bridge] PipeWire source caps: {}", caps.caps());
                    }
                }
                _ => (),
            }
            PadProbeReturn::Ok
        })
        .context("install PipeWire source diagnostics")?;

        Ok(Some(Self {
            source: counters,
            pulled: 0,
            copied: 0,
            last: (Instant::now(), [0; 4]),
        }))
    }

    pub(super) fn report(&mut self, final_report: bool) {
        let now = Instant::now();
        let (last, previous) = self.last;
        let elapsed = now.duration_since(last);
        if !final_report && elapsed < Duration::from_secs(1) {
            return;
        }
        let totals = [
            self.source.nonempty.load(Relaxed),
            self.source.empty.load(Relaxed),
            self.pulled,
            self.copied,
        ];
        let [source, empty, pulled, copied] = from_fn(|index| totals[index] - previous[index]);
        let millis = elapsed.as_millis();
        eprintln!(
            "[bridge] PipeWire {millis}ms: source={source} empty={empty} pulled={pulled} copied={copied}"
        );
        self.last = (now, totals);
    }
}
