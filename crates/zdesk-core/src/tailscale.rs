mod bridge;

use std::{
    collections::HashMap,
    ffi::CString,
    fs::File,
    io::{self, Read},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, Weak},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use bridge::{Api, Datagram, LoginPoll, stream_from_fd, take_fd};
use serde::{Deserialize, Serialize};
use tokio::{
    net::UnixStream,
    sync::{Mutex, mpsc},
    task::spawn_blocking,
    time::{sleep, timeout},
};
use webrtc_util::conn::Conn;

const MAX_CONFIG_BYTES: u64 = 16 * 1024;
const DIAL_RETRY_DELAY: Duration = Duration::from_millis(500);
const NODE_HANDOFF_GRACE: Duration = Duration::from_secs(6);
const PAIRING_ROUTE_REFRESH_TIMEOUT: Duration = Duration::from_secs(2);
const BRIDGE_TIMED_OUT: i32 = -2;
const BRIDGE_STATE_BUSY: i32 = -3;
const HOSTED_CONTROL_URL: &str = "https://controlplane.tailscale.com";
const HOSTED_LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
pub fn bridge_available() -> bool {
    Api::get().is_ok()
}

#[cfg(target_os = "android")]
pub fn android_network_changed(interface_name: &str) {
    if interface_name.len() < 64
        && let Ok(name) = CString::new(interface_name)
        && let Ok(api) = Api::get()
        && let Some(update) = api.android_network_changed
    {
        // The bridge consumes the interface name before returning.
        unsafe { update(name.as_ptr()) };
    }
}

pub const CONFIG_FILE: &str = "tailscale.json";

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Enrollment {
    hostname: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    control_url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    auth_key: String,
}

#[derive(Serialize)]
struct StartConfig<'a> {
    state_dir: &'a Path,
    #[serde(flatten)]
    enrollment: &'a Enrollment,
}

pub fn validate_enrollment(contents: &[u8]) -> Result<()> {
    parse_enrollment(contents).map(|_| ())
}

fn parse_enrollment(contents: &[u8]) -> Result<Enrollment> {
    ensure!(
        contents.len() as u64 <= MAX_CONFIG_BYTES,
        "Tailscale configuration is too large"
    );
    let enrollment: Enrollment =
        serde_json::from_slice(contents).context("Invalid Tailscale configuration")?;
    validate_hostname(&enrollment.hostname)?;
    Ok(enrollment)
}

fn validate_hostname(hostname: &str) -> Result<()> {
    ensure!(
        !hostname.is_empty()
            && hostname.len() <= 63
            && hostname
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            && !hostname.starts_with('-')
            && !hostname.ends_with('-'),
        "Invalid Tailscale node hostname"
    );
    Ok(())
}

fn read_enrollment(path: &Path) -> Result<Enrollment> {
    let config = File::open(path).context("Could not open the Tailscale configuration")?;
    let metadata = config.metadata()?;
    ensure!(
        metadata.is_file() && metadata.permissions().mode() & 0o077 == 0,
        "Tailscale configuration must be owner-only"
    );
    let mut bytes = Vec::new();
    config.take(MAX_CONFIG_BYTES + 1).read_to_end(&mut bytes)?;
    parse_enrollment(&bytes)
}

#[derive(PartialEq, Eq)]
pub enum HostedLoginStatus {
    Waiting,
    OpenBrowser(String),
    Ready,
}

pub struct HostedLogin {
    handle: Option<i64>,
    api: &'static Api,
    poll: LoginPoll,
    deadline: Instant,
    config_path: PathBuf,
    new_enrollment: Option<Enrollment>,
}

impl HostedLogin {
    /// Start a hosted sign-in with the installation's private Tailscale state.
    /// Call from a blocking worker. Dropping this value releases the node and its state lock.
    pub fn start(config_path: &Path, hostname: &str) -> Result<Self> {
        let api = Api::get()?;
        let unavailable = "This build does not support Tailscale browser sign-in";
        let start = api.login_start.context(unavailable)?;
        let poll = api.login_poll.context(unavailable)?;
        let config_file = config_path.file_name().context("Invalid enrollment path")?;
        let parent = config_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()?;
        let config_path = parent.join(config_file);
        let (enrollment, persist) = hosted_enrollment(&config_path, hostname)?;
        let input = CString::new(serde_json::to_vec(&StartConfig {
            state_dir: &parent.join("tailscale-state"),
            enrollment: &enrollment,
        })?)?;
        // The bridge copies this configuration during startup.
        let handle = unsafe { start(input.as_ptr()) };
        ensure!(
            handle > 0,
            "Could not start Tailscale sign-in. Close other ZDesk sessions and try again."
        );
        Ok(Self {
            handle: Some(handle),
            api,
            poll,
            deadline: Instant::now() + HOSTED_LOGIN_TIMEOUT,
            config_path,
            new_enrollment: persist.then_some(enrollment),
        })
    }

