use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use ring::digest::{SHA256, digest};
use rustls::pki_types::CertificateDer;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{Mutex, Semaphore, oneshot},
    task::JoinSet,
    time::timeout,
};
use tokio_rustls::{client, server};

use crate::{
    identity::Identity,
    signaling::{self, HANDSHAKE_TIMEOUT, SignalingServer, Trust},
};

const ALPN: &[u8] = b"zdesk-rendezvous/1";
const REGISTER: u8 = 1;
const JOIN: u8 = 2;
const REGISTERED: u8 = 3;
const MATCHED: u8 = 4;
const UNAVAILABLE: u8 = 5;
const OFFLINE: u8 = 6;
const IDLE_REGISTRATION: Duration = Duration::from_secs(120);
const MAX_TUNNEL_BYTES: u64 = 512 * 1024;
const MAX_CONNECTIONS: usize = 128;

type HostId = [u8; 32];
type Outer = server::TlsStream<TcpStream>;
pub type Tunnel = client::TlsStream<TcpStream>;

pub struct Route {
    pub host: CertificateDer<'static>,
    pub clients: Vec<CertificateDer<'static>>,
}

struct Registration {
    id: u64,
    incoming: oneshot::Sender<Outer>,
}

pub struct Server {
    tls: SignalingServer,
    routes: HashMap<HostId, HashSet<HostId>>,
    waiting: Mutex<HashMap<HostId, Registration>>,
    next_registration: AtomicU64,
}

impl Server {
    pub fn new(identity: &Identity, routes: Vec<Route>) -> Result<Self> {
        ensure!(
            (1..=32).contains(&routes.len()),
            "configure 1 to 32 host routes"
        );
        let mut known = HashMap::new();
        let mut permissions = HashMap::new();
        for Route { host, clients } in routes {
            let key = fingerprint(&host);
            ensure!(clients.len() <= 32, "configure up to 32 clients per route");
            known.insert(key, host);
            let allowed: HashSet<_> = clients
                .into_iter()
                .map(|certificate| {
                    let key = fingerprint(&certificate);
                    known.insert(key, certificate);
                    key
                })
                .collect();
            ensure!(
                permissions.insert(key, allowed).is_none(),
                "duplicate rendezvous host"
            );
        }
        ensure!(known.len() <= 64, "too many rendezvous identities");
        let peers = known
            .into_values()
            .map(|certificate| Trust {
                certificate,
                control: false,
            })
            .collect();
        Ok(Self {
            tls: SignalingServer::with_protocol(identity, peers, ALPN)?,
            routes: permissions,
            waiting: Mutex::new(HashMap::new()),
            next_registration: AtomicU64::new(0),
        })
    }

    pub async fn serve(self, listener: &TcpListener) -> Result<()> {
        let server = Arc::new(self);
        let budget = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        let mut tasks = JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    let (tcp, _) = accepted?;
                    let Ok(permit) = Arc::clone(&budget).try_acquire_owned() else { continue };
                    let server = Arc::clone(&server);
                    tasks.spawn(async move {
                        let _permit = permit;
                        if let Err(error) = server.handle(tcp).await {
                            tracing::debug!(%error, "rendezvous connection closed");
                        }
                    });
                }
                Some(result) = tasks.join_next() => result?,
            }
        }
    }

    async fn handle(&self, tcp: TcpStream) -> Result<()> {
        let (mut stream, _) = self.tls.accept(tcp).await?;
        let peer = stream
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|chain| chain.first())
            .map(fingerprint)
            .context("missing rendezvous identity")?;
        match timeout(HANDSHAKE_TIMEOUT, stream.read_u8()).await?? {
            REGISTER if self.routes.contains_key(&peer) => self.wait_for_client(peer, stream).await,
            JOIN => {
                let mut target = [0; 32];
                timeout(HANDSHAKE_TIMEOUT, stream.read_exact(&mut target)).await??;
                if !self
                    .routes
                    .get(&target)
                    .is_some_and(|allowed| allowed.contains(&peer))
                {
                    return acknowledge(&mut stream, UNAVAILABLE).await;
                }
                let registration = self.waiting.lock().await.remove(&target);
                if let Some(registration) = registration {
                    let _ = registration.incoming.send(stream);
                    Ok(())
                } else {
                    acknowledge(&mut stream, OFFLINE).await
                }
            }
            _ => acknowledge(&mut stream, UNAVAILABLE).await,
        }
    }

    async fn wait_for_client(&self, host: HostId, mut stream: Outer) -> Result<()> {
        let id = self.next_registration.fetch_add(1, Ordering::Relaxed);
        let (incoming, client) = oneshot::channel();
        {
            let mut waiting = self.waiting.lock().await;
            if waiting.contains_key(&host) {
                drop(waiting);
                return acknowledge(&mut stream, UNAVAILABLE).await;
            }
            waiting.insert(host, Registration { id, incoming });
        }
        let matched = match acknowledge(&mut stream, REGISTERED).await {
            Ok(()) => tokio::select! {
                biased;
                _ = stream.read_u8() => None,
                result = timeout(IDLE_REGISTRATION, client) => result.ok().and_then(Result::ok),
            },
            Err(_) => None,
        };
        {
            let mut waiting = self.waiting.lock().await;
            if waiting.get(&host).is_some_and(|entry| entry.id == id) {
                waiting.remove(&host);
            }
        }
        if let Some(mut client) = matched {
            acknowledge(&mut stream, MATCHED).await?;
            acknowledge(&mut client, MATCHED).await?;
            tunnel(&mut stream, &mut client).await?;
        }
        Ok(())
    }
}

