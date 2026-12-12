pub mod identity;
pub mod input_queue;
pub mod lan_link;
pub mod pairing;
pub use zdesk_protocol as protocol;
pub mod rendezvous;
pub mod rtc;
pub mod signaling;
#[cfg(any(target_os = "linux", target_os = "android"))]
pub mod tailscale;