    /// Check once for a browser URL or a persisted node. Call from a blocking worker.
    pub fn poll(&mut self) -> Result<HostedLoginStatus> {
        let Some(handle) = self.handle else {
            return Ok(HostedLoginStatus::Ready);
        };
        ensure!(
            Instant::now() < self.deadline,
            "Tailscale sign-in timed out"
        );
        let mut url = [0u8; 512];
        // When present, the result is a byte count for the exact output buffer.
        let status = unsafe { (self.poll)(handle, url.as_mut_ptr(), url.len()) };
        match status {
            0 => Ok(HostedLoginStatus::Waiting),
            1 => {
                if let Some(enrollment) = &self.new_enrollment {
                    persist_hosted_enrollment(&self.config_path, enrollment)?;
                }
                self.close();
                Ok(HostedLoginStatus::Ready)
            }
            2..=512 => Ok(HostedLoginStatus::OpenBrowser(
                std::str::from_utf8(&url[..status as usize])?.to_owned(),
            )),
            _ => anyhow::bail!("Could not check Tailscale sign-in status"),
        }
    }

    fn close(&mut self) {
        if let Some(handle) = self.handle.take() {
            // No user of this sign-in handle remains after its owner releases it.
            unsafe { (self.api.close)(handle) };
        }
    }
}

impl Drop for HostedLogin {
    fn drop(&mut self) {
        self.close();
    }
}

fn hosted_enrollment(path: &Path, hostname: &str) -> Result<(Enrollment, bool)> {
    match read_enrollment(path) {
        Ok(mut enrollment) => {
            ensure!(
                enrollment.control_url.is_empty() || enrollment.control_url == HOSTED_CONTROL_URL,
                "This device uses a custom Tailscale server. Manage sign-in through that server."
            );
            enrollment.auth_key.clear();
            Ok((enrollment, false))
        }
        Err(error)
            if error
                .downcast_ref::<io::Error>()
                .is_some_and(|e| e.kind() == io::ErrorKind::NotFound) =>
        {
            validate_hostname(hostname)?;
            Ok((
                Enrollment {
                    hostname: hostname.to_owned(),
                    control_url: String::new(),
                    auth_key: String::new(),
                },
                true,
            ))
        }
        Err(error) => Err(error),
    }
}

fn persist_hosted_enrollment(path: &Path, enrollment: &Enrollment) -> Result<()> {
    let parent = path.parent().context("Invalid enrollment path")?;
    let temporary = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(temporary.as_file(), enrollment)?;
    temporary.as_file().sync_all()?;
    temporary
        .persist_noclobber(path)
        .context("Could not save Tailscale sign-in configuration")?;
    Ok(())
}

/// Enroll a fresh node using a hosted Tailscale auth key. The key is used
/// during registration and only the hostname is saved to the new config.
pub fn enroll_with_auth_key(path: &Path, hostname: &str, key: String) -> Result<()> {
    validate_hostname(hostname)?;
    ensure!(
        key.starts_with("tskey-auth-")
            && key.len() > "tskey-auth-".len()
            && key.len() <= 4096
            && key.bytes().all(|byte| byte.is_ascii_graphic()),
        "Enter a Tailscale auth key (tskey-auth-…)"
    );
    let parent = path
        .parent()
        .context("Invalid Tailscale account path")?
        .canonicalize()?;
    let file = path.file_name().context("Invalid Tailscale account path")?;
    let path = parent.join(file);
    let state_dir = parent.join("tailscale-state");
    ensure!(
        !path.try_exists()? && !state_dir.try_exists()?,
        "Auth-key enrollment requires a fresh account directory"
    );
    let enrollment = Enrollment {
        hostname: hostname.to_owned(),
        control_url: String::new(),
        auth_key: key,
    };
    let node = Node::load_with_enrollment(&state_dir, &enrollment)?;
    drop(node);
    persist_hosted_enrollment(
        &path,
        &Enrollment {
            auth_key: String::new(),
            ..enrollment
        },
    )
}

#[cfg(test)]
mod hosted_login_tests {
    use super::*;

