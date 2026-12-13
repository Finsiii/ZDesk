use std::{
    collections::HashMap,
    future::{Future, pending},
    net::SocketAddr,
    path::Path,
    pin::Pin,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, TryRecvError, TrySendError, sync_channel},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use tokio::{runtime::Runtime, sync::watch};
use zdesk_core::{
    identity::{Identity, decode_certificate},
    input_queue::InputQueue,
    protocol::{Button, HostStats, Input, VideoFormat},
    rtc::{AudioPacket, ClientProfile, ClientSession, ConnectionType, Frame},
};

use crate::{
    connection::{Provider, Route, Selection, config_path},
    recovery::Recovery,
    workspace,
};

const MAX_SESSIONS: usize = 4;
const MAX_DECODER_WAIT: Duration = Duration::from_millis(40);
const LENGTH_MASK: u64 = (1 << 22) - 1;
const KEYFRAME_FLAG: u64 = 1 << 22;
const CAPTURE_TIME_FLAG: u64 = 1 << 61;
const CAPTURE_TIME_MAX: u64 = (1 << 38) - 1;
const PLAYOUT_BUFFER: Duration = Duration::from_millis(100);
const MAX_PLAYOUT_DELAY: Duration = Duration::from_millis(160);
#[cfg(any(target_os = "android", test))]
const VIDEO_SAMPLE_INTERVAL: Duration = Duration::from_secs(2);
#[cfg(any(target_os = "android", test))]
const VIDEO_REFRESH_COOLDOWN: Duration = Duration::from_secs(45);
pub(crate) const AUDIO_LENGTH_MASK: i64 = (1 << 11) - 1;

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum State {
    Connecting,
    Reconnecting {
        attempt: u32,
    },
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
    overlay_path: Mutex<Option<&'static str>>,
    frames: Mutex<Receiver<Frame>>,
    audio: Mutex<Receiver<AudioPacket>>,
    audio_stalled: AtomicBool,
    playout: Mutex<Playout>,
    input: InputQueue,
    stop: watch::Sender<bool>,
    #[cfg(any(target_os = "android", test))]
    stream_height: watch::Sender<u16>,
    #[cfg(any(target_os = "android", test))]
    video_recovery: Mutex<VideoRecovery>,
    received: AtomicU64,
    dropped: AtomicU64,
    bytes: AtomicU64,
    rtt_us: AtomicU64,
}

static RUNTIME: OnceLock<std::io::Result<Runtime>> = OnceLock::new();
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
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .thread_name("zdesk-network")
                .enable_all()
                .build()
        })
        .as_ref()
        .map_err(|error| anyhow::anyhow!("Network runtime unavailable: {error}"))
}

pub(crate) fn open(
    identity: &Path,
    address: &str,
    profile: &str,
    selection: Selection,
) -> Result<i64> {
    open_requested(identity, address, profile, selection, 0)
}

