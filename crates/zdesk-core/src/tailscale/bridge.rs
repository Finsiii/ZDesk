use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    io,
    net::{Ipv4Addr, SocketAddr},
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    os::unix::ffi::OsStrExt,
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

use anyhow::{Result, anyhow, ensure};
use async_trait::async_trait;
use tokio::{io::unix::AsyncFd, net::UnixStream};
use webrtc_util::{Result as ConnResult, conn::Conn};

const MAX_DATAGRAM: usize = 2048;
const PORT_BYTES: usize = 2;

type RawNode = i64;
type RawListener = i64;
type LoginStart = unsafe extern "C" fn(*const c_char) -> RawNode;
pub(super) type LoginPoll = unsafe extern "C" fn(RawNode, *mut u8, usize) -> c_int;

pub(super) struct Api {
    pub start: unsafe extern "C" fn(*const c_char, *mut u8) -> RawNode,
    pub login_start: Option<LoginStart>,
    pub login_poll: Option<LoginPoll>,
    pub close: unsafe extern "C" fn(RawNode),
    pub listener_epoch: Option<unsafe extern "C" fn(RawNode) -> u64>,
    pub outage_epoch: Option<unsafe extern "C" fn(RawNode) -> u64>,
    pub refresh_route: Option<unsafe extern "C" fn(RawNode)>,
    pub dial: unsafe extern "C" fn(RawNode, *const c_char) -> c_int,
    pub listen: unsafe extern "C" fn(RawNode, u16) -> RawListener,
    pub accept: unsafe extern "C" fn(RawListener, *mut u8) -> c_int,
    pub close_listener: unsafe extern "C" fn(RawListener),
    pub udp: unsafe extern "C" fn(RawNode, *const u8, *mut u16) -> c_int,
    pub path: unsafe extern "C" fn(RawNode, *const u8) -> c_int,
    #[cfg(target_os = "android")]
    pub android_network_changed: Option<unsafe extern "C" fn(*const c_char)>,
}

impl Api {
    pub fn get() -> Result<&'static Self> {
        static API: OnceLock<Result<Api, String>> = OnceLock::new();
        API.get_or_init(|| Self::load().map_err(|error| error.to_string()))
            .as_ref()
            .map_err(|error| anyhow!("{error}"))
    }

    fn load() -> Result<Self> {
        let override_path = if cfg!(target_os = "linux") {
            std::env::var_os("ZDESK_TSNET_LIBRARY")
                .map(|path| CString::new(path.as_os_str().as_bytes()))
                .transpose()?
        } else {
            None
        };
        let path = override_path.as_deref().unwrap_or(c"libzdesk_tsnet.so");
        // Go code and function pointers remain live for the process lifetime.
        let library = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        ensure!(
            !library.is_null(),
            "This build needs the embedded Tailscale library"
        );
        Ok(Self {
            start: symbol(library, c"zdesk_tsnet_start")?,
            login_start: symbol(library, c"zdesk_tsnet_login_start").ok(),
            login_poll: symbol(library, c"zdesk_tsnet_login_poll").ok(),
            close: symbol(library, c"zdesk_tsnet_close")?,
            listener_epoch: symbol(library, c"zdesk_tsnet_listener_epoch").ok(),
            outage_epoch: symbol(library, c"zdesk_tsnet_outage_epoch").ok(),
            refresh_route: symbol(library, c"zdesk_tsnet_refresh_route").ok(),
            dial: symbol(library, c"zdesk_tsnet_dial")?,
            listen: symbol(library, c"zdesk_tsnet_listen")?,
            accept: symbol(library, c"zdesk_tsnet_accept")?,
            close_listener: symbol(library, c"zdesk_tsnet_close_listener")?,
            udp: symbol(library, c"zdesk_tsnet_udp")?,
            path: symbol(library, c"zdesk_tsnet_path")?,
            #[cfg(target_os = "android")]
            android_network_changed: symbol(library, c"zdesk_tsnet_android_network_changed").ok(),
        })
    }
}

fn symbol<T: Copy>(library: *mut c_void, name: &CStr) -> Result<T> {
    // Each symbol is used only with its declared bridge ABI signature above.
    let pointer = unsafe { libc::dlsym(library, name.as_ptr()) };
    ensure!(
        !pointer.is_null(),
        "Embedded Tailscale library is incompatible"
    );
    Ok(unsafe { std::mem::transmute_copy(&pointer) })
}

