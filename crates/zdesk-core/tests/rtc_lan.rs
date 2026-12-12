use std::time::Duration;

use anyhow::{Context, Result};
use bytes::Bytes;
use tokio::{net::TcpListener, time::timeout};
use zdesk_core::{
    identity::{Identity, decode_certificate},
    protocol::{HostStats, VideoFormat},
    rtc::{ClientSession, HostSession},
    signaling::{SignalingServer, Trust},
};

fn sample() -> HostStats {
    HostStats {
        capture_backend: "wayland-portal".into(),
        encoder: "x264enc".into(),
        profile: "balanced".into(),
        startup_ms: 30,
        fps_limit: 30,
        target_kbps: 3000,
        frames: 50,
        skipped_frames: 10,
        bytes: 100_000,
        elapsed_ms: 2000,
    }
}

#[test]
fn host_stats_fit_the_sctp_limit_and_reject_invalid_reports() -> Result<()> {
    let stats = HostStats {
        frames: u64::MAX,
        skipped_frames: u64::MAX,
        bytes: u64::MAX,
        elapsed_ms: u64::MAX,
        ..sample()
    };
    let record = stats.encode()?;
    assert!(record.len() <= 256);
    assert_eq!(HostStats::decode(&record)?, stats);
    assert!(HostStats::decode(&[b' '; 257]).is_err());
    assert!(
        HostStats {
            fps_limit: 61,
            ..sample()
        }
        .encode()
        .is_err()
    );
    assert!(
        HostStats {
            encoder: "/private/path".into(),
            ..sample()
        }
        .encode()
        .is_err()
    );
    Ok(())
}

async fn paired_lan_session() -> Result<(HostSession, ClientSession)> {
    paired_lan_session_with_audio(false).await
}

async fn paired_lan_session_with_audio(audio: bool) -> Result<(HostSession, ClientSession)> {
    let host = Identity::generate()?;
    let client = Identity::generate()?;
    let pin = decode_certificate(&host.public())?;
    let server = SignalingServer::new(
        &host,
        vec![Trust {
            certificate: decode_certificate(&client.public())?,
            control: false,
        }],
    )?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let accept = async {
        let (socket, _) = listener.accept().await?;
        let (tls, control) = server.accept(socket).await?;
        HostSession::accept_with_audio(
            tls,
            VideoFormat {
                width: 960,
                height: 540,
                fps: 30,
            },
            control,
            audio,
        )
        .await
    };
    timeout(Duration::from_secs(15), async {
        tokio::try_join!(accept, ClientSession::connect(address, &client, pin))
    })
    .await?
}

#[tokio::test]
async fn audio_track_requires_host_grant() -> Result<()> {
    let (host, mut client) = paired_lan_session().await?;
    assert!(!host.has_audio());
    assert!(!client.audio);
    assert!(client.take_audio().is_none());
    assert!(
        host.send_audio(Bytes::from_static(&[0xf8, 0xff, 0xfe]))
            .await
            .is_err()
    );
    client.close().await
}

#[tokio::test]
async fn granted_opus_payload_reaches_the_paired_viewer() -> Result<()> {
    let (host, mut client) = paired_lan_session_with_audio(true).await?;
    assert!(host.has_audio());
    assert!(client.audio);
    let mut packets = client.take_audio().context("audio track not available")?;
    assert!(client.take_audio().is_none());
    assert!(host.send_audio(Bytes::new()).await.is_err());
    assert!(host.send_audio(Bytes::from(vec![0; 1276])).await.is_err());
    let silence = Bytes::from_static(&[0xf8, 0xff, 0xfe]);
    let received = timeout(Duration::from_secs(3), async {
        let mut interval = tokio::time::interval(Duration::from_millis(60));
        let mut samples = Vec::with_capacity(2);
        loop {
            tokio::select! {
                sample = packets.recv() => {
                    samples.push(sample.context("audio queue closed")?);
                    if samples.len() == 2 {
                        break Ok::<_, anyhow::Error>(samples);
                    }
                }
                _ = interval.tick() => host.send_audio_with_gap(silence.clone(), 2).await?,
            }
        }
    })
    .await??;
    assert_eq!(received[0].encoded, silence);
    assert_eq!(received[1].encoded, silence);
    assert_eq!(received[0].presentation_us, 0);
    assert_eq!(received[1].presentation_us, 60_000);
    client.close().await
}

