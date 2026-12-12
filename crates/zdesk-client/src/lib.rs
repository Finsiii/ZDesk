mod connection;
mod recovery;
mod session;
mod workspace;

#[cfg(target_os = "android")]
mod android;
#[cfg(all(target_os = "android", feature = "waydroid-software"))]
mod android_window;

#[cfg(not(target_os = "android"))]
mod ffi;