pub(super) fn take_fd(fd: c_int) -> io::Result<OwnedFd> {
    if fd < 0 {
        return Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "Tailscale socket unavailable",
        ));
    }
    // The Go bridge transfers a fresh descriptor to the caller.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(owned)
}

pub(super) fn stream_from_fd(fd: OwnedFd) -> Result<UnixStream> {
    Ok(UnixStream::from_std(std::os::unix::net::UnixStream::from(
        fd,
    ))?)
}

pub(super) struct Datagram {
    fd: AsyncFd<OwnedFd>,
    local: SocketAddr,
    peer: Ipv4Addr,
    closed: AtomicBool,
}

impl Datagram {
    pub fn new(fd: OwnedFd, local: SocketAddr, peer: Ipv4Addr) -> io::Result<Self> {
        Ok(Self {
            // This owns a nonblocking socketpair endpoint with exclusive registration.
            fd: unsafe { AsyncFd::register(fd) }?,
            local,
            peer,
            closed: AtomicBool::new(false),
        })
    }

    fn check_open(&self) -> io::Result<()> {
        if self.closed.load(Ordering::Acquire) {
            Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "Tailscale media socket closed",
            ))
        } else {
            Ok(())
        }
    }
}

#[async_trait]
impl Conn for Datagram {
    async fn connect(&self, _: SocketAddr) -> ConnResult<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Use the Tailscale datagram destination",
        )
        .into())
    }

    async fn recv(&self, buf: &mut [u8]) -> ConnResult<usize> {
        Ok(self.recv_from(buf).await?.0)
    }

    async fn recv_from(&self, buf: &mut [u8]) -> ConnResult<(usize, SocketAddr)> {
        self.check_open()?;
        let mut packet = [0u8; PORT_BYTES + MAX_DATAGRAM];
        let size = self
            .fd
            .async_io(tokio::io::Interest::READABLE, |fd| {
                // The descriptor is a nonblocking Unix socket carrying one packet per record.
                let count = unsafe {
                    libc::recv(
                        fd.as_raw_fd(),
                        packet.as_mut_ptr().cast(),
                        packet.len(),
                        libc::MSG_TRUNC,
                    )
                };
                if count < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(count as usize)
                }
            })
            .await?;
        if size <= PORT_BYTES || size > packet.len() || size - PORT_BYTES > buf.len() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid Tailscale media packet",
            )
            .into());
        }
        let port = u16::from_be_bytes([packet[0], packet[1]]);
        let body = &packet[PORT_BYTES..size];
        buf[..body.len()].copy_from_slice(body);
        Ok((body.len(), SocketAddr::from((self.peer, port))))
    }

    async fn send(&self, _: &[u8]) -> ConnResult<usize> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Use the Tailscale datagram destination",
        )
        .into())
    }

    async fn send_to(&self, buf: &[u8], target: SocketAddr) -> ConnResult<usize> {
        self.check_open()?;
        if target.ip() != self.peer
            || target.port() == 0
            || buf.is_empty()
            || buf.len() > MAX_DATAGRAM
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid Tailscale media destination or size",
            )
            .into());
        }
        let mut packet = [0u8; PORT_BYTES + MAX_DATAGRAM];
        packet[..PORT_BYTES].copy_from_slice(&target.port().to_be_bytes());
        let length = buf.len() + PORT_BYTES;
        packet[PORT_BYTES..length].copy_from_slice(buf);
        self.fd
            .async_io(tokio::io::Interest::WRITABLE, |fd| {
                // The bridge receives the port and payload atomically.
                let count = unsafe {
                    libc::send(
                        fd.as_raw_fd(),
                        packet.as_ptr().cast(),
                        length,
                        libc::MSG_NOSIGNAL,
                    )
                };
                if count < 0 {
                    Err(io::Error::last_os_error())
                } else if count as usize != length {
                    Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "Incomplete Tailscale media packet",
                    ))
                } else {
                    Ok(())
                }
            })
            .await?;
        Ok(buf.len())
    }

    fn local_addr(&self) -> ConnResult<SocketAddr> {
        Ok(self.local)
    }

    fn remote_addr(&self) -> Option<SocketAddr> {
        None
    }

    async fn close(&self) -> ConnResult<()> {
        if !self.closed.swap(true, Ordering::AcqRel) {
            // Interrupt queued Rust reads and notify the Go bridge without dropping a live fd.
            unsafe { libc::shutdown(self.fd.get_ref().as_raw_fd(), libc::SHUT_RDWR) };
        }
        Ok(())
    }

    fn as_any(&self) -> &(dyn std::any::Any + Send + Sync) {
        self
    }
}
