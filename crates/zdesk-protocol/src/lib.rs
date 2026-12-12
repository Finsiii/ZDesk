use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const REVISION: u16 = 1;
pub const MAX_SIGNAL_BYTES: usize = 64 * 1024;
pub const INPUT_CHANNEL: &str = "zdesk-input-v1";
pub const MAX_DATA_BYTES: usize = 256;
pub const STATS_CHANNEL: &str = "zdesk-stats-v1";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Input {
    Move { x: u16, y: u16 },
    Relative { x: i16, y: i16 },
    Button { button: Button, down: bool },
    Scroll { x: i8, y: i8 },
    Key { code: u16, down: bool },
    Release,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    Left,
    Middle,
    Right,
}

impl Input {
    pub fn encode(self) -> Result<Vec<u8>> {
        self.validate()?;
        Ok(serde_json::to_vec(&self)?)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() <= MAX_DATA_BYTES, "input message exceeds limit");
        let message: Self = serde_json::from_slice(bytes)?;
        message.validate()?;
        Ok(message)
    }

    fn validate(self) -> Result<()> {
        match self {
            Self::Key { code, .. } => ensure!((1..=247).contains(&code), "invalid key code"),
            Self::Relative { x, y } => ensure!(
                x.abs_diff(0) <= 2048 && y.abs_diff(0) <= 2048,
                "invalid pointer delta"
            ),
            Self::Scroll { x, y } => {
                ensure!(x.abs_diff(0) <= 8 && y.abs_diff(0) <= 8, "invalid scroll")
            }
            _ => {}
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HostStats {
    pub capture_backend: String,
    pub encoder: String,
    pub profile: String,
    pub startup_ms: u64,
    pub fps_limit: u16,
    pub target_kbps: u32,
    pub frames: u64,
    pub skipped_frames: u64,
    pub bytes: u64,
    pub elapsed_ms: u64,
}

// Keep reports within the same SCTP message limit as input.
#[derive(Deserialize, Serialize)]
struct StatsRecord<'a>(&'a str, &'a str, &'a str, u64, u16, u32, u64, u64, u64, u64);

impl HostStats {
    pub fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let record = serde_json::to_vec(&StatsRecord(
            &self.capture_backend,
            &self.encoder,
            &self.profile,
            self.startup_ms,
            self.fps_limit,
            self.target_kbps,
            self.frames,
            self.skipped_frames,
            self.bytes,
            self.elapsed_ms,
        ))?;
        ensure!(record.len() <= MAX_DATA_BYTES, "host stats exceed limit");
        Ok(record)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() <= MAX_DATA_BYTES, "host stats exceed limit");
        let StatsRecord(
            backend,
            encoder,
            profile,
            startup_ms,
            fps_limit,
            target_kbps,
            frames,
            skipped_frames,
            bytes,
            elapsed_ms,
        ) = serde_json::from_slice(bytes)?;
        let stats = Self {
            capture_backend: backend.into(),
            encoder: encoder.into(),
            profile: profile.into(),
            startup_ms,
            fps_limit,
            target_kbps,
            frames,
            skipped_frames,
            bytes,
            elapsed_ms,
        };
        stats.validate()?;
        Ok(stats)
    }

    fn validate(&self) -> Result<()> {
        for id in [&self.capture_backend, &self.encoder, &self.profile] {
            ensure!(
                (1..=24).contains(&id.len())
                    && id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte)),
                "invalid host stats identifier"
            );
        }
        ensure!((1..=60).contains(&self.fps_limit), "invalid FPS limit");
        ensure!(
            (250..=30_000).contains(&self.target_kbps),
            "invalid bitrate target"
        );
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Offer {
    pub revision: u16,
    pub sdp: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VideoFormat {
    pub width: u16,
    pub height: u16,
    pub fps: u16,
}

impl VideoFormat {
    pub fn at_height(height: u16, fps: u16) -> Option<Self> {
        let width = match height {
            540 => 960,
            720 => 1280,
            1080 => 1920,
            1440 => 2560,
            2160 => 3840,
            _ => return None,
        };
        Some(Self {
            width,
            height,
            fps: if height > 1080 { fps.min(30) } else { fps },
        })
    }

    pub fn is_large(self) -> bool {
        self.width > 1920 || self.height > 1080
    }

    pub fn validate(self) -> Result<Self> {
        ensure!(
            (64..=3840).contains(&self.width) && self.width.is_multiple_of(2),
            "invalid width"
        );
        ensure!(
            (64..=2160).contains(&self.height) && self.height.is_multiple_of(2),
            "invalid height"
        );
        ensure!((1..=60).contains(&self.fps), "invalid frame rate");
        Ok(self)
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub revision: u16,
    pub sdp: String,
    pub format: VideoFormat,
    pub control: bool,
}

pub async fn read<T: DeserializeOwned>(stream: &mut (impl AsyncRead + Unpin)) -> Result<T> {
    let count = stream.read_u32().await? as usize;
    ensure!(
        (1..=MAX_SIGNAL_BYTES).contains(&count),
        "invalid signaling record size"
    );
    let mut payload = vec![0; count];
    stream.read_exact(&mut payload).await?;
    Ok(serde_json::from_slice(&payload)?)
}

pub async fn write<T: Serialize>(stream: &mut (impl AsyncWrite + Unpin), value: &T) -> Result<()> {
    let payload = serde_json::to_vec(value)?;
    ensure!(
        payload.len() <= MAX_SIGNAL_BYTES,
        "signaling record exceeds limit"
    );
    stream.write_u32(payload.len() as u32).await?;
    stream.write_all(&payload).await?;
    stream.flush().await?;
    Ok(())
}
