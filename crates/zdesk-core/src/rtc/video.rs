use std::{collections::HashMap, time::Duration};

use bytes::{Bytes, BytesMut};
use tokio::time::Instant;
use webrtc::rtp::{codecs::h264::H264Packet, packet::Packet, packetizer::Depacketizer};

pub(crate) const MAX_ACCESS_UNIT: usize = 2 * 1024 * 1024;
const REORDER_DELAY: Duration = Duration::from_millis(20);
const REORDER_PACKETS: usize = 128;

#[derive(Default)]
pub(super) struct Reorder {
    next: Option<u16>,
    pending: HashMap<u16, Packet>,
    gap: Option<Instant>,
}

impl Reorder {
    pub(super) fn push(&mut self, packet: Packet) {
        let sequence = packet.header.sequence_number;
        let next = *self.next.get_or_insert(sequence);
        if sequence.wrapping_sub(next) <= i16::MAX as u16 && self.pending.len() < REORDER_PACKETS {
            self.pending.entry(sequence).or_insert(packet);
        }
    }

    pub(super) fn pop(&mut self, now: Instant) -> Option<Packet> {
        let mut next = self.next?;
        if self.pending.is_empty() {
            return None;
        }
        if !self.pending.contains_key(&next) {
            let gap = *self.gap.get_or_insert(now);
            if now.duration_since(gap) < REORDER_DELAY && self.pending.len() < REORDER_PACKETS {
                return None;
            }
            next = *self
                .pending
                .keys()
                .min_by_key(|key| key.wrapping_sub(next))?;
        }
        self.gap = None;
        self.next = Some(next.wrapping_add(1));
        self.pending.remove(&next)
    }

    pub(super) fn wait(&self) -> Duration {
        self.gap.map_or(Duration::from_millis(500), |start| {
            REORDER_DELAY.saturating_sub(start.elapsed())
        })
    }
}

#[derive(Debug)]
pub struct Frame {
    pub encoded: Bytes,
    pub presentation_us: u64,
    pub capture_us: Option<u64>,
    pub keyframe: bool,
}

pub(super) struct Assembly {
    depacketizer: H264Packet,
    data: BytesMut,
    timestamp: Option<u32>,
    last_sequence: Option<u16>,
    last_complete: Option<u32>,
    time_ticks: u64,
    fragmented_bytes: usize,
    damaged: bool,
    need_keyframe: bool,
}

impl Default for Assembly {
    fn default() -> Self {
        Self {
            depacketizer: H264Packet::default(),
            data: BytesMut::new(),
            timestamp: None,
            last_sequence: None,
            last_complete: None,
            time_ticks: 0,
            fragmented_bytes: 0,
            damaged: false,
            need_keyframe: true,
        }
    }
}

impl Assembly {
    pub(super) fn needs_keyframe(&self) -> bool {
        self.need_keyframe
    }

    pub(super) fn discard_until_keyframe(&mut self) {
        self.need_keyframe = true;
    }

    pub(super) fn push(&mut self, packet: Packet) -> Option<Frame> {
        let header = packet.header;
        let mut discontinuity = false;
        if let Some(last) = self.last_sequence {
            let delta = header.sequence_number.wrapping_sub(last);
            if delta == 0 || delta > i16::MAX as u16 {
                return None;
            }
            discontinuity = delta != 1;
        }
        self.last_sequence = Some(header.sequence_number);
        if self.timestamp != Some(header.timestamp) {
            if self.timestamp.is_some() {
                self.need_keyframe = true;
            }
            self.timestamp = Some(header.timestamp);
            self.data.clear();
            self.depacketizer = H264Packet::default();
            self.fragmented_bytes = 0;
            self.damaged = false;
        }
        if discontinuity {
            self.damaged = true;
            self.need_keyframe = true;
        }
        if !self.damaged && self.append(&packet.payload).is_none() {
            self.damaged = true;
            self.need_keyframe = true;
        }
        if !header.marker {
            return None;
        }
        self.timestamp = None;
        if self.damaged || self.fragmented_bytes != 0 || self.data.is_empty() {
            self.need_keyframe = true;
            return None;
        }
        let keyframe = contains_nal(&self.data, 5);
        if self.need_keyframe
            && (!keyframe || !contains_nal(&self.data, 7) || !contains_nal(&self.data, 8))
        {
            return None;
        }
        self.need_keyframe = false;
        if let Some(last) = self.last_complete {
            self.time_ticks += u64::from(header.timestamp.wrapping_sub(last));
        }
        self.last_complete = Some(header.timestamp);
        Some(Frame {
            encoded: self.data.split().freeze(),
            presentation_us: self.time_ticks * 100 / 9,
            capture_us: None,
            keyframe,
        })
    }

