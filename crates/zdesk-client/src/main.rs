use std::{io::Write, net::SocketAddr, path::PathBuf, time::Duration};

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use tokio::time::{Instant, timeout_at};
use zdesk_core::{
    identity::Identity,
    protocol::{Button, Input},
    rtc::{ClientSession, WorkspaceSession},
};

#[cfg(any(target_os = "linux", target_os = "android"))]
use zdesk_core::{identity::decode_certificate, tailscale::Node};

#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Identity {
        file: PathBuf,
    },
    Workspace {
        #[arg(long)]
        address: SocketAddr,
        #[arg(long)]
        identity: PathBuf,
        #[arg(long)]
        host_cert: PathBuf,
        #[arg(long)]
        tailscale_config: Option<PathBuf>,
        #[arg(long = "request", required = true)]
        requests: Vec<String>,
        #[arg(long)]
        hold: bool,
    },
    Test {
        #[arg(long)]
        address: SocketAddr,
        #[arg(long)]
        identity: PathBuf,
        #[arg(long)]
        host_cert: PathBuf,
        #[arg(long)]
        tailscale_config: Option<PathBuf>,
        /// Request a stream height such as 720, 1080, 1440 or 2160.
        #[arg(long, default_value_t = 0)]
        stream_height: u16,
        #[arg(long, default_value_t = 60)]
        frames: usize,
        #[arg(long, conflicts_with_all = ["frames", "hold_input"], value_parser = clap::value_parser!(u64).range(1..=120))]
        seconds: Option<u64>,
        #[arg(long)]
        h264: Option<PathBuf>,
        #[arg(long)]
        exercise_input: bool,
        #[arg(long)]
        hold_input: bool,
    },
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Identity { file } => println!("{}", Identity::load_or_generate(&file)?.public()),
        Command::Workspace {
            address,
            identity,
            host_cert,
            tailscale_config,
            requests,
            hold,
        } => {
            let identity = Identity::load(&identity)?;
            let profile =
                std::fs::read_to_string(host_cert).context("read host certificate or profile")?;
            #[cfg(any(target_os = "linux", target_os = "android"))]
            let tailnet = start_tailnet(tailscale_config).await?;
            #[cfg(any(target_os = "linux", target_os = "android"))]
            let mut session = if let Some(node) = &tailnet {
                let (stream, overlay) = node.open_session(address).await?;
                WorkspaceSession::connect_overlay(
                    stream,
                    &identity,
                    decode_certificate(&profile)?,
                    overlay,
                )
                .await?
            } else {
                WorkspaceSession::connect_profile(address, &identity, &profile).await?
            };
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            let mut session = {
                ensure!(
                    tailscale_config.is_none(),
                    "Embedded Tailscale is unavailable on this platform"
                );
                WorkspaceSession::connect_profile(address, &identity, &profile).await?
            };
            for request in requests {
                session.send(request.as_bytes()).await?;
                let reply = timeout_at(Instant::now() + Duration::from_secs(15), session.receive())
                    .await
                    .context("waiting for workspace reply")??;
                println!("{}", std::str::from_utf8(&reply)?);
            }
            if hold {
                std::io::stdout().flush()?;
                session.receive().await?;
                anyhow::bail!("unsolicited workspace record");
            }
            session.close().await?;
        }
        Command::Test {
            address,
            identity,
            host_cert,
            tailscale_config,
            stream_height,
            frames,
            seconds,
            h264,
            exercise_input,
            hold_input,
        } => {
            ensure!(frames > 0, "at least one frame is required");
            let identity = Identity::load(&identity)?;
            let profile =
                std::fs::read_to_string(host_cert).context("read host certificate or profile")?;
            let start = std::time::Instant::now();
            #[cfg(any(target_os = "linux", target_os = "android"))]
            let tailnet = start_tailnet(tailscale_config).await?;
            #[cfg(any(target_os = "linux", target_os = "android"))]
            let mut session = if let Some(node) = &tailnet {
                let (stream, overlay) = node.open_session(address).await?;
                ClientSession::connect_overlay_requested(
                    stream,
                    &identity,
                    decode_certificate(&profile)?,
                    overlay,
                    stream_height,
                )
                .await?
            } else {
                ClientSession::connect_profile_requested(
                    address,
                    &identity,
                    &profile,
                    stream_height,
                )
                .await?
            };
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            let mut session = {
                ensure!(
                    tailscale_config.is_none(),
                    "Embedded Tailscale is unavailable on this platform"
                );
                ClientSession::connect_profile_requested(
                    address,
                    &identity,
                    &profile,
                    stream_height,
                )
                .await?
            };
            let connected = start.elapsed();
            let mut output = h264.map(std::fs::File::create).transpose()?;
            let (mut bytes, mut idrs) = (0, 0);
            let mut first = None;
            let mut count = 0;
            let mut end = None;
            while seconds.is_some() || count < frames {
                let frame_deadline = Instant::now() + Duration::from_secs(8);
                let deadline = end.map_or(frame_deadline, |end: Instant| end.min(frame_deadline));
                let frame = match timeout_at(deadline, session.next_frame()).await {
                    Ok(frame) => frame?,
                    Err(_) if end == Some(deadline) => break,
                    Err(error) => return Err(error).context("waiting for desktop video"),
                };
                if count == 0 {
                    first = Some(start.elapsed());
                    end = seconds.map(|seconds| Instant::now() + Duration::from_secs(seconds));
                    if exercise_input {
                        for event in [
                            Input::Move { x: 32768, y: 32768 },
                            Input::Button {
                                button: Button::Left,
                                down: true,
                            },
                            Input::Button {
                                button: Button::Left,
                                down: false,
                            },
                            Input::Key {
                                code: 30,
                                down: true,
                            },
                            Input::Key {
                                code: 30,
                                down: false,
                            },
                            Input::Key {
                                code: 28,
                                down: true,
                            },
                            Input::Key {
                                code: 28,
                                down: false,
                            },
                        ] {
                            session.send_input(event).await?;
                        }
                    }
                }
                count += 1;
                bytes += frame.encoded.len();
                idrs += usize::from(frame.keyframe);
                if let Some(file) = output.as_mut() {
                    file.write_all(&frame.encoded)?;
                }
            }
            let format = session.format;
            let control = session.control;
            let connection_type = session.connection_type;
            #[cfg(any(target_os = "linux", target_os = "android"))]
            if let Some(node) = &tailnet {
                let observed = node.observed_path(address.ip()).await;
                println!("tailscale_path={observed:?}");
            }
            if hold_input {
                session
                    .send_input(Input::Key {
                        code: 42,
                        down: true,
                    })
                    .await?;
                session
                    .send_input(Input::Button {
                        button: Button::Left,
                        down: true,
                    })
                    .await?;
                std::future::pending::<()>().await;
            }
            session.close().await?;
            println!(
                "size={}x{} fps={} control={} frames={count} idr={idrs} bytes={bytes} connect_ms={} first_frame_ms={} elapsed_ms={} path={connection_type:?}",
                format.width,
                format.height,
                format.fps,
                control,
                connected.as_millis(),
                first.context("no video")?.as_millis(),
                start.elapsed().as_millis()
            );
        }
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "android"))]
async fn start_tailnet(path: Option<PathBuf>) -> Result<Option<std::sync::Arc<Node>>> {
    match path {
        Some(path) => Ok(Some(Node::start(path).await?)),
        None => Ok(None),
    }
}