    #[test]
    fn auth_key_enrollment_refuses_an_existing_account() -> Result<()> {
        let fixture = tempfile::tempdir()?;
        let config = fixture.path().join("account.json");
        let saved = Enrollment {
            hostname: "existing".into(),
            control_url: String::new(),
            auth_key: String::new(),
        };
        persist_hosted_enrollment(&config, &saved)?;

        let result =
            enroll_with_auth_key(&config, "new-account", ["tskey", "auth", "test"].join("-"));
        assert!(result.unwrap_err().to_string().contains("fresh account"));
        assert_eq!(read_enrollment(&config)?.hostname, "existing");
        assert!(!fixture.path().join("tailscale-state").exists());
        Ok(())
    }

    #[test]
    fn hosted_login_saves_only_the_hostname_without_replacing_an_existing_file() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(CONFIG_FILE);
        let (enrollment, persist) = hosted_enrollment(&path, "zdesk-test")?;
        assert!(persist);
        assert!(!path.exists());

        persist_hosted_enrollment(&path, &enrollment)?;

        let bytes = std::fs::read(&path)?;
        assert_eq!(bytes, br#"{"hostname":"zdesk-test"}"#);
        assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o600);
        assert!(persist_hosted_enrollment(&path, &enrollment).is_err());
        assert_eq!(std::fs::read(&path)?, bytes);

        let (saved, persist) = hosted_enrollment(&path, "new-hostname")?;
        assert_eq!(saved.hostname, "zdesk-test");
        assert!(!persist);
        Ok(())
    }

    #[test]
    fn hosted_login_reuses_an_imported_hosted_node_without_sending_its_key() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(CONFIG_FILE);
        let imported = Enrollment {
            hostname: "imported-host".into(),
            control_url: String::new(),
            auth_key: "fixture-auth-key".into(),
        };
        let original = serde_json::to_vec(&imported)?;
        persist_hosted_enrollment(&path, &imported)?;

        let (login, persist) = hosted_enrollment(&path, "browser-host")?;
        assert_eq!(login.hostname, imported.hostname);
        assert!(login.auth_key.is_empty());
        assert!(!persist);
        assert_eq!(std::fs::read(path)?, original);
        Ok(())
    }

    #[test]
    fn hosted_login_keeps_a_managed_enrollment() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join(CONFIG_FILE);
        let managed = Enrollment {
            hostname: "managed-host".into(),
            control_url: "https://coordination.example.invalid".into(),
            auth_key: "example-test-key".into(),
        };
        let original = serde_json::to_vec(&managed)?;
        persist_hosted_enrollment(&path, &managed)?;

        assert!(hosted_enrollment(&path, "browser-host").is_err());
        assert_eq!(std::fs::read(path)?, original);
        Ok(())
    }
}

pub fn is_tailnet_ipv4(address: IpAddr) -> bool {
    matches!(address, IpAddr::V4(ip) if ip.octets()[0] == 100 && (64..=127).contains(&ip.octets()[1]))
}

