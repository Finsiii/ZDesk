use std::path::Path;

use jni::{
    JNIEnv,
    objects::{JByteBuffer, JClass, JString},
    sys::{jboolean, jint, jlong, jstring},
};
use zdesk_core::{identity::Identity, lan_link::LanLink};

use crate::{connection::Selection, session, workspace};

fn java_string(env: &mut JNIEnv<'_>, value: &JString<'_>) -> jni::errors::Result<String> {
    Ok(env.get_string(value)?.into())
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

fn open_session(
    mut env: JNIEnv<'_>,
    identity: JString<'_>,
    address: JString<'_>,
    pinned: JString<'_>,
    open: fn(&Path, &str, &str, Selection) -> anyhow::Result<i64>,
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
    request: JString<'_>,
) -> jboolean {
    let Ok(request) = java_string(&mut env, &request) else {
        return 0;
    };
    u8::from(session::get_workspace(handle).is_some_and(|session| session.request(&request)))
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
    session.frame(destination, wait_ms.max(0) as u32)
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
    session.audio_packet(destination, wait_ms.max(0) as u32)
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