#[tokio::test]
async fn audio_and_fragmented_video_preserve_the_same_capture_clock() -> Result<()> {
    let (mut host, mut client) = paired_lan_session_with_audio(true).await?;
    let mut audio = client.take_audio().context("missing negotiated audio")?;
    let mut idr = vec![0, 0, 0, 1, 0x67, 9, 0, 0, 0, 1, 0x68, 1, 0, 0, 0, 1, 0x65];
    idr.extend([0x55; 1400]);
    let idr = Bytes::from(idr);
    let silence = Bytes::from_static(&[0xf8, 0xff, 0xfe]);
    let (mut video_stamp, mut audio_stamp) = (None, None);
    let mut retry = tokio::time::interval(Duration::from_millis(100));
    timeout(Duration::from_secs(3), async {
        while video_stamp.is_none() || audio_stamp.is_none() {
            tokio::select! {
                frame = client.next_frame(), if video_stamp.is_none() => video_stamp = Some(frame?.capture_us),
                packet = audio.recv(), if audio_stamp.is_none() => {
                    audio_stamp = Some(packet.context("missing audio packet")?.capture_us);
                }
                _ = retry.tick() => {
                    host.send_frame_at(idr.clone(), Duration::from_millis(100), Some(500_000)).await?;
                    host.send_audio_at(silence.clone(), 0, Some(520_000)).await?;
                }
            }
        }
        Ok::<_, anyhow::Error>(())
    }).await??;
    assert_eq!(video_stamp, Some(Some(500_000)));
    assert_eq!(audio_stamp, Some(Some(520_000)));
    client.close().await
}

#[tokio::test]
async fn paired_viewer_receives_stats_over_the_authenticated_lan_session() -> Result<()> {
    let (host, client) = paired_lan_session().await?;
    assert!(!client.control);
    let mut received = client.subscribe_stats();
    assert!(received.borrow().is_none());
    let sample = sample();
    timeout(Duration::from_secs(5), async {
        let mut retry = tokio::time::interval(Duration::from_millis(100));
        loop {
            tokio::select! {
                result = received.changed() => {
                    result?;
                    assert_eq!(received.borrow().as_ref(), Some(&sample));
                    break;
                }
                _ = retry.tick() => host.send_stats(&sample),
            }
        }
        Ok::<_, anyhow::Error>(())
    })
    .await??;
    client.close().await
}

#[tokio::test]
async fn rtp_presentation_uses_the_current_frames_interval() -> Result<()> {
    let (mut host, mut client) = paired_lan_session().await?;
    let mut idr = vec![0, 0, 0, 1, 0x67, 9, 0, 0, 0, 1, 0x68, 1, 0, 0, 0, 1, 0x65];
    idr.extend([0x55; 1400]);
    let idr = Bytes::from(idr);
    let initial = timeout(Duration::from_secs(3), async {
        let mut retry = tokio::time::interval(Duration::from_millis(200));
        loop {
            tokio::select! {
                frame = client.next_frame() => break frame,
                _ = retry.tick() => {
                    host.send_frame(idr.clone(), Duration::from_millis(10)).await?;
                }
            }
        }
    })
    .await
    .context("waiting for initial IDR")??;
    assert!(initial.keyframe);
    assert_eq!(initial.presentation_us, 0);
    let delta = Bytes::from_static(&[0, 0, 0, 1, 0x41, 0x55, 0x55]);
    for (access_unit, nanos, presentation_us) in [
        (delta.clone(), 33_333_333, 33_322),
        (delta.clone(), 16_666_667, 50_000),
        (delta, 200_000_000, 250_000),
    ] {
        host.send_frame(access_unit, Duration::from_nanos(nanos))
            .await?;
        let received = timeout(Duration::from_secs(3), client.next_frame())
            .await
            .context("waiting for delta frame")??;
        assert_eq!(received.presentation_us, presentation_us);
    }
    client.close().await
}
