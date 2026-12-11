use std::{ffi::c_void, ptr::NonNull};

use jni::{
    JNIEnv,
    objects::{JClass, JObject},
    sys::{self, jint, jlong},
};

#[repr(C)]
struct WindowBuffer {
    width: i32,
    height: i32,
    stride: i32,
    format: i32,
    bits: *mut c_void,
    reserved: [u32; 6],
}

#[link(name = "android")]
unsafe extern "C" {
    fn ANativeWindow_fromSurface(env: *mut sys::JNIEnv, surface: sys::jobject) -> *mut c_void;
    fn ANativeWindow_release(window: *mut c_void);
    fn ANativeWindow_setBuffersGeometry(
        window: *mut c_void,
        width: i32,
        height: i32,
        format: i32,
    ) -> i32;
    fn ANativeWindow_lock(
        window: *mut c_void,
        buffer: *mut WindowBuffer,
        dirty: *mut c_void,
    ) -> i32;
    fn ANativeWindow_unlockAndPost(window: *mut c_void) -> i32;
}

const RGBA_8888: i32 = 1;

struct Plane<'a> {
    bytes: &'a [u8],
    row: usize,
    pixel: usize,
}

impl<'a> Plane<'a> {
    #[inline]
    fn at(&self, x: usize, y: usize) -> i32 {
        i32::from(self.bytes[y * self.row + x * self.pixel])
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_openWindow(
    env: JNIEnv<'_>,
    _: JClass<'_>,
    surface: JObject<'_>,
    width: jint,
    height: jint,
) -> jlong {
    if !(1..=1920).contains(&width) || !(1..=1080).contains(&height) {
        return 0;
    }
    // Android creates a reference for the decoder thread to release.
    let window = unsafe { ANativeWindow_fromSurface(env.get_raw(), surface.as_raw()) };
    if window.is_null() {
        return 0;
    }
    if unsafe { ANativeWindow_setBuffersGeometry(window, width, height, RGBA_8888) } != 0 {
        unsafe { ANativeWindow_release(window) };
        return 0;
    }
    window as jlong
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_closeWindow(
    _: JNIEnv<'_>,
    _: JClass<'_>,
    handle: jlong,
) {
    if handle != 0 {
        // Only the thread which owns the window handle can release it.
        unsafe { ANativeWindow_release(handle as *mut c_void) };
    }
}

struct SoftwareDecoder {
    decoder: openh264::decoder::Decoder,
    wait_for_keyframe: bool,
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_openSoftwareDecoder(
    _: JNIEnv<'_>,
    _: JClass<'_>,
) -> jlong {
    match openh264::decoder::Decoder::new() {
        Ok(decoder) => Box::into_raw(Box::new(SoftwareDecoder {
            decoder,
            wait_for_keyframe: true,
        })) as jlong,
        Err(_) => 0,
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_closeSoftwareDecoder(
    _: JNIEnv<'_>,
    _: JClass<'_>,
    handle: jlong,
) {
    if handle != 0 {
        // Kotlin owns this handle on its decoder thread and closes it once.
        unsafe { drop(Box::from_raw(handle as *mut SoftwareDecoder)) };
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_com_zerobits_zdesk_NativeCore_softwareFrame(
    _: JNIEnv<'_>,
    _: JClass<'_>,
    session: jlong,
    handle: jlong,
    window: jlong,
) -> jint {
    use openh264::formats::YUVSource;

    let Some(session) = crate::session::get(session) else {
        return -1;
    };
    let window = window as *mut c_void;
    if window.is_null() || handle == 0 {
        return -2;
    }
    let frame = match session.next_frame(30) {
        Ok(Some(frame)) => frame,
        Ok(None) => return 0,
        Err(()) => return -1,
    };
    // All calls for this handle run serially on the Kotlin decoder thread.
    let decoder = unsafe { &mut *(handle as *mut SoftwareDecoder) };
    if decoder.wait_for_keyframe && !frame.keyframe {
        return 0;
    }
    decoder.wait_for_keyframe = false;
    let image = match decoder.decoder.decode(&frame.encoded) {
        Ok(Some(image)) => image,
        Ok(None) => return 0,
        Err(_) => {
            decoder.wait_for_keyframe = true;
            return 0;
        }
    };
    let (width, height) = image.dimensions();
    if !(1..=1920).contains(&width) || !(1..=1080).contains(&height) {
        return -3;
    }
    let (y, u, v) = image.strides();
    let luma = Plane {
        bytes: image.y(),
        row: y,
        pixel: 1,
    };
    let blue = Plane {
        bytes: image.u(),
        row: u,
        pixel: 1,
    };
    let red = Plane {
        bytes: image.v(),
        row: v,
        pixel: 1,
    };
    let result = blit(window, width, height, luma, blue, red);
    if result == 0 { 1 } else { result }
}

fn blit(
    window: *mut c_void,
    width: usize,
    height: usize,
    y: Plane<'_>,
    u: Plane<'_>,
    v: Plane<'_>,
) -> i32 {
    let mut buffer = std::mem::MaybeUninit::<WindowBuffer>::uninit();
    // The decoder thread holds the only window reference exposed through JNI.
    if unsafe { ANativeWindow_lock(window, buffer.as_mut_ptr(), std::ptr::null_mut()) } != 0 {
        return -6;
    }
    let buffer = unsafe { buffer.assume_init() };
    let valid = (|| {
        let stride = usize::try_from(buffer.stride).ok()?;
        let rows = usize::try_from(buffer.height).ok()?;
        let address = NonNull::new(buffer.bits.cast::<u8>())?;
        if stride < width
            || rows < height
            || buffer.width < width as i32
            || buffer.format != RGBA_8888
        {
            return None;
        }
        let step = stride.checked_mul(4)?;
        let bytes = step.checked_mul(height)?.min(isize::MAX as usize);
        if bytes != step * height {
            return None;
        }
        // ANativeWindow owns the writable buffer until unlockAndPost.
        let pixels = unsafe { std::slice::from_raw_parts_mut(address.as_ptr(), bytes) };
        for (row, output) in pixels.chunks_exact_mut(step).enumerate() {
            for (column, rgba) in output[..width * 4].chunks_exact_mut(4).enumerate() {
                let luma = 298 * (y.at(column, row) - 16).max(0);
                let cb = u.at(column / 2, row / 2) - 128;
                let cr = v.at(column / 2, row / 2) - 128;
                let clamp = |value: i32| ((value + 128) >> 8).clamp(0, 255) as u8;
                rgba.copy_from_slice(&[
                    clamp(luma + 409 * cr),
                    clamp(luma - 100 * cb - 208 * cr),
                    clamp(luma + 516 * cb),
                    255,
                ]);
            }
        }
        Some(())
    })()
    .is_some();
    let posted = unsafe { ANativeWindow_unlockAndPost(window) };
    if valid { posted } else { -7 }
}