pub(crate) fn open_requested(
    identity: &Path,
    address: &str,
    profile: &str,
    selection: Selection,
    height: u16,
) -> Result<i64> {
    ensure!(
        height == 0 || VideoFormat::at_height(height, 30).is_some(),
        "Unsupported stream resolution"
    );
    let config = config_path(identity);
    let (identity, address, profile, provider) = endpoint(identity, address, profile, selection)?;
    let runtime = runtime()?;
    let (stop, mut stopped) = watch::channel(false);
    let (stream_height, mut resolution) = watch::channel(height);
    let (output, frames) = sync_channel(3);
    let (audio_output, audio) = sync_channel(6);
    let session = Arc::new(Session {
        state: Mutex::new(State::Connecting),
        provider,
        overlay_path: Mutex::new(None),
        frames: Mutex::new(frames),
        audio: Mutex::new(audio),
        audio_stalled: AtomicBool::new(false),
        playout: Mutex::new(Playout::default()),
        input: InputQueue::default(),
        stop,
        #[cfg(any(target_os = "android", test))]
        stream_height,
        #[cfg(any(target_os = "android", test))]
        video_recovery: Mutex::default(),
        received: AtomicU64::new(0),
        dropped: AtomicU64::new(0),
        bytes: AtomicU64::new(0),
        rtt_us: AtomicU64::new(0),
    });
    let handle = insert(Handle::Desktop(Arc::clone(&session)))?;
    runtime.spawn(async move {
        #[cfg(not(any(target_os = "android", test)))]
        let _stream_height = stream_height;
        let mut route: Option<Route> = None;
        let mut generation = 0u32;
        let mut recovery = Recovery::new();
        loop {
            if generation != 0 || recovery.attempt != 0 || !recovery.is_online() {
                session.update(State::Reconnecting { attempt: recovery.attempt });
            }
            if !recovery.wait_online(&mut stopped).await {
                break;
            }
            let started = Instant::now();
            let height = *resolution.borrow_and_update();
            let connect = async {
                let active = match &mut route {
                    Some(active) => active,
                    vacant => vacant.insert(Route::start(provider, address, config.clone()).await?),
                };
                active.desktop(&identity, &profile, height, recovery.fast_dial()).await
            };
            let connected = tokio::select! {
                _ = stopped.changed() => break,
                result = recovery.connect(connect) => result,
            };
            let mut peer = match connected {
                Ok(peer) => peer,
                Err(error) if !recovery.should_retry(provider, generation, &error) => {
                    session.fail(error);
                    if let Some(active) = route.take() {
                        active.finish(false);
                    }
                    return;
                }
                Err(_) => {
                    if !recovery.retry_route(provider, &mut route, &mut stopped).await {
                        break;
                    }
                    continue;
                }
            };
            let Some(active) = route.as_ref() else { break };
            recovery.attempt = 0;
            generation = generation.wrapping_add(1).max(1);
            if let Ok(mut playout) = session.playout.lock() {
                *playout = Playout::default();
            }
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
            let result = tokio::select! {
                biased;
                _ = resolution.changed() => None,
                _ = recovery.lost_connection() => Some(Err(std::io::Error::from(std::io::ErrorKind::NetworkUnreachable).into())),
                result = session.run_media(&mut peer, &output, &audio_output, &mut stopped, active) => Some(result),
            };
            if result.as_ref().is_none_or(Result::is_err) {
                session.update(State::Reconnecting { attempt: 0 });
                session.input.clear();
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
                if let Ok(mut path) = session.overlay_path.lock() {
                    *path = None;
                }
            }
            if let Err(error) = peer.close().await {
                tracing::debug!(%error, "client network cleanup");
            }
            if let Some(result) = result
                && (result.is_ok() || !recovery.next_attempt(&mut stopped).await)
            {
                break;
            }
        }
        if let Some(active) = route {
            active.finish(generation != 0 && *stopped.borrow());
        }
        session.update(State::Closed);
    });
    Ok(handle)
}

impl Session {
    #[cfg(any(target_os = "android", test))]
    pub(crate) fn refresh_stalled_video(&self, generation: u32, rendered: u64) -> bool {
        let Ok(state) = self.state.lock() else {
            return false;
        };
        let State::Connected {
            generation: active,
            host_stats,
            ..
        } = &*state
        else {
            return false;
        };
        if generation != *active {
            return false;
        }
        let host_frames = host_stats.borrow().as_ref().map_or(0, |stats| stats.frames);
        if !self.video_recovery.lock().is_ok_and(|mut recovery| {
            recovery.observe(VideoSample {
                generation,
                host_frames,
                received: self.received.load(Ordering::Relaxed),
                rendered,
                at: Instant::now(),
            })
        }) {
            return false;
        }
        self.stream_height.send_modify(|_| {});
        true
    }

    #[cfg(any(target_os = "android", test))]
    pub(crate) fn set_stream_height(&self, height: u16) -> bool {
        if height != 0 && VideoFormat::at_height(height, 30).is_none() {
            return false;
        }
        self.stream_height.send_if_modified(|current| {
            let changed = *current != height;
            *current = height;
            changed
        })
    }

