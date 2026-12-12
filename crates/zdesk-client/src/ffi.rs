use std::{
    ffi::{CStr, c_char},
    path::Path,
    slice,
};

use anyhow::{Context, Result};
use zdesk_core::identity::Identity;

use crate::{connection::Selection, session, workspace};

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zdesk_identity(path: *const c_char, out: *mut u8, capacity: usize) -> i32 {
    let result = (|| -> Result<String> {
        let path = unsafe { nul_str(path) }?;
        Ok(Identity::load_or_generate(Path::new(path))?.public())
    })();
    match result {
        Ok(public) => unsafe { write_string(&public, out, capacity) },
        Err(error) => {
            unsafe { write_string(&format!("{error:#}"), out, capacity) };
            -1
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zdesk_open(
    path: *const c_char,
    address: *const c_char,
    pin: *const c_char,
    out: *mut u8,
    capacity: usize,
) -> i64 {
    unsafe {
        open_session(
            path,
            address,
            pin,
            out,
            capacity,
            session::open,
            Selection::Imported,
        )
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zdesk_open_workspace(
    path: *const c_char,
    address: *const c_char,
    pin: *const c_char,
    out: *mut u8,
    capacity: usize,
) -> i64 {
    unsafe {
        open_session(
            path,
            address,
            pin,
            out,
            capacity,
            workspace::open,
            Selection::Imported,
        )
    }
}

unsafe fn open_session(
    path: *const c_char,
    address: *const c_char,
    pin: *const c_char,
    out: *mut u8,
    capacity: usize,
    open: fn(&Path, &str, &str, Selection) -> Result<i64>,
    selection: Selection,
) -> i64 {
    let result = (|| -> Result<i64> {
        let path = unsafe { nul_str(path) }?;
        let address = unsafe { nul_str(address) }?;
        let pin = unsafe { nul_str(pin) }?;
        open(Path::new(path), address, pin, selection)
    })();
    match result {
        Ok(handle) => handle,
        Err(error) => {
            unsafe { write_string(&format!("{error:#}"), out, capacity) };
            0
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zdesk_details(handle: i64, out: *mut u8, capacity: usize) -> i32 {
    session::details(handle).map_or(-1, |details| unsafe {
        write_string(&details, out, capacity)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zdesk_workspace_request(handle: i64, request: *const c_char) -> i32 {
    unsafe { zdesk_workspace_request_for_generation(handle, 0, request) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zdesk_workspace_request_for_generation(
    handle: i64,
    generation: u32,
    request: *const c_char,
) -> i32 {
    let Ok(request) = (unsafe { nul_str(request) }) else {
        return 0;
    };
    i32::from(
        session::get_workspace(handle).is_some_and(|session| {
            session.request((generation != 0).then_some(generation), request)
        }),
    )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zdesk_workspace_reply(handle: i64, out: *mut u8, capacity: usize) -> i32 {
    let Some(session) = session::get_workspace(handle) else {
        return -1;
    };
    if out.is_null() || !(1..=isize::MAX as usize).contains(&capacity) {
        return -2;
    }
    match session.take_reply(capacity - 1) {
        Ok(Some(reply)) => unsafe { write_string(&reply, out, capacity) },
        Ok(None) => 0,
        Err(()) => -2,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zdesk_frame(
    handle: i64,
    out: *mut u8,
    capacity: usize,
    wait_ms: u32,
) -> i64 {
    unsafe { read_frame(handle, out, capacity, wait_ms, false) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zdesk_timed_frame(
    handle: i64,
    out: *mut u8,
    capacity: usize,
    wait_ms: u32,
) -> i64 {
    unsafe { read_frame(handle, out, capacity, wait_ms, true) }
}

unsafe fn read_frame(
    handle: i64,
    out: *mut u8,
    capacity: usize,
    wait_ms: u32,
    synchronized: bool,
) -> i64 {
    let Some(session) = session::get(handle) else {
        return -1;
    };
    if out.is_null() || capacity == 0 || capacity > isize::MAX as usize {
        return -2;
    }
    // The caller owns this writable buffer exclusively for the duration of the call.
    let output = unsafe { slice::from_raw_parts_mut(out, capacity) };
    session.frame(output, wait_ms, synchronized)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zdesk_audio(
    handle: i64,
    out: *mut u8,
    capacity: usize,
    wait_ms: u32,
) -> i32 {
    let metadata = unsafe { zdesk_timed_audio(handle, out, capacity, wait_ms) };
    if metadata < 0 {
        metadata as i32
    } else {
        (metadata & session::AUDIO_LENGTH_MASK) as i32
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zdesk_timed_audio(
    handle: i64,
    out: *mut u8,
    capacity: usize,
    wait_ms: u32,
) -> i64 {
    unsafe { read_audio(handle, out, capacity, wait_ms, false) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn zdesk_synchronized_audio(
    handle: i64,
    out: *mut u8,
    capacity: usize,
    wait_ms: u32,
) -> i64 {
    unsafe { read_audio(handle, out, capacity, wait_ms, true) }
}

unsafe fn read_audio(
    handle: i64,
    out: *mut u8,
    capacity: usize,
    wait_ms: u32,
    synchronized: bool,
) -> i64 {
    let Some(session) = session::get(handle) else {
        return -1;
    };
    if out.is_null() || capacity == 0 || capacity > isize::MAX as usize {
        return -2;
    }
    // The caller owns the writable packet buffer for the duration of the call.
    let output = unsafe { slice::from_raw_parts_mut(out, capacity) };
    session.audio_packet(output, wait_ms, synchronized)
}

#[unsafe(no_mangle)]
pub extern "C" fn zdesk_playout_delay(handle: i64, capture_us: u64) -> u32 {
    session::get(handle).map_or(0, |session| session.playout_delay_us(capture_us))
}

#[unsafe(no_mangle)]
pub extern "C" fn zdesk_input(handle: i64, kind: i32, a: i32, b: i32) -> i32 {
    i32::from(session::get(handle).is_some_and(|session| session.record(kind, a, b)))
}

#[unsafe(no_mangle)]
pub extern "C" fn zdesk_close(handle: i64) {
    session::close(handle);
}

unsafe fn nul_str<'a>(value: *const c_char) -> Result<&'a str> {
    anyhow::ensure!(!value.is_null(), "missing C string");
    // The ABI requires each input string to be valid through its terminating NUL.
    unsafe { CStr::from_ptr(value) }
        .to_str()
        .context("invalid UTF-8")
}

unsafe fn write_string(text: &str, out: *mut u8, capacity: usize) -> i32 {
    if out.is_null() || capacity == 0 || capacity > isize::MAX as usize {
        return -2;
    }
    // Text results are UTF-8 and NUL terminated.
    let output = unsafe { slice::from_raw_parts_mut(out, capacity) };
    if text.len() >= output.len() {
        output[0] = 0;
        return -2;
    }
    output[..text.len()].copy_from_slice(text.as_bytes());
    output[text.len()] = 0;
    text.len() as i32
}
