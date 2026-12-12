use std::net::SocketAddr;

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};

use crate::{identity::decode_certificate, rtc::private_address};

const PREFIX: &str = "zdesk://lan/v1/";
const MAX_LINK_BYTES: usize = 12 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LanLink {
    address: SocketAddr,
    certificate: String,
}

impl LanLink {
    pub fn new(address: SocketAddr, certificate: String) -> Result<Self> {
        ensure!(
            private_address(address.ip()) && address.port() != 0,
            "the connection link needs a private host address and port"
        );
        decode_certificate(&certificate)?;
        Ok(Self {
            address,
            certificate,
        })
    }

    pub fn parse(link: &str) -> Result<Self> {
        ensure!(link.len() <= MAX_LINK_BYTES, "connection link is too long");
        let payload = link
            .strip_prefix(PREFIX)
            .context("invalid LAN link prefix")?;
        let bytes = URL_SAFE_NO_PAD.decode(payload)?;
        let link: Self = serde_json::from_slice(&bytes)?;
        Self::new(link.address, link.certificate)
    }

    pub fn encode(&self) -> Result<String> {
        let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(self)?);
        ensure!(
            PREFIX.len() + payload.len() <= MAX_LINK_BYTES,
            "connection link is too long"
        );
        Ok(format!("{PREFIX}{payload}"))
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn certificate(&self) -> &str {
        &self.certificate
    }
}