    async fn run_media(
        &self,
        peer: &mut ClientSession,
        output: &std::sync::mpsc::SyncSender<Frame>,
        audio_output: &std::sync::mpsc::SyncSender<AudioPacket>,
        stopped: &mut watch::Receiver<bool>,
        route: &Route,
    ) -> Result<()> {
        let mut wait_for_keyframe = false;
        let mut statistics = tokio::time::interval(Duration::from_secs(2));
        let mut audio = peer.take_audio();
        let mut last_audio = None;
        type Diagnostics = (Option<&'static str>, Option<Duration>);
        let mut sample: Option<Pin<Box<dyn Future<Output = Diagnostics> + Send + '_>>> = None;
        statistics.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _ = stopped.changed() => break Ok(()),
                diagnostics = async {
                    match sample.as_mut() {
                        Some(sample) => sample.await,
                        None => pending().await,
                    }
                } => {
                    sample = None;
                    let (path, rtt) = diagnostics;
                    if self.provider == Provider::Tailscale
                        && let Ok(mut current) = self.overlay_path.lock()
                    {
                        *current = path;
                    }
                    self.rtt_us.store(rtt.map_or(0, |rtt| (rtt.as_micros() as u64).max(1)), Ordering::Relaxed);
                }
                input = self.input.recv() => {
                    let input = input?;
                    if let Err(error) = peer.send_input(input).await {
                        break Err(error);
                    }
                }
                _ = statistics.tick() => {
                    if sample.is_none() {
                        let rtt = peer.round_trip_time();
                        let path = async {
                            if self.provider == Provider::Tailscale {
                                route.observed_path().await
                            } else {
                                None
                            }
                        };
                        sample = Some(Box::pin(async move { tokio::join!(path, rtt) }));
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
                            peer.request_keyframe();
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
        if let Some(path) = self.overlay_path.lock().ok().and_then(|path| *path) {
            details["tailscale_path"] = path.into();
        }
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
        if !self.input.push(input) {
            self.stop.send_replace(true);
            return false;
        }
        true
    }

    pub(crate) fn next_frame(&self, wait_ms: u32) -> Result<Option<Frame>, ()> {
        if self
            .state
            .lock()
            .is_ok_and(|state| matches!(*state, State::Reconnecting { .. }))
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

    pub(crate) fn frame(
        &self,
        destination: &mut [u8],
        wait_ms: u32,
        use_capture_clock: bool,
    ) -> i64 {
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
        let metadata = pack_media_time(
            frame.presentation_us,
            frame.capture_us.filter(|_| use_capture_clock),
            23,
        ) | if frame.keyframe { KEYFRAME_FLAG } else { 0 }
            | size as u64;
        metadata as i64
    }

    pub(crate) fn audio_packet(
        &self,
        destination: &mut [u8],
        wait_ms: u32,
        use_capture_clock: bool,
    ) -> i64 {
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
        (pack_media_time(
            packet.presentation_us,
            packet.capture_us.filter(|_| use_capture_clock),
            11,
        ) | size as u64) as i64
    }

    pub(crate) fn playout_delay_us(&self, capture_us: u64) -> u32 {
        if capture_us > CAPTURE_TIME_MAX {
            return 0;
        }
        self.playout.lock().map_or(0, |mut playout| {
            playout.delay(capture_us, Instant::now()).as_micros() as u32
        })
    }
}

fn pack_media_time(rtp_us: u64, capture_us: Option<u64>, shift: u32) -> u64 {
    capture_us.map_or(rtp_us << shift, |timestamp| {
        CAPTURE_TIME_FLAG | (timestamp << shift)
    })
}

#[cfg(any(target_os = "android", test))]
#[derive(Clone, Copy)]
struct VideoSample {
    generation: u32,
    host_frames: u64,
    received: u64,
    rendered: u64,
    at: Instant,
}

#[cfg(any(target_os = "android", test))]
#[derive(Default)]
struct VideoRecovery {
    sample: Option<VideoSample>,
    bad_windows: u8,
    last_refresh: Option<Instant>,
}

#[cfg(any(target_os = "android", test))]
impl VideoRecovery {
    fn observe(&mut self, sample: VideoSample) -> bool {
        let Some(previous) = self
            .sample
            .filter(|previous| previous.generation == sample.generation)
        else {
            self.sample = Some(sample);
            self.bad_windows = 0;
            return false;
        };
        if sample.at.duration_since(previous.at) < VIDEO_SAMPLE_INTERVAL {
            return false;
        }
        self.sample = Some(sample);
        let offered =
            sample
                .received
                .saturating_sub(previous.received)
                .max(if previous.host_frames == 0 {
                    0
                } else {
                    sample.host_frames.saturating_sub(previous.host_frames)
                });
        let rendered = sample.rendered.saturating_sub(previous.rendered);
        if offered < 16 || rendered.saturating_mul(3) > offered {
            self.bad_windows = 0;
            return false;
        }
        self.bad_windows = self.bad_windows.saturating_add(1);
        if self.bad_windows < 2
            || self
                .last_refresh
                .is_some_and(|last| sample.at.duration_since(last) < VIDEO_REFRESH_COOLDOWN)
        {
            return false;
        }
        self.bad_windows = 0;
        self.last_refresh = Some(sample.at);
        true
    }
}

#[derive(Default)]
struct Playout {
    anchor: Option<(u64, Instant)>,
}

impl Playout {
    fn delay(&mut self, capture_us: u64, now: Instant) -> Duration {
        let (first_us, local) = *self
            .anchor
            .get_or_insert((capture_us, now + PLAYOUT_BUFFER));
        let offset = Duration::from_micros(capture_us.abs_diff(first_us));
        let target = if capture_us >= first_us {
            local.checked_add(offset)
        } else {
            local.checked_sub(offset)
        };
        target
            .map(|target| target.saturating_duration_since(now))
            .filter(|delay| *delay <= MAX_PLAYOUT_DELAY)
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zdesk_core::{
        rtc::HostSession,
        signaling::{SignalingServer, Trust},
    };

    #[test]
    fn video_recovery_ignores_idle_and_limits_refreshes_across_generations() {
        let mut recovery = VideoRecovery::default();
        let now = Instant::now();
        let mut sample = |generation, seconds, host_frames, received, rendered| {
            recovery.observe(VideoSample {
                generation,
                at: now + Duration::from_secs(seconds),
                host_frames,
                received,
                rendered,
            })
        };
        assert!(!sample(1, 0, 0, 0, 0));
        assert!(!sample(1, 2, 4, 4, 4));
        assert!(!sample(1, 4, 8, 8, 8));
        assert!(!sample(1, 6, 68, 23, 13));
        assert!(sample(1, 8, 128, 30, 18));
        assert!(!sample(2, 12, 40, 40, 15));
        assert!(!sample(2, 14, 100, 100, 18));
        assert!(!sample(2, 16, 160, 160, 21));
        assert!(sample(2, 54, 1_300, 1_300, 50));
    }

    #[test]
    fn playout_pairs_capture_times_and_bounds_scheduling() {
        let start = Instant::now();
        let mut playout = Playout::default();
        assert_eq!(playout.delay(30_000, start), Duration::from_millis(100));
        assert_eq!(playout.delay(10_000, start), Duration::from_millis(80));
        assert_eq!(
            playout.delay(50_000, start + Duration::from_millis(20)),
            Duration::from_millis(100)
        );
        assert_eq!(playout.delay(400_000, start), Duration::ZERO);
    }

    #[tokio::test]
    async fn authenticated_lan_session_reopens_after_the_host_closes_its_peer() -> Result<()> {
        let client = Identity::generate()?;
        let host = Identity::generate()?;
        let server = SignalingServer::new(
            &host,
            vec![Trust {
                certificate: decode_certificate(&client.public())?,
                control: false,
            }],
        )?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let identity_path = std::env::temp_dir().join(format!(
            "zdesk-lan-reconnect-{}-{}.identity",
            std::process::id(),
            address.port()
        ));
        client.write_new(&identity_path)?;
        let opened = open(
            &identity_path,
            &address.to_string(),
            &host.public(),
            Selection::NativeLan,
        );
        std::fs::remove_file(identity_path)?;
        let handle = opened?;
        let result = async {
            let format = VideoFormat {
                width: 960,
                height: 540,
                fps: 30,
            };
            let accept = || async {
                let (socket, _) = listener.accept().await?;
                let (tls, control) = server.accept(socket).await?;
                HostSession::accept(tls, format, control).await
            };
            let wait_generation = |expected| async move {
                loop {
                    let state = details(handle).context("client session disappeared")?;
                    let state: serde_json::Value = serde_json::from_str(&state)?;
                    if state["generation"] == expected
                        && state["rtt_us"].as_u64().is_some_and(|rtt| rtt > 0)
                    {
                        return Ok(());
                    }
                    ensure!(
                        state["state"] != "failed",
                        "LAN session closed: {}",
                        state["message"]
                    );
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            let (peer, _) = tokio::try_join!(accept(), wait_generation(1))?;
            drop(peer);
            let (_peer, _) = tokio::try_join!(accept(), wait_generation(2))?;
            assert!(
                get(handle)
                    .context("client session disappeared")?
                    .set_stream_height(720)
            );
            let (resized, _) = tokio::try_join!(accept(), wait_generation(3))?;
            assert_eq!(resized.format.height, 720);
            let session = get(handle).context("client session disappeared")?;
            *session.video_recovery.lock().unwrap() = VideoRecovery {
                sample: Some(VideoSample {
                    generation: 3,
                    host_frames: 0,
                    received: 0,
                    rendered: 0,
                    at: Instant::now() - VIDEO_SAMPLE_INTERVAL,
                }),
                bad_windows: 1,
                last_refresh: None,
            };
            session.received.store(40, Ordering::Relaxed);
            assert!(!session.refresh_stalled_video(2, 0));
            assert!(session.refresh_stalled_video(3, 0));
            let (refreshed, _) = tokio::try_join!(accept(), wait_generation(4))?;
            assert_eq!(refreshed.format, resized.format);
            Ok::<_, anyhow::Error>(())
        };
        let outcome = tokio::time::timeout(Duration::from_secs(10), result).await;
        close(handle);
        outcome?
    }

    #[test]
    fn burst_of_absolute_motion_keeps_the_session_open() {
        let (stop, stopped) = watch::channel(false);
        let (_frames_out, frames) = sync_channel(3);
        let (_audio_out, audio) = sync_channel(6);
        let (_stats_out, host_stats) = watch::channel(None);
        let session = Session {
            state: Mutex::new(State::Connected {
                format: VideoFormat {
                    width: 960,
                    height: 540,
                    fps: 30,
                },
                control: true,
                connect_ms: 0,
                connection_type: ConnectionType::Tailscale,
                generation: 1,
                audio: false,
                host_stats,
            }),
            provider: Provider::Tailscale,
            overlay_path: Mutex::new(None),
            frames: Mutex::new(frames),
            audio: Mutex::new(audio),
            audio_stalled: Default::default(),
            playout: Mutex::default(),
            input: InputQueue::default(),
            stop,
            stream_height: watch::channel(0).0,
            video_recovery: Mutex::default(),
            received: Default::default(),
            dropped: Default::default(),
            bytes: Default::default(),
            rtt_us: Default::default(),
        };
        for x in 0..512 {
            assert!(session.record(0, x, 0), "move {x} was rejected");
        }
        assert!(session.record(1, 1, 0));
        assert!(!*stopped.borrow());
    }
}
