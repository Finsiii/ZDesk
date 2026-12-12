use std::{
    collections::HashMap,
    net::SocketAddr,
    path::Path,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, TryRecvError, TrySendError, sync_channel},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use tokio::{
    runtime::Runtime,
    sync::{mpsc, watch},
};
use zdesk_core::{
    identity::{Identity, decode_certificate},
    protocol::{Button, HostStats, Input, VideoFormat},
    rendezvous::retry_delay,
    rtc::{AudioPacket, ClientProfile, ClientSession, ConnectionType, Frame},
};

use crate::{
    connection::{Provider, Selection},
    workspace,
};

const MAX_SESSIONS: usize = 4;
const MAX_DECODER_WAIT: Duration = Duration::from_millis(40);
const LENGTH_MASK: u64 = (1 << 22) - 1;
const KEYFRAME_FLAG: u64 = 1 << 22;
pub(crate) const AUDIO_LENGTH_MASK: i64 = (1 << 11) - 1;

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum State {
    Connecting,
    Reconnecting,
    Connected {
        format: VideoFormat,
        control: bool,
        connect_ms: u64,
        connection_type: ConnectionType,
        generation: u32,
        audio: bool,
        #[serde(skip)]
        host_stats: watch::Receiver<Option<HostStats>>,
    },
    Closed,
    Failed {
        message: String,
    },
}

pub(crate) struct Session {
    state: Mutex<State>,
    provider: Provider,
    frames: Mutex<Receiver<Frame>>,
    audio: Mutex<Receiver<AudioPacket>>,
    audio_stalled: AtomicBool,
    input: mpsc::Sender<Input>,
    stop: watch::Sender<bool>,
    received: AtomicU64,
    dropped: AtomicU64,
    bytes: AtomicU64,
    rtt_us: AtomicU64,
}

static RUNTIME: OnceLock<Runtime> = OnceLock::new();
static SESSIONS: OnceLock<Mutex<HashMap<i64, Handle>>> = OnceLock::new();
static NEXT_ID: AtomicI64 = AtomicI64::new(1);

pub(crate) enum Handle {
    Desktop(Arc<Session>),
    Workspace(Arc<workspace::Session>),
}

fn sessions() -> &'static Mutex<HashMap<i64, Handle>> {
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn insert(session: Handle) -> Result<i64> {
    let mut sessions = sessions()
        .lock()
        .map_err(|_| anyhow::anyhow!("Session registry unavailable"))?;
    ensure!(sessions.len() < MAX_SESSIONS, "Too many open sessions");
    let handle = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    sessions.insert(handle, session);
    Ok(handle)
}

pub(crate) fn get(handle: i64) -> Option<Arc<Session>> {
    match sessions().lock().ok()?.get(&handle)? {
        Handle::Desktop(session) => Some(Arc::clone(session)),
        Handle::Workspace(_) => None,
    }
}

pub(crate) fn get_workspace(handle: i64) -> Option<Arc<workspace::Session>> {
    match sessions().lock().ok()?.get(&handle)? {
        Handle::Desktop(_) => None,
        Handle::Workspace(session) => Some(Arc::clone(session)),
    }
}

pub(crate) fn details(handle: i64) -> Option<String> {
    sessions()
        .lock()
        .ok()?
        .get(&handle)
        .and_then(|session| match session {
            Handle::Desktop(session) => session.details(),
            Handle::Workspace(session) => session.details(),
        })
}

pub(crate) fn close(handle: i64) {
    if let Ok(mut sessions) = sessions().lock()
        && let Some(session) = sessions.remove(&handle)
    {
        match session {
            Handle::Desktop(session) => session.stop.send_replace(true),
            Handle::Workspace(session) => session.stop.send_replace(true),
        };
    }
}