fn peer_ipv4(address: IpAddr) -> Result<Ipv4Addr> {
    ensure!(is_tailnet_ipv4(address), "Enter a Tailscale IPv4 address");
    match address {
        IpAddr::V4(ip) => Ok(ip),
        IpAddr::V6(_) => unreachable!("tailnet address validated"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservedPath {
    Direct,
    Derp,
    PeerRelay,
}

pub struct Node {
    api: &'static Api,
    handle: i64,
    address: Ipv4Addr,
}

impl Node {
    pub async fn start(config_path: PathBuf) -> Result<Arc<Self>> {
        type Registry = Mutex<HashMap<PathBuf, Weak<Node>>>;
        static NODES: OnceLock<Arc<Registry>> = OnceLock::new();
        let path = config_path
            .canonicalize()
            .context("Import a Tailscale configuration first")?;
        let mut nodes = Arc::clone(NODES.get_or_init(Arc::default))
            .lock_owned()
            .await;
        spawn_blocking(move || {
            nodes.retain(|_, node| node.strong_count() > 0);
            if let Some(node) = nodes.get(&path).and_then(Weak::upgrade) {
                return Ok(node);
            }
            let node = Self::load(&path)?;
            nodes.insert(path, Arc::downgrade(&node));
            Ok(node)
        })
        .await?
    }

    fn load(config_path: &Path) -> Result<Arc<Self>> {
        let enrollment = read_enrollment(config_path)?;
        let parent = config_path
            .parent()
            .context("Tailscale configuration has no parent directory")?;
        Self::load_with_enrollment(&parent.join("tailscale-state"), &enrollment)
    }

    fn load_with_enrollment(state_dir: &Path, enrollment: &Enrollment) -> Result<Arc<Self>> {
        let api = Api::get()?;
        let input = CString::new(serde_json::to_vec(&StartConfig {
            state_dir,
            enrollment,
        })?)?;
        let mut ip = [0; 4];
        // The Go bridge consumes the JSON and the output buffer during this call.
        let handle = unsafe { (api.start)(input.as_ptr(), ip.as_mut_ptr()) };
        if handle == i64::from(BRIDGE_TIMED_OUT) {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Timed out waiting for the Tailscale control server",
            )
            .into());
        }
        if handle == i64::from(BRIDGE_STATE_BUSY) {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Waiting for the previous Tailscale node to release its state",
            )
            .into());
        }
        ensure!(
            handle > 0,
            "Tailscale node could not start. Verify enrollment and the control server."
        );
        let node = Arc::new(Self {
            api,
            handle,
            address: Ipv4Addr::from(ip),
        });
        peer_ipv4(IpAddr::V4(node.address))?;
        Ok(node)
    }

    pub fn address(&self) -> Ipv4Addr {
        self.address
    }

    pub fn outage_epoch(&self) -> u64 {
        // The bridge reads an atomic counter from the live node handle.
        self.api
            .outage_epoch
            .map_or(0, |epoch| unsafe { epoch(self.handle) })
    }

    pub async fn refresh_route(self: &Arc<Self>) {
        if let Some(refresh) = self.api.refresh_route {
            let node = Arc::clone(self);
            let _ = spawn_blocking(move || {
                // Keep the node alive for the bridge call.
                unsafe { refresh(node.handle) }
            })
            .await;
        }
    }

    pub fn keep_available(self: Arc<Self>) {
        tokio::spawn(async move {
            sleep(NODE_HANDOFF_GRACE).await;
            spawn_blocking(move || drop(self));
        });
    }

    pub async fn connect(self: &Arc<Self>, remote: SocketAddr) -> Result<UnixStream> {
        match self.connect_tailnet_once(remote, false).await {
            Err(error) if error.is::<io::Error>() => {
                sleep(DIAL_RETRY_DELAY).await;
                self.connect_tailnet_once(remote, false).await
            }
            result => result,
        }
    }

    pub async fn open_pairing(
        config_path: PathBuf,
        remote: SocketAddr,
    ) -> Result<(Arc<Self>, UnixStream)> {
        fn dial_unavailable(error: &anyhow::Error) -> bool {
            error.downcast_ref::<io::Error>().is_some_and(|error| {
                matches!(
                    error.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::NotConnected
                )
            })
        }

        let node = Self::start(config_path.clone()).await?;
        for fast in [false, true] {
            match node.connect_tailnet_once(remote, fast).await {
                Ok(socket) => return Ok((node, socket)),
                Err(error) if dial_unavailable(&error) => (),
                Err(error) => return Err(error),
            }
            if !fast {
                let _ = timeout(PAIRING_ROUTE_REFRESH_TIMEOUT, node.refresh_route()).await;
            }
        }

        // Release the state lock before reopening it. Other sessions can keep their node alive.
        spawn_blocking(move || drop(node)).await?;
        let node = Self::start(config_path).await?;
        match node.connect_tailnet_once(remote, false).await {
            Ok(socket) => Ok((node, socket)),
            Err(error) if dial_unavailable(&error) => anyhow::bail!(
                "The phone couldn’t reach the ZDesk host through Tailscale. Check that the host is running and both devices are on the same tailnet."
            ),
            Err(error) => Err(error),
        }
    }

    async fn connect_once(
        self: &Arc<Self>,
        remote: Arc<CString>,
        dial: bridge::Dial,
    ) -> Result<UnixStream> {
        let node = Arc::clone(self);
        let fd = spawn_blocking(move || {
            // The bridge transfers ownership of a new stream descriptor on success.
            let result = unsafe { dial(node.handle, remote.as_ptr()) };
            if result == BRIDGE_TIMED_OUT {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Tailscale could not reach the host in time",
                ));
            }
            take_fd(result)
        })
        .await??;
        stream_from_fd(fd)
    }

    pub fn datagrams(self: &Arc<Self>, remote: IpAddr) -> Result<Arc<dyn Conn + Send + Sync>> {
        let remote = peer_ipv4(remote)?;
        let mut port = 0u16;
        // The Go bridge allocates the datagram channel and writes the overlay port.
        let fd =
            take_fd(unsafe { (self.api.udp)(self.handle, remote.octets().as_ptr(), &mut port) })
                .context("Could not open a Tailscale media socket")?;
        ensure!(port != 0, "Tailscale media socket has no port");
        Ok(Arc::new(Datagram::new(
            fd,
            SocketAddr::from((self.address, port)),
            remote,
        )?))
    }

    pub async fn open_session(
        self: &Arc<Self>,
        remote: SocketAddr,
    ) -> Result<(UnixStream, crate::rtc::OverlayTransport)> {
        let stream = self.connect(remote).await?;
        self.session_transport(remote, stream).await
    }

    pub async fn open_session_once(
        self: &Arc<Self>,
        remote: SocketAddr,
        fast: bool,
    ) -> Result<(UnixStream, crate::rtc::OverlayTransport)> {
        let stream = self.connect_tailnet_once(remote, fast).await?;
        self.session_transport(remote, stream).await
    }

    pub(crate) async fn connect_tailnet_once(
        self: &Arc<Self>,
        remote: SocketAddr,
        fast: bool,
    ) -> Result<UnixStream> {
        peer_ipv4(remote.ip())?;
        ensure!(remote.port() != 0, "Enter a Tailscale signaling port");
        let dial = if fast {
            self.api.dial_fast.unwrap_or(self.api.dial)
        } else {
            self.api.dial
        };
        self.connect_once(Arc::new(CString::new(remote.to_string())?), dial)
            .await
            .context("Tailscale signaling connection failed")
    }

    async fn session_transport(
        self: &Arc<Self>,
        remote: SocketAddr,
        stream: UnixStream,
    ) -> Result<(UnixStream, crate::rtc::OverlayTransport)> {
        let node = Arc::clone(self);
        let peer = remote.ip();
        let datagrams = spawn_blocking(move || node.datagrams(peer)).await??;
        let overlay = crate::rtc::OverlayTransport::new(peer, datagrams)?;
        Ok((stream, overlay))
    }

    pub async fn observed_path(self: &Arc<Self>, address: IpAddr) -> Option<ObservedPath> {
        let ip = peer_ipv4(address).ok()?;
        let node = Arc::clone(self);
        match spawn_blocking(move || {
            // The Go status call uses the peer bytes only for this invocation.
            unsafe { (node.api.path)(node.handle, ip.octets().as_ptr()) }
        })
        .await
        .ok()?
        {
            1 => Some(ObservedPath::Direct),
            2 => Some(ObservedPath::Derp),
            3 => Some(ObservedPath::PeerRelay),
            _ => None,
        }
    }

    pub fn listen(self: &Arc<Self>, port: u16) -> Result<Listener> {
        ensure!(port != 0, "Choose a Tailscale signaling port");
        // This opens a listener exclusively inside the userspace tailnet.
        let handle = unsafe { (self.api.listen)(self.handle, port) };
        ensure!(handle > 0, "Could not listen on the Tailscale port");
        let (tx, rx) = mpsc::channel(4);
        let node = Arc::clone(self);
        let worker = spawn_blocking(move || {
            loop {
                let mut ip = [0; 4];
                // An accepted descriptor belongs to this worker, including on cancellation.
                let Ok(fd) = take_fd(unsafe { (node.api.accept)(handle, ip.as_mut_ptr()) }) else {
                    break;
                };
                if tx.blocking_send((fd, Ipv4Addr::from(ip))).is_err() {
                    break;
                }
            }
        });
        Ok(Listener {
            node: Arc::clone(self),
            handle,
            port,
            rx,
            _worker: worker,
        })
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        // The final owner closes the Go node and all remaining network listeners.
        unsafe { (self.api.close)(self.handle) };
    }
}

pub struct Listener {
    node: Arc<Node>,
    handle: i64,
    port: u16,
    rx: mpsc::Receiver<(std::os::fd::OwnedFd, Ipv4Addr)>,
    _worker: tokio::task::JoinHandle<()>,
}

impl Listener {
    pub fn port(&self) -> u16 {
        self.port
    }

    pub async fn accept(&mut self) -> Result<(UnixStream, IpAddr)> {
        let (fd, ip) = self.rx.recv().await.context("Tailscale listener closed")?;
        let ip = IpAddr::V4(ip);
        peer_ipv4(ip)?;
        Ok((stream_from_fd(fd)?, ip))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.rx.close();
        // Closing the Go listener interrupts its blocked accept call.
        unsafe { (self.node.api.close_listener)(self.handle) };
    }
}
