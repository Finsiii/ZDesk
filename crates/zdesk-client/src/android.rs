use std::{path::Path, sync::Mutex, time::Duration};

use jni::{
    JNIEnv,
    objects::{JByteBuffer, JClass, JString},
    sys::{jboolean, jint, jlong, jstring},
};
use zdesk_core::{
    identity::Identity,
    lan_link::LanLink,
    pairing::{self, PairingLink},
    tailscale::{HostedLogin, HostedLoginStatus},
};

use crate::{
    connection::{Selection, config_path},
    session, workspace,
};

fn java_string(env: &mut JNIEnv<'_>, value: &JString<'_>) -> jni::errors::Result<String> {
    Ok(env.get_string(value)?.into())
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_setNetworkAvailable(
    _: JNIEnv<'_>,
    _: JClass<'_>,
    available: jboolean,
) {
    crate::recovery::set_online(available != 0);
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_updateTailscaleNetwork(
    mut env: JNIEnv<'_>,
    _: JClass<'_>,
    interface_name: JString<'_>,
) {
    if let Ok(interface_name) = java_string(&mut env, &interface_name) {
        zdesk_core::tailscale::android_network_changed(&interface_name);
    }
}

struct BrowserLogin {
    generation: jlong,
    active: Option<HostedLogin>,
}

static BROWSER_LOGIN: Mutex<BrowserLogin> = Mutex::new(BrowserLogin {
    generation: 0,
    active: None,
});

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_startTailscaleLogin(
    mut env: JNIEnv<'_>,
    _: JClass<'_>,
    configuration: JString<'_>,
) -> jlong {
    let result = (|| -> anyhow::Result<jlong> {
        let configuration = java_string(&mut env, &configuration)?;
        let mut login = BROWSER_LOGIN
            .lock()
            .map_err(|_| anyhow::anyhow!("Tailscale sign-in unavailable"))?;
        anyhow::ensure!(login.active.is_none(), "Tailscale sign-in is already open");
        login.active = Some(HostedLogin::start(
            Path::new(&configuration),
            "zdesk-android",
        )?);
        login.generation += 1;
        Ok(login.generation)
    })();
    match result {
        Ok(handle) => handle,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalStateException", error.to_string());
            0
        }
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_pollTailscaleLogin(
    mut env: JNIEnv<'_>,
    _: JClass<'_>,
    handle: jlong,
) -> jstring {
    let result = (|| -> anyhow::Result<jstring> {
        let mut login = BROWSER_LOGIN
            .lock()
            .map_err(|_| anyhow::anyhow!("Tailscale sign-in unavailable"))?;
        anyhow::ensure!(login.generation == handle, "Tailscale sign-in was closed");
        let status = login
            .active
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("Tailscale sign-in was closed"))?
            .poll();
        let status = match status {
            Ok(status) => status,
            Err(error) => {
                drop(login.active.take());
                return Err(error);
            }
        };
        let status = match status {
            HostedLoginStatus::Waiting => "waiting".into(),
            HostedLoginStatus::Ready => "ready".into(),
            HostedLoginStatus::OpenBrowser(url) => url,
        };
        Ok(env.new_string(status)?.into_raw())
    })();
    match result {
        Ok(status) => status,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalStateException", error.to_string());
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_cancelTailscaleLogin(
    _: JNIEnv<'_>,
    _: JClass<'_>,
    handle: jlong,
) {
    if let Ok(mut login) = BROWSER_LOGIN.lock()
        && login.generation == handle
    {
        drop(login.active.take());
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_readPairingLink(
    mut env: JNIEnv<'_>,
    _: JClass<'_>,
    input: JString<'_>,
) -> jstring {
    let result = (|| -> anyhow::Result<jstring> {
        let input = java_string(&mut env, &input)?;
        let link = PairingLink::parse(input.trim())?;
        let details = serde_json::json!({
            "address": link.address.to_string(),
            "certificate": link.public_certificate(),
            "provider": if link.is_tailnet() { 5 } else { 1 },
        });
        Ok(env.new_string(details.to_string())?.into_raw())
    })();
    result.unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_redeemPairing(
    mut env: JNIEnv<'_>,
    _: JClass<'_>,
    identity_path: JString<'_>,
    input: JString<'_>,
) -> jstring {
    let result = (|| -> anyhow::Result<()> {
        let identity_path = java_string(&mut env, &identity_path)?;
        let identity_path = Path::new(&identity_path);
        let input = java_string(&mut env, &input)?;
        let link = PairingLink::parse(input.trim())?;
        let identity = Identity::load_or_generate(identity_path)?;
        session::runtime()?.block_on(async {
            use anyhow::Context;

            let deadline = if link.is_tailnet() { 45 } else { 20 };
            tokio::time::timeout(Duration::from_secs(deadline), async {
                if link.is_tailnet() {
                    let node =
                        zdesk_core::tailscale::Node::start(config_path(identity_path)).await?;
                    let socket = node.connect_for_pairing(link.address).await.map_err(|error| {
                        if crate::connection::is_transient(&error) {
                            anyhow::anyhow!(
                                "Couldn’t reach the host over Tailscale. Check that ZDesk Dashboard is running and both devices are signed into the same tailnet."
                            )
                        } else {
                            error
                        }
                    })?;
                    pairing::redeem(&link, &identity, socket).await?;
                    // Keep the enrolled node available while Android saves the device and opens its desktop.
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(6)).await;
                        tokio::task::spawn_blocking(move || drop(node));
                    });
                    Ok(())
                } else {
                    let socket = tokio::net::TcpStream::connect(link.address)
                        .await
                        .context("Could not reach the host on this local network")?;
                    pairing::redeem(&link, &identity, socket).await
                }
            })
            .await
            .context("Pairing timed out. Check the connection and try a new QR.")?
        })
    })();
    match result {
        Ok(()) => std::ptr::null_mut(),
        Err(error) => match env.new_string(format!("{error:#}")) {
            Ok(message) => message.into_raw(),
            Err(_) => {
                let _ = env.throw_new("java/lang/IllegalStateException", "Pairing failed");
                std::ptr::null_mut()
            }
        },
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_tailscaleBuilt(
    _: JNIEnv<'_>,
    _: JClass<'_>,
) -> jboolean {
    zdesk_core::tailscale::bridge_available().into()
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_validateTailscaleEnrollment(
    mut env: JNIEnv<'_>,
    _: JClass<'_>,
    value: JString<'_>,
) -> jboolean {
    java_string(&mut env, &value)
        .is_ok_and(|value| zdesk_core::tailscale::validate_enrollment(value.as_bytes()).is_ok())
        .into()
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_readLanLink(
    mut env: JNIEnv<'_>,
    _: JClass<'_>,
    input: JString<'_>,
) -> jstring {
    let result = (|| -> anyhow::Result<jstring> {
        let input = java_string(&mut env, &input)?;
        let link = LanLink::parse(input.trim())?;
        Ok(env.new_string(serde_json::to_string(&link)?)?.into_raw())
    })();
    result.unwrap_or(std::ptr::null_mut())
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_publicIdentity(
    mut env: JNIEnv<'_>,
    _: JClass<'_>,
    path: JString<'_>,
) -> jstring {
    let result = (|| -> anyhow::Result<jstring> {
        let path = java_string(&mut env, &path)?;
        let public = Identity::load_or_generate(Path::new(&path))?.public();
        Ok(env.new_string(public)?.into_raw())
    })();
    match result {
        Ok(value) => value,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalStateException", format!("{error:#}"));
            std::ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_open(
    env: JNIEnv<'_>,
    _: JClass<'_>,
    identity: JString<'_>,
    address: JString<'_>,
    pinned: JString<'_>,
) -> jlong {
    open_session(env, identity, address, pinned, session::open, 0)
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_openWorkspace(
    env: JNIEnv<'_>,
    _: JClass<'_>,
    identity: JString<'_>,
    address: JString<'_>,
    pinned: JString<'_>,
) -> jlong {
    open_session(env, identity, address, pinned, workspace::open, 0)
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_openSelected(
    env: JNIEnv<'_>,
    _: JClass<'_>,
    identity: JString<'_>,
    address: JString<'_>,
    pinned: JString<'_>,
    selection: jint,
    is_workspace: jboolean,
) -> jlong {
    let open = if is_workspace != 0 {
        workspace::open
    } else {
        session::open
    };
    open_session(env, identity, address, pinned, open, selection)
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_openDesktop(
    env: JNIEnv<'_>,
    _: JClass<'_>,
    identity: JString<'_>,
    address: JString<'_>,
    pinned: JString<'_>,
    selection: jint,
    height: jint,
) -> jlong {
    open_session(
        env,
        identity,
        address,
        pinned,
        |identity, address, pinned, selection| {
            session::open_requested(identity, address, pinned, selection, u16::try_from(height)?)
        },
        selection,
    )
}

fn open_session(
    mut env: JNIEnv<'_>,
    identity: JString<'_>,
    address: JString<'_>,
    pinned: JString<'_>,
    open: impl FnOnce(&Path, &str, &str, Selection) -> anyhow::Result<i64>,
    selection: jint,
) -> jlong {
    let result = (|| -> anyhow::Result<i64> {
        let identity = java_string(&mut env, &identity)?;
        let address = java_string(&mut env, &address)?;
        let pinned = java_string(&mut env, &pinned)?;
        open(
            Path::new(&identity),
            &address,
            &pinned,
            Selection::try_from(selection)?,
        )
    })();
    match result {
        Ok(handle) => handle,
        Err(error) => {
            let _ = env.throw_new("java/lang/IllegalArgumentException", format!("{error:#}"));
            0
        }
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_details(
    env: JNIEnv<'_>,
    _: JClass<'_>,
    handle: jlong,
) -> jstring {
    session::details(handle)
        .and_then(|details| env.new_string(details).ok())
        .map_or(std::ptr::null_mut(), JString::into_raw)
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_workspaceRequest(
    mut env: JNIEnv<'_>,
    _: JClass<'_>,
    handle: jlong,
    generation: jint,
    request: JString<'_>,
) -> jboolean {
    let Ok(request) = java_string(&mut env, &request) else {
        return 0;
    };
    u8::from(
        session::get_workspace(handle)
            .is_some_and(|session| session.request(Some(generation as u32), &request)),
    )
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_workspaceReply(
    env: JNIEnv<'_>,
    _: JClass<'_>,
    handle: jlong,
) -> jstring {
    session::get_workspace(handle)
        .and_then(|session| session.take_reply(usize::MAX).ok().flatten())
        .and_then(|reply| env.new_string(reply).ok())
        .map_or(std::ptr::null_mut(), JString::into_raw)
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_frame(
    env: JNIEnv<'_>,
    _: JClass<'_>,
    handle: jlong,
    buffer: JByteBuffer<'_>,
    wait_ms: jint,
) -> jlong {
    let Some(session) = session::get(handle) else {
        return -1;
    };
    let Ok(address) = env.get_direct_buffer_address(&buffer) else {
        return -2;
    };
    let Ok(capacity) = env.get_direct_buffer_capacity(&buffer) else {
        return -2;
    };
    if address.is_null() || capacity == 0 || capacity > isize::MAX as usize {
        return -2;
    }
    // The decoder thread owns this direct buffer until the JNI call returns.
    let destination = unsafe { std::slice::from_raw_parts_mut(address, capacity) };
    session.frame(destination, wait_ms.max(0) as u32, true)
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_audio(
    env: JNIEnv<'_>,
    _: JClass<'_>,
    handle: jlong,
    buffer: JByteBuffer<'_>,
    wait_ms: jint,
) -> jlong {
    let Some(session) = session::get(handle) else {
        return -1;
    };
    let Ok(address) = env.get_direct_buffer_address(&buffer) else {
        return -2;
    };
    let Ok(capacity) = env.get_direct_buffer_capacity(&buffer) else {
        return -2;
    };
    if address.is_null() || capacity == 0 || capacity > isize::MAX as usize {
        return -2;
    }
    // The audio thread owns this direct buffer until the JNI call returns.
    let destination = unsafe { std::slice::from_raw_parts_mut(address, capacity) };
    session.audio_packet(destination, wait_ms.max(0) as u32, true)
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_playoutDelay(
    _: JNIEnv<'_>,
    _: JClass<'_>,
    handle: jlong,
    capture_us: jlong,
) -> jint {
    session::get(handle).map_or(0, |session| {
        session.playout_delay_us(capture_us as u64) as jint
    })
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_setStreamResolution(
    _: JNIEnv<'_>,
    _: JClass<'_>,
    handle: jlong,
    height: jint,
) -> jboolean {
    u8::from(u16::try_from(height).ok().is_some_and(|height| {
        session::get(handle).is_some_and(|session| session.set_stream_height(height))
    }))
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_input(
    _: JNIEnv<'_>,
    _: JClass<'_>,
    handle: jlong,
    kind: jint,
    a: jint,
    b: jint,
) -> jboolean {
    u8::from(session::get(handle).is_some_and(|session| session.record(kind, a, b)))
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_close(
    _: JNIEnv<'_>,
    _: JClass<'_>,
    handle: jlong,
) {
    session::close(handle);
}
