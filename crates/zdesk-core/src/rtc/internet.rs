use std::net::{Ipv4Addr, SocketAddrV4};

use anyhow::{Context, Result, ensure};
use rustls::pki_types::CertificateDer;
use serde::Deserialize;
use webrtc::ice_transport::ice_server::RTCIceServer;

use crate::identity::decode_certificate;

pub const MAX_PROFILE_BYTES: usize = 8192;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientProfile {
    pub host_certificate: String,
    pub internet: Internet,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Internet {
    pub rendezvous_certificate: String,
    pub ice: IceOptions,
}

#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IceOptions {
    pub stun: Option<SocketAddrV4>,
    pub turn: Option<TurnOptions>,
    #[serde(default)]
    pub relay_only: bool,
    #[serde(default)]
    pub trusted_private_addresses: Vec<Ipv4Addr>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnOptions {
    pub server: SocketAddrV4,
    pub username: String,
    pub password: String,
    pub relay_address: Ipv4Addr,
    pub min_port: u16,
    pub max_port: u16,
}

impl ClientProfile {
    pub fn parse(text: &str) -> Result<Self> {
        ensure!(
            text.len() <= MAX_PROFILE_BYTES,
            "connection profile exceeds limit"
        );
        serde_json::from_str(text).context("invalid Internet connection profile")
    }
}

impl Internet {
    pub fn parse(text: &str) -> Result<Self> {
        ensure!(
            text.len() <= MAX_PROFILE_BYTES,
            "host profile exceeds limit"
        );
        let profile: Self = serde_json::from_str(text).context("invalid host Internet profile")?;
        Ok(profile)
    }

    pub fn pin(&self) -> Result<CertificateDer<'static>> {
        self.ice.validate()?;
        decode_certificate(&self.rendezvous_certificate).context("invalid rendezvous certificate")
    }
}

impl IceOptions {
    fn validate(&self) -> Result<()> {
        ensure!(
            !self.relay_only || self.turn.is_some(),
            "relay-only mode requires TURN"
        );
        ensure!(
            self.trusted_private_addresses.len() <= 8
                && self
                    .trusted_private_addresses
                    .iter()
                    .all(Ipv4Addr::is_private),
            "use up to eight explicitly approved private IPv4 addresses"
        );
        if let Some(stun) = self.stun {
            ensure!(
                (stun.ip().is_private() || public_ipv4(*stun.ip())) && stun.port() != 0,
                "invalid STUN address"
            );
        }
        if let Some(turn) = &self.turn {
            ensure!(
                (turn.server.ip().is_private() || public_ipv4(*turn.server.ip()))
                    && turn.server.port() != 0
                    && (turn.relay_address.is_private() || public_ipv4(turn.relay_address))
                    && (1024..=turn.max_port).contains(&turn.min_port)
                    && (1..=255).contains(&turn.username.len())
                    && (16..=255).contains(&turn.password.len()),
                "invalid TURN address, port range or credentials"
            );
        }
        Ok(())
    }

    pub(super) fn servers(&self) -> Vec<RTCIceServer> {
        let mut servers = Vec::new();
        if let Some(address) = self.stun {
            servers.push(RTCIceServer {
                urls: vec![format!("stun:{address}")],
                ..Default::default()
            });
        }
        if let Some(turn) = &self.turn {
            servers.push(RTCIceServer {
                urls: vec![format!("turn:{}?transport=udp", turn.server)],
                username: turn.username.clone(),
                credential: turn.password.clone(),
            });
        }
        servers
    }

    pub(super) fn validate_sdp(&self, sdp: &str) -> Result<String> {
        let mut count = 0;
        let mut retained = 0;
        let mut filtered = String::with_capacity(sdp.len());
        for line in sdp.lines() {
            if let Some(candidate) = line.strip_prefix("a=candidate:") {
                count += 1;
                ensure!(count <= 24, "too many Internet ICE candidates");
                if !self.allowed_candidate(candidate) {
                    continue;
                }
                retained += 1;
            }
            filtered.push_str(line);
            filtered.push_str("\r\n");
        }
        ensure!(
            retained != 0,
            "peer advertised no permitted Internet candidate"
        );
        Ok(filtered)
    }

    fn allowed_candidate(&self, line: &str) -> bool {
        let mut fields = line.split_ascii_whitespace();
        let (
            Some(foundation),
            Some("1"),
            Some("udp" | "UDP"),
            Some(priority),
            Some(ip),
            Some(port),
            Some("typ"),
            Some(kind),
        ) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        )
        else {
            return false;
        };
        if foundation.is_empty() || foundation.len() > 32 || priority.parse::<u32>().is_err() {
            return false;
        }
        let (Ok(ip), Ok(port)) = (ip.parse::<Ipv4Addr>(), port.parse::<u16>()) else {
            return false;
        };
        match kind {
            "host" | "srflx" => self.allows_direct(ip, port),
            "relay" => self.is_relay(ip, port),
            _ => false,
        }
    }

    pub(super) fn is_relay(&self, ip: Ipv4Addr, port: u16) -> bool {
        self.turn.as_ref().is_some_and(|turn| {
            ip == turn.relay_address && (turn.min_port..=turn.max_port).contains(&port)
        })
    }

    pub(super) fn allows_direct(&self, ip: Ipv4Addr, port: u16) -> bool {
        !self.relay_only
            && port >= 1024
            && (public_ipv4(ip) || self.trusted_private_addresses.contains(&ip))
    }
}

fn public_ipv4(ip: Ipv4Addr) -> bool {
    !matches!(
        ip.octets(),
        [0 | 10 | 127 | 224..=255, ..]
            | [100, 64..=127, ..]
            | [169, 254, ..]
            | [172, 16..=31, ..]
            | [192, 0, 0 | 2, _]
            | [192, 88, 99, _]
            | [192, 168, ..]
            | [198, 18 | 19, ..]
            | [198, 51, 100, _]
            | [203, 0, 113, _]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_expected_relay_and_explicitly_approved_private_addresses_survive() {
        let options = IceOptions {
            trusted_private_addresses: vec!["10.9.1.4".parse().unwrap()],
            turn: Some(TurnOptions {
                server: "10.9.1.2:3478".parse().unwrap(),
                username: "test-user".into(),
                password: "test-password-012".into(),
                relay_address: "10.9.1.2".parse().unwrap(),
                min_port: 40000,
                max_port: 40200,
            }),
            ..Default::default()
        };
        let sdp = concat!(
            "a=candidate:1 1 udp 100 10.9.1.4 40100 typ host\r\n",
            "a=candidate:2 1 udp 100 10.9.1.5 40100 typ host\r\n",
            "a=candidate:3 1 udp 100 10.9.1.2 40100 typ relay\r\n",
            "a=candidate:4 1 udp 100 10.9.1.2 40201 typ relay\r\n",
            "a=candidate:5 1 udp 100 127.0.0.1 40100 typ srflx\r\n",
            "a=candidate:6 1 udp 100 100.64.0.2 40100 typ srflx\r\n",
            "a=candidate:7 1 udp 100 192.168.0.1 443 typ host\r\n"
        );
        let filtered = options.validate_sdp(sdp).unwrap();
        assert!(filtered.contains("candidate:1 "));
        assert!(filtered.contains("candidate:3 "));
        assert_eq!(filtered.lines().count(), 2);
        assert!(IceOptions::default().validate_sdp(sdp).is_err());
    }
}