pub(crate) fn endpoint(
    identity: &Path,
    address: &str,
    profile: &str,
    selection: Selection,
) -> Result<(Identity, SocketAddr, String, Provider)> {
    let provider = Provider::select(selection, profile)?;
    let address: SocketAddr = address
        .trim()
        .parse()
        .context("Enter a numeric IP address and port")?;
    let profile = profile.trim();
    if provider == Provider::Rendezvous {
        ClientProfile::parse(profile)?.internet.pin()?;
    } else {
        decode_certificate(profile).context("Invalid host certificate")?;
    }
    let identity = Identity::load_or_generate(identity).context("Open device identity")?;
    Ok((identity, address, profile.to_owned(), provider))
}

pub(crate) fn runtime() -> Result<&'static Runtime> {
    if RUNTIME.get().is_none() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("zdesk-network")
            .enable_all()
            .build()?;
        let _ = RUNTIME.set(runtime);
    }
    RUNTIME.get().context("Network runtime unavailable")
}

pub(crate) fn open(
    identity: &Path,
    address: &str,
    profile: &str,
    selection: Selection,
) -> Result<i64> {
    let (identity, address, profile, provider) = endpoint(identity, address, profile, selection)?;
    let internet = provider == Provider::Rendezvous;
    let runtime = runtime()?;
    let (stop, mut stopped) = watch::channel(false);
    let (input, mut events) = mpsc::channel(64);
    let (output, frames) = sync_channel(3);
    let (audio_output, audio) = sync_channel(6);
    let session = Arc::new(Session {
        state: Mutex::new(State::Connecting),
        provider,
        frames: Mutex::new(frames),
        audio: Mutex::new(audio),
        audio_stalled: AtomicBool::new(false),
        input,
        stop,
        received: AtomicU64::new(0),
        dropped: AtomicU64::new(0),
        bytes: AtomicU64::new(0),
        rtt_us: AtomicU64::new(0),
    });
    let handle = insert(Handle::Desktop(Arc::clone(&session)))?;
    runtime.spawn(async move {
        let mut generation = 0u32;
        let mut attempts = 0u32;
        loop {
            let started = Instant::now();
            let connected = tokio::select! {
                _ = stopped.changed() => break,
                result = ClientSession::connect_profile(address, &identity, &profile) => result,
            };
            let mut peer = match connected {
                Ok(peer) => peer,
                Err(error) if generation == 0 || attempts >= 5 => {
                    session.fail(error);
                    return;
                }
                Err(_) => {
                    if !wait_to_reconnect(&mut stopped, attempts).await {
                        break;
                    }
                    attempts += 1;
                    continue;
                }
            };
            attempts = 0;
            generation = generation.wrapping_add(1).max(1);
            session.audio_stalled.store(false, Ordering::Relaxed);
            session.update(State::Connected {
                format: peer.format,
                control: peer.control,
                connect_ms: started.elapsed().as_millis() as u64,
                connection_type: peer.connection_type,
                generation,
                audio: peer.audio,
                host_stats: peer.subscribe_stats(),
            });
            let result = session
                .run_media(&mut peer, &output, &audio_output, &mut events, &mut stopped)
                .await;
            if result.is_err() && internet {
                session.update(State::Reconnecting);
                while events.try_recv().is_ok() {}
                if let Ok(frames) = session.frames.lock() {
                    while frames.try_recv().is_ok() {}
                }
                if let Ok(audio) = session.audio.lock() {
                    while audio.try_recv().is_ok() {}
                }
                session.received.store(0, Ordering::Relaxed);
                session.dropped.store(0, Ordering::Relaxed);
                session.bytes.store(0, Ordering::Relaxed);
                session.rtt_us.store(0, Ordering::Relaxed);
            }
            if let Err(error) = peer.close().await {
                tracing::debug!(%error, "client network cleanup");
            }
            match result {
                Ok(()) => break,
                Err(error) if !internet => {
                    session.fail(error);
                    return;
                }
                Err(_) if !wait_to_reconnect(&mut stopped, attempts).await => break,
                Err(_) => attempts += 1,
            }
        }
        session.update(State::Closed);
    });
    Ok(handle)
}

