use std::{
    any::Any,
    net::{IpAddr, SocketAddr},
    sync::Arc,
};

use anyhow::{Result, ensure};
use async_trait::async_trait;
use webrtc::{
    api::setting_engine::SettingEngine,
    ice::{
        udp_mux::{UDPMux, UDPMuxDefault, UDPMuxParams},
        udp_network::UDPNetwork,
    },
};
use webrtc_util::{
    Conn, Result as IoResult,
    vnet::{interface::Interface, net::Net},
};

type Socket = Arc<dyn Conn + Send + Sync>;

pub struct OverlayTransport {
    local: SocketAddr,
    remote: IpAddr,
    socket: Socket,
}

impl OverlayTransport {
    pub fn new(remote: IpAddr, socket: Socket) -> Result<Self> {
        let local = socket.local_addr()?;
        ensure!(
            local.is_ipv4()
                && remote.is_ipv4()
                && local.port() != 0
                && !local.ip().is_unspecified()
                && !remote.is_unspecified()
                && !local.ip().is_multicast()
                && !remote.is_multicast()
                && local.ip() != remote,
            "overlay requires distinct IPv4 peers and a bound media port"
        );
        Ok(Self {
            local,
            remote,
            socket,
        })
    }

    pub(super) fn local_ip(&self) -> IpAddr {
        self.local.ip()
    }

    pub(super) fn remote_ip(&self) -> IpAddr {
        self.remote
    }

    pub(super) fn configure(self, settings: &mut SettingEngine) -> Result<OverlayMux> {
        // ICE gathers only the injected address. The mux owns all packet I/O.
        let interface = Interface::new(
            "overlay".into(),
            vec![Interface::convert(self.local, None)?],
        );
        settings.set_vnet(Some(Arc::new(Net::Ifs(vec![interface]))));
        let mux = UDPMuxDefault::new(UDPMuxParams::new(SharedSocket(Arc::clone(&self.socket))));
        settings.set_udp_network(UDPNetwork::Muxed(mux.clone()));
        Ok(OverlayMux {
            mux,
            socket: self.socket,
        })
    }
}

pub(super) struct OverlayMux {
    mux: Arc<UDPMuxDefault>,
    socket: Socket,
}

impl OverlayMux {
    pub(super) async fn close(self) {
        if let Err(error) = self.mux.close().await {
            tracing::debug!(%error, "overlay ICE mux shutdown");
        }
        if let Err(error) = self.socket.close().await {
            tracing::debug!(%error, "overlay media socket shutdown");
        }
    }
}

struct SharedSocket(Socket);

#[async_trait]
impl Conn for SharedSocket {
    async fn connect(&self, addr: SocketAddr) -> IoResult<()> {
        self.0.connect(addr).await
    }
    async fn recv(&self, buf: &mut [u8]) -> IoResult<usize> {
        self.0.recv(buf).await
    }
    async fn recv_from(&self, buf: &mut [u8]) -> IoResult<(usize, SocketAddr)> {
        self.0.recv_from(buf).await
    }
    async fn send(&self, buf: &[u8]) -> IoResult<usize> {
        self.0.send(buf).await
    }
    async fn send_to(&self, buf: &[u8], target: SocketAddr) -> IoResult<usize> {
        self.0.send_to(buf, target).await
    }
    fn local_addr(&self) -> IoResult<SocketAddr> {
        self.0.local_addr()
    }
    fn remote_addr(&self) -> Option<SocketAddr> {
        self.0.remote_addr()
    }
    async fn close(&self) -> IoResult<()> {
        self.0.close().await
    }
    fn as_any(&self) -> &(dyn Any + Send + Sync) {
        self
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::{sync::Arc, time::Duration};

    use anyhow::{Result, ensure};
    use tokio::{net::UdpSocket, time::timeout};

    use crate::{
        identity::{Identity, decode_certificate},
        rtc::{ConnectionType, OverlayTransport, WorkspaceAccess, WorkspaceSession},
        signaling::{SessionGrant, SignalingServer, WorkspaceTrust},
    };

    #[tokio::test]
    async fn authenticated_workspace_uses_injected_ice_addresses_and_datagrams() -> Result<()> {
        let host = Identity::generate()?;
        let client = Identity::generate()?;
        let pin = decode_certificate(&host.public())?;
        let access = WorkspaceAccess {
            metrics: true,
            ..Default::default()
        };
        let server = SignalingServer::with_workspace(
            &host,
            vec![],
            vec![WorkspaceTrust {
                certificate: decode_certificate(&client.public())?,
                access,
            }],
        )?;
        let host_udp = Arc::new(UdpSocket::bind("127.11.0.2:0").await?);
        let client_udp = Arc::new(UdpSocket::bind("127.11.0.3:0").await?);
        let host_overlay = OverlayTransport::new(client_udp.local_addr()?.ip(), host_udp)?;
        let client_overlay = OverlayTransport::new(host_overlay.local_ip(), client_udp)?;
        let (server_wire, client_wire) = tokio::io::duplex(64 * 1024);
        let accept = async {
            let (tls, grant) = server.accept_session_stream(server_wire).await?;
            ensure!(
                grant == SessionGrant::Workspace { access },
                "incorrect overlay grant"
            );
            WorkspaceSession::accept_overlay(tls, access, host_overlay).await
        };
        let connect = WorkspaceSession::connect_overlay(client_wire, &client, pin, client_overlay);
        let (mut host, mut client) = timeout(Duration::from_secs(15), async {
            tokio::try_join!(accept, connect)
        })
        .await??;
        assert_eq!(host.connection_type, ConnectionType::Tailscale);
        assert_eq!(client.connection_type, ConnectionType::Tailscale);
        assert_eq!(client.access, access);
        client.send(b"workspace request").await?;
        assert_eq!(
            timeout(Duration::from_secs(3), host.receive()).await??,
            b"workspace request"[..]
        );
        host.send(b"workspace response").await?;
        assert_eq!(
            timeout(Duration::from_secs(3), client.receive()).await??,
            b"workspace response"[..]
        );
        client.close().await?;
        host.close().await
    }
}
