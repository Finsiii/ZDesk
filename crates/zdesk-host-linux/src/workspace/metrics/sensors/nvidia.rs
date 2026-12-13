use std::{
    ffi::{CStr, CString, c_char, c_int, c_uint, c_void},
    fs,
    path::Path,
};

use super::{Temperature, read_field};

const NVML_TEMPERATURE_GPU: c_uint = 0;
const MAX_PCI_DEVICES: usize = 512;
type Init = unsafe extern "C" fn() -> c_int;
type Shutdown = unsafe extern "C" fn() -> c_int;
type Device = unsafe extern "C" fn(*const c_char, *mut *mut c_void) -> c_int;
type TemperatureQuery = unsafe extern "C" fn(*mut c_void, c_uint, *mut c_uint) -> c_int;

pub(super) fn temperature(pci: &Path) -> Option<Temperature> {
    let mut selected = None;
    for (index, entry) in fs::read_dir(pci).ok()?.enumerate() {
        if index >= MAX_PCI_DEVICES {
            return None;
        }
        let entry = entry.ok()?;
        let base = entry.path();
        if read_field(&base.join("vendor")).as_deref() != Some("0x10de")
            || !read_field(&base.join("class")).is_some_and(|class| class.starts_with("0x03"))
        {
            continue;
        }
        // A PCI handle lookup can initialize other NVIDIA GPUs while looking for the target.
        if read_field(&base.join("power/runtime_status")).as_deref() != Some("active") {
            return None;
        }
        selected.get_or_insert_with(|| entry.file_name());
    }
    let address = CString::new(selected?.as_encoded_bytes()).ok()?;
    let library = Library::open()?;
    let init: Init = library.symbol(c"nvmlInit_v2")?;
    let shutdown: Shutdown = library.symbol(c"nvmlShutdown")?;
    let get_device: Device = library.symbol(c"nvmlDeviceGetHandleByPciBusId_v2")?;
    let query: TemperatureQuery = library.symbol(c"nvmlDeviceGetTemperature")?;
    // Only query the already active PCI device. NVML borrows the address and output values.
    unsafe {
        if init() != 0 {
            return None;
        }
        let mut gpu = std::ptr::null_mut();
        let mut celsius = 0;
        let success = get_device(address.as_ptr(), &mut gpu) == 0
            && !gpu.is_null()
            && query(gpu, NVML_TEMPERATURE_GPU, &mut celsius) == 0;
        shutdown();
        (success && celsius <= 200).then_some(Temperature {
            label: "NVIDIA GPU".into(),
            celsius: f64::from(celsius),
        })
    }
}

struct Library(*mut c_void);

impl Library {
    fn open() -> Option<Self> {
        // Open the installed NVIDIA driver library using the process loader paths.
        let handle = unsafe {
            libc::dlopen(
                c"libnvidia-ml.so.1".as_ptr(),
                libc::RTLD_NOW | libc::RTLD_LOCAL,
            )
        };
        (!handle.is_null()).then(|| Self(handle))
    }

    fn symbol<T: Copy>(&self, name: &CStr) -> Option<T> {
        // Each call uses the NVIDIA API signature for the named symbol while the library is open.
        let pointer = unsafe { libc::dlsym(self.0, name.as_ptr()) };
        (!pointer.is_null()).then(|| unsafe { std::mem::transmute_copy(&pointer) })
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // All function calls complete before unloading the library.
        unsafe { libc::dlclose(self.0) };
    }
}