async fn wait_to_reconnect(stopped: &mut watch::Receiver<bool>, attempt: u32) -> bool {
    tokio::select! {
        biased;
        _ = stopped.changed() => false,
        _ = tokio::time::sleep(retry_delay(attempt)) => true,
    }
}

impl Session {
    async fn run_media(
        &self,
        peer: &mut ClientSession,
        output: &std::sync::mpsc::SyncSender<Frame>,
        audio_output: &std::sync::mpsc::SyncSender<AudioPacket>,
        events: &mut mpsc::Receiver<Input>,
        stopped: &mut watch::Receiver<bool>,
    ) -> Result<()> {
        let mut wait_for_keyframe = false;
        let mut statistics = tokio::time::interval(Duration::from_secs(2));
        let mut audio = peer.take_audio();
        let mut last_audio = None;
        statistics.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _ = stopped.changed() => break Ok(()),
                input = events.recv() => {
                    let Some(input) = input else { break Ok(()) };
                    if let Err(error) = peer.send_input(input).await {
                        break Err(error);
                    }
                }
                _ = statistics.tick() => {
                    if let Some(rtt) = peer.round_trip_time().await {
                        self.rtt_us.store((rtt.as_micros() as u64).max(1), Ordering::Relaxed);
                    }
                    if audio.is_some() && last_audio.is_some_and(|last: Instant| last.elapsed() >= Duration::from_secs(5)) {
                        audio = None;
                        self.audio_stalled.store(true, Ordering::Relaxed);
                    }
                }
                packet = async {
                    match &mut audio {
                        Some(packets) => packets.recv().await,
                        None => std::future::pending().await,
                    }
                } => match packet {
                    Some(packet) => {
                        last_audio = Some(Instant::now());
                        let _ = audio_output.try_send(packet);
                    }
                    None => {
                        audio = None;
                        self.audio_stalled.store(true, Ordering::Relaxed);
                    }
                },
                frame = peer.next_frame() => {
                    let frame = match frame {
                        Ok(frame) => frame,
                        Err(error) => break Err(error),
                    };
                    if audio.is_some() {
                        last_audio.get_or_insert_with(Instant::now);
                    }
                    self.received.fetch_add(1, Ordering::Relaxed);
                    self.bytes.fetch_add(frame.encoded.len() as u64, Ordering::Relaxed);
                    if wait_for_keyframe && !frame.keyframe {
                        self.dropped.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    match output.try_send(frame) {
                        Ok(()) => wait_for_keyframe = false,
                        Err(TrySendError::Full(_)) => {
                            self.dropped.fetch_add(1, Ordering::Relaxed);
                            wait_for_keyframe = true;
                        }
                        Err(TrySendError::Disconnected(_)) => break Ok(()),
                    }
                }
            }
        }
    }
    fn update(&self, state: State) {
        if let Ok(mut current) = self.state.lock() {
            *current = state;
        }
    }

    fn fail(&self, error: anyhow::Error) {
        self.update(State::Failed {
            message: format!("{error:#}"),
        });
    }

    pub(crate) fn details(&self) -> Option<String> {
        let state = self.state.lock().ok()?;
        let mut details = serde_json::to_value(&*state).ok()?;
        details["provider"] = serde_json::to_value(self.provider).ok()?;
        if let State::Connected { host_stats, .. } = &*state
            && let Some(stats) = host_stats.borrow().as_ref()
        {
            details["host_stats"] = serde_json::to_value(stats).ok()?;
        }
        details["frames"] = self.received.load(Ordering::Relaxed).into();
        details["dropped"] = self.dropped.load(Ordering::Relaxed).into();
        details["bytes"] = self.bytes.load(Ordering::Relaxed).into();
        let rtt = self.rtt_us.load(Ordering::Relaxed);
        if rtt != 0 {
            details["rtt_us"] = rtt.into();
        }
        Some(details.to_string())
    }

    pub(crate) fn record(&self, kind: i32, a: i32, b: i32) -> bool {
        let input = match kind {
            0 if (0..=65535).contains(&a) && (0..=65535).contains(&b) => Input::Move {
                x: a as u16,
                y: b as u16,
            },
            1..=3 if (0..=1).contains(&a) => Input::Button {
                button: [Button::Left, Button::Middle, Button::Right][kind as usize - 1],
                down: a != 0,
            },
            4 if (-8..=8).contains(&a) && (-8..=8).contains(&b) => Input::Scroll {
                x: a as i8,
                y: b as i8,
            },
            5 if (1..=247).contains(&a) && (0..=1).contains(&b) => Input::Key {
                code: a as u16,
                down: b != 0,
            },
            6 => Input::Release,
            7 if (-2048..=2048).contains(&a) && (-2048..=2048).contains(&b) => Input::Relative {
                x: a as i16,
                y: b as i16,
            },
            _ => return false,
        };
        let Ok(state) = self.state.lock() else {
            return false;
        };
        if !matches!(*state, State::Connected { control: true, .. }) {
            return false;
        }
        if self.input.try_send(input).is_err() {
            self.stop.send_replace(true);
            return false;
        }
        true
    }

    pub(crate) fn next_frame(&self, wait_ms: u32) -> Result<Option<Frame>, ()> {
        if self
            .state
            .lock()
            .is_ok_and(|state| matches!(*state, State::Reconnecting))
        {
            return Err(());
        }
        let Ok(queue) = self.frames.lock() else {
            return Err(());
        };
        if wait_ms == 0 {
            match queue.try_recv() {
                Ok(frame) => Ok(Some(frame)),
                Err(TryRecvError::Empty) => Ok(None),
                Err(TryRecvError::Disconnected) => Err(()),
            }
        } else {
            match queue
                .recv_timeout(Duration::from_millis(u64::from(wait_ms)).min(MAX_DECODER_WAIT))
            {
                Ok(frame) => Ok(Some(frame)),
                Err(RecvTimeoutError::Timeout) => Ok(None),
                Err(RecvTimeoutError::Disconnected) => Err(()),
            }
        }
    }

    pub(crate) fn frame(&self, destination: &mut [u8], wait_ms: u32) -> i64 {
        let frame = match self.next_frame(wait_ms) {
            Ok(Some(frame)) => frame,
            Ok(None) => return 0,
            Err(()) => return -1,
        };
        let size = frame.encoded.len();
        let Some(destination) = destination.get_mut(..size) else {
            return -2;
        };
        destination.copy_from_slice(&frame.encoded);
        debug_assert!(size as u64 <= LENGTH_MASK);
        let metadata = (frame.presentation_us << 23)
            | if frame.keyframe { KEYFRAME_FLAG } else { 0 }
            | size as u64;
        metadata as i64
    }

    pub(crate) fn audio_packet(&self, destination: &mut [u8], wait_ms: u32) -> i64 {
        if self.audio_stalled.load(Ordering::Relaxed)
            || !self
                .state
                .lock()
                .is_ok_and(|state| matches!(*state, State::Connected { audio: true, .. }))
        {
            return -1;
        }
        let Ok(queue) = self.audio.lock() else {
            return -1;
        };
        let packet = if wait_ms == 0 {
            match queue.try_recv() {
                Ok(packet) => packet,
                Err(TryRecvError::Empty) => return 0,
                Err(TryRecvError::Disconnected) => return -1,
            }
        } else {
            match queue
                .recv_timeout(Duration::from_millis(u64::from(wait_ms)).min(MAX_DECODER_WAIT))
            {
                Ok(packet) => packet,
                Err(RecvTimeoutError::Timeout) => return 0,
                Err(RecvTimeoutError::Disconnected) => return -1,
            }
        };
        let size = packet.encoded.len();
        let Some(destination) = destination.get_mut(..size) else {
            return -2;
        };
        destination.copy_from_slice(&packet.encoded);
        debug_assert!(size as i64 <= AUDIO_LENGTH_MASK);
        (packet.presentation_us as i64) << 11 | size as i64
    }
}
