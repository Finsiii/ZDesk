use anyhow::{Result, ensure};

use crate::protocol::VideoFormat;

const ATTRIBUTE: &str = "a=zdesk-video-height:";

pub(super) fn offer(mut sdp: String, height: u16) -> Result<String> {
    if height != 0 {
        ensure!(
            VideoFormat::at_height(height, 30).is_some(),
            "Unsupported stream resolution"
        );
        if !sdp.ends_with('\n') {
            sdp.push_str("\r\n");
        }
        sdp.push_str(&format!("{ATTRIBUTE}{height}\r\n"));
    }
    Ok(sdp)
}

pub(super) fn select(sdp: &str, default: VideoFormat) -> Result<VideoFormat> {
    let mut requested = sdp.lines().filter_map(|line| line.strip_prefix(ATTRIBUTE));
    let selected = match requested.next() {
        Some(height) => {
            ensure!(requested.next().is_none(), "Duplicate stream resolution");
            let height = height.parse::<u16>()?;
            VideoFormat::at_height(height, default.fps)
                .ok_or_else(|| anyhow::anyhow!("Unsupported stream resolution"))?
        }
        None => default,
    };
    if selected.is_large() && !accepts_large_video(sdp) {
        return Ok(VideoFormat::at_height(1080, default.fps).expect("1080p preset"));
    }
    selected.validate()
}

fn accepts_large_video(sdp: &str) -> bool {
    sdp.lines().any(|line| {
        line.starts_with("a=fmtp:")
            && line.split_once(' ').is_some_and(|(_, format)| {
                format.split(';').any(|parameter| {
                    parameter
                        .trim()
                        .strip_prefix("profile-level-id=")
                        .filter(|profile| profile.len() == 6)
                        .and_then(|profile| u32::from_str_radix(profile, 16).ok())
                        .is_some_and(|profile| profile & 0xff >= 0x33)
                })
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uhd_requires_an_explicit_decoder_level() {
        let default = VideoFormat::at_height(2160, 30).unwrap();
        let legacy = "a=fmtp:102 packetization-mode=1;profile-level-id=42e02a\r\n";
        let capable = "a=fmtp:102 packetization-mode=1; profile-level-id=42e033\r\n";
        assert_eq!(select(legacy, default).unwrap().height, 1080);
        let requested = offer(capable.into(), 2160).unwrap();
        assert_eq!(select(&requested, default).unwrap(), default);
        assert!(select(&offer(requested, 720).unwrap(), default).is_err());
    }
}