    fn append(&mut self, payload: &Bytes) -> Option<()> {
        let kind = payload.first()? & 31;
        if kind == 24 && !valid_stap(payload) {
            return None;
        }
        if kind == 28 {
            let fragment = *payload.get(1)?;
            if payload.len() <= 2 || (fragment & 0x80 != 0) != (self.fragmented_bytes == 0) {
                return None;
            }
            self.fragmented_bytes += payload.len();
        } else if self.fragmented_bytes != 0 {
            return None;
        }
        if self.data.len() + self.fragmented_bytes + payload.len() > MAX_ACCESS_UNIT {
            return None;
        }
        let data = self.depacketizer.depacketize(payload).ok()?;
        if kind == 28 && payload[1] & 0x40 != 0 {
            self.fragmented_bytes = 0;
        }
        self.data.extend_from_slice(&data);
        Some(())
    }
}

fn valid_stap(payload: &[u8]) -> bool {
    let mut units = &payload[1..];
    while !units.is_empty() {
        let Some(size) = units.first_chunk::<2>() else {
            return false;
        };
        let count = usize::from(u16::from_be_bytes(*size));
        if count == 0 || units.len() < count + 2 {
            return false;
        }
        units = &units[count + 2..];
    }
    payload.len() > 1
}

fn contains_nal(data: &[u8], kind: u8) -> bool {
    data.windows(4)
        .any(|window| window[..3] == [0, 0, 1] && window[3] & 31 == kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use webrtc::rtp::header::Header;

    fn packet(sequence: u16, timestamp: u32, marker: bool, payload: &'static [u8]) -> Packet {
        Packet {
            header: Header {
                sequence_number: sequence,
                timestamp,
                marker,
                ..Default::default()
            },
            payload: Bytes::from_static(payload),
        }
    }

    #[test]
    fn malformed_aggregation_and_lost_fragment_wait_for_clean_keyframe() {
        let mut assembly = Assembly::default();
        assert!(
            assembly
                .push(packet(1, 0, true, &[24, 0, 1, 7, 0xff]))
                .is_none()
        );
        assert!(assembly.push(packet(2, 1, false, &[28, 0x85, 1])).is_none());
        assert!(assembly.push(packet(4, 1, true, &[28, 0x45, 1])).is_none());
        assert!(assembly.push(packet(5, 2, true, &[1, 1, 1])).is_none());
        let frame = assembly
            .push(packet(
                6,
                3,
                true,
                &[24, 0, 2, 7, 1, 0, 2, 8, 1, 0, 2, 5, 1],
            ))
            .unwrap();
        assert!(frame.keyframe);
        assert_eq!(frame.presentation_us, 0);
        assert_eq!(
            assembly
                .push(packet(7, 3003, true, &[1, 1, 1]))
                .unwrap()
                .presentation_us,
            33333
        );
    }

    #[test]
    fn reorder_handles_wraparound_and_bounds_gap_latency() {
        let now = Instant::now();
        let mut reorder = Reorder::default();
        reorder.push(packet(u16::MAX - 1, 0, false, &[]));
        assert_eq!(
            reorder.pop(now).unwrap().header.sequence_number,
            u16::MAX - 1
        );
        reorder.push(packet(0, 0, true, &[]));
        assert!(reorder.pop(now).is_none());
        reorder.push(packet(u16::MAX, 0, false, &[]));
        assert_eq!(reorder.pop(now).unwrap().header.sequence_number, u16::MAX);
        assert_eq!(reorder.pop(now).unwrap().header.sequence_number, 0);
        reorder.push(packet(2, 0, true, &[]));
        assert!(reorder.pop(now).is_none());
        assert_eq!(
            reorder
                .pop(now + REORDER_DELAY)
                .unwrap()
                .header
                .sequence_number,
            2
        );
    }
}
