use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::thread::{Builder, JoinHandle};
use std::time::Duration;

use anyhow::{Context, Error, Result, bail, ensure};
use ashpd::Error as PortalError;
use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::{PersistMode, ResponseError, Session};
use ashpd::zbus::Connection;
use bridge_common::prepare_cancelled;
use futures_util::StreamExt;
use tokio::runtime::Builder as RuntimeBuilder;
use tokio::select;
use tokio::sync::oneshot::{Receiver, Sender, channel};
use tokio::time::timeout;

pub(super) struct PortalStream {
    pub remote: OwnedFd,
    pub node: u32,
    pub serial: Option<u64>,
}

pub(super) struct PortalSession {
    stop: Option<Sender<()>>,
    worker: Option<JoinHandle<()>>,
    closed: Arc<AtomicBool>,
}

impl PortalSession {
    pub(super) fn open(prepare_state: Option<&AtomicU32>) -> Result<(Self, PortalStream)> {
        if prepare_cancelled(prepare_state) {
            return Err(cancelled());
        }
        let runtime = RuntimeBuilder::new_current_thread()
            .enable_all()
            .build()
            .context("build Portal runtime")?;
        let (ready, stream) = sync_channel(1);
        let (stop, stopped) = channel();
        let closed = Arc::new(AtomicBool::new(false));
        let worker_closed = Arc::clone(&closed);
        let worker = Builder::new()
            .name("bridge-portal".into())
            .spawn(move || {
                runtime.block_on(run(ready, stopped, &worker_closed));
                worker_closed.store(true, Ordering::Release);
            })
            .context("start Portal worker")?;
        let session = Self {
            stop: Some(stop),
            worker: Some(worker),
            closed,
        };
        loop {
            if prepare_cancelled(prepare_state) {
                return Err(cancelled());
            }
            match stream.recv_timeout(Duration::from_millis(25)) {
                Ok(stream) => return Ok((session, stream?)),
                Err(RecvTimeoutError::Timeout) => {}
                Err(error) => return Err(error).context("Portal worker exited before reporting a result"),
            }
        }
    }

    pub(super) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
}

impl Drop for PortalSession {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

pub(super) fn was_cancelled(error: &Error) -> bool {
    matches!(
        error.downcast_ref(),
        Some(PortalError::Response(ResponseError::Cancelled))
    )
}

fn cancelled() -> Error {
    PortalError::Response(ResponseError::Cancelled).into()
}

async fn run(ready: SyncSender<Result<PortalStream>>, mut stop: Receiver<()>, closed: &AtomicBool) {
    let connection = select! {
        biased;
        _ = &mut stop => return,
        result = timeout(Duration::from_secs(10), Connection::session()) => result,
    };
    let connection = match connection
        .context("timed out connecting to session D-Bus")
        .and_then(|result| result.context("connect to session D-Bus"))
    {
        Ok(connection) => connection,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let result = run_session(&connection, &ready, &mut stop, closed).await;
    let _ = timeout(Duration::from_secs(2), connection.close()).await;
    if let Err(error) = result {
        let _ = ready.send(Err(error));
    }
}

async fn run_session(
    connection: &Connection,
    ready: &SyncSender<Result<PortalStream>>,
    stop: &mut Receiver<()>,
    closed: &AtomicBool,
) -> Result<()> {
    let prepare = async {
        let portal = Screencast::with_connection(connection.clone())
            .await
            .context("find ScreenCast Portal")?;
        let session = portal
            .create_session(Default::default())
            .await
            .context("create ScreenCast session")?;
        Ok::<_, Error>((portal, session))
    };
    let (portal, session) = select! {
        biased;
        _ = &mut *stop => return Err(cancelled()),
        result = timeout(Duration::from_secs(10), prepare) => {
            result.context("timed out creating ScreenCast session")??
        },
    };
    let result = authorize(&portal, &session, ready, stop, closed).await;
    let _ = timeout(Duration::from_secs(2), session.close()).await;
    result
}

async fn authorize(
    portal: &Screencast,
    session: &Session<Screencast>,
    ready: &SyncSender<Result<PortalStream>>,
    stop: &mut Receiver<()>,
    closed: &AtomicBool,
) -> Result<()> {
    let signals = select! {
        biased;
        _ = &mut *stop => return Err(cancelled()),
        result = timeout(Duration::from_secs(5), session.receive_closed()) => {
            result.context("timed out subscribing to ScreenCast session closure")?
                .context("subscribe to ScreenCast session closure")?
        },
    };
    let mut signals = Box::pin(signals);
    let stream = select! {
        biased;
        _ = &mut *stop => return Err(cancelled()),
        _ = signals.next() => return Err(cancelled()),
        result = timeout(Duration::from_secs(120), select_source(portal, session)) => {
            result.context("timed out waiting for Portal selection")??
        },
    };
    if ready.send(Ok(stream)).is_ok() {
        select! {
            _ = signals.next() => closed.store(true, Ordering::Release),
            _ = stop => {},
        }
    }
    Ok(())
}

async fn select_source(portal: &Screencast, session: &Session<Screencast>) -> Result<PortalStream> {
    let sources = portal
        .available_source_types()
        .await
        .context("query available capture sources")?
        & (SourceType::MONITOR | SourceType::WINDOW);
    ensure!(
        !sources.is_empty(),
        "Portal offers neither monitor nor window capture"
    );
    let mut options = SelectSourcesOptions::default()
        .set_sources(sources)
        .set_multiple(false);
    if portal.version() >= 2
        && portal
            .available_cursor_modes()
            .await?
            .contains(CursorMode::EMBEDDED)
    {
        options = options.set_cursor_mode(CursorMode::EMBEDDED);
    }
    if portal.version() >= 4 {
        options = options.set_persist_mode(PersistMode::DoNot);
    }
    portal
        .select_sources(session, options)
        .await?
        .response()
        .context("select capture sources")?;
    let streams = portal
        .start(session, None, Default::default())
        .await?
        .response()
        .context("start ScreenCast session")?;
    let [stream] = streams.streams() else {
        bail!(
            "expected one ScreenCast stream, got {}",
            streams.streams().len()
        );
    };
    let node = stream.pipe_wire_node_id();
    let serial = stream.pipewire_serial();
    ensure!(
        node != u32::MAX || serial.is_some(),
        "Portal returned no PipeWire target"
    );
    let remote = portal
        .open_pipe_wire_remote(session, Default::default())
        .await
        .context("open Portal PipeWire remote")?;
    Ok(PortalStream {
        remote,
        node,
        serial,
    })
}