async fn acknowledge(stream: &mut Outer, status: u8) -> Result<()> {
    timeout(HANDSHAKE_TIMEOUT, async {
        stream.write_u8(status).await?;
        stream.flush().await
    })
    .await??;
    Ok(())
}

async fn tunnel(host: &mut Outer, client: &mut Outer) -> Result<()> {
    let (host_in, mut host_out) = tokio::io::split(host);
    let (client_in, mut client_out) = tokio::io::split(client);
    let mut host_in = host_in.take(MAX_TUNNEL_BYTES + 1);
    let mut client_in = client_in.take(MAX_TUNNEL_BYTES + 1);
    let copied = tokio::select! {
        result = tokio::io::copy(&mut host_in, &mut client_out) => result?,
        result = tokio::io::copy(&mut client_in, &mut host_out) => result?,
    };
    ensure!(
        copied <= MAX_TUNNEL_BYTES,
        "rendezvous tunnel exceeds byte limit"
    );
    let _ = timeout(HANDSHAKE_TIMEOUT, async {
        let _ = tokio::join!(host_out.shutdown(), client_out.shutdown());
    })
    .await;
    Ok(())
}

pub struct Pending(Tunnel);

impl Pending {
    pub async fn wait(mut self) -> Result<Tunnel> {
        if timeout(IDLE_REGISTRATION + HANDSHAKE_TIMEOUT, self.0.read_u8()).await?? != MATCHED {
            bail!("invalid rendezvous result");
        }
        Ok(self.0)
    }
}

pub async fn register(
    address: SocketAddr,
    identity: &Identity,
    server: CertificateDer<'static>,
) -> Result<Pending> {
    let mut tunnel = signaling::connect_tcp(address, identity, server, ALPN).await?;
    timeout(HANDSHAKE_TIMEOUT, async {
        tunnel.write_u8(REGISTER).await?;
        tunnel.flush().await?;
        ensure!(
            tunnel.read_u8().await? == REGISTERED,
            "host registration unavailable"
        );
        Ok(Pending(tunnel))
    })
    .await?
}

pub async fn join(
    address: SocketAddr,
    identity: &Identity,
    server: CertificateDer<'static>,
    host: &CertificateDer<'static>,
) -> Result<Tunnel> {
    for attempt in 0..4 {
        match join_once(address, identity, server.clone(), host).await? {
            Some(tunnel) => return Ok(tunnel),
            None if attempt < 3 => tokio::time::sleep(retry_delay(attempt)).await,
            None => break,
        }
    }
    bail!("host offline or busy")
}

async fn join_once(
    address: SocketAddr,
    identity: &Identity,
    server: CertificateDer<'static>,
    host: &CertificateDer<'static>,
) -> Result<Option<Tunnel>> {
    let mut tunnel = signaling::connect_tcp(address, identity, server, ALPN).await?;
    timeout(HANDSHAKE_TIMEOUT, async {
        tunnel.write_u8(JOIN).await?;
        tunnel.write_all(&fingerprint(host)).await?;
        tunnel.flush().await?;
        match tunnel.read_u8().await? {
            MATCHED => Ok(Some(tunnel)),
            OFFLINE => Ok(None),
            _ => bail!("host unavailable on rendezvous"),
        }
    })
    .await?
}

fn fingerprint(certificate: &CertificateDer<'_>) -> HostId {
    let digest = digest(&SHA256, certificate.as_ref());
    digest.as_ref().try_into().expect("SHA-256 digest length")
}

pub fn retry_delay(attempt: u32) -> Duration {
    use ring::rand::{SecureRandom, SystemRandom};

    let mut random = [0; 2];
    let _ = SystemRandom::new().fill(&mut random);
    Duration::from_millis(
        250 * 2u64.pow(attempt.min(5)) + u64::from(u16::from_ne_bytes(random)) % 250,
    )
}
