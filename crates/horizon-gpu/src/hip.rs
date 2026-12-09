//! The HIP runtime, loaded from the AMD driver at run time.
//!
//! Nothing links against HIP: a machine without an AMD driver (or with one too
//! old) gets an error from [`Hip::open`] and the caller stays on the CPU.
use crate::GpuError;
use libloading::Library;
use std::{
    ffi::{CStr, c_char, c_int, c_uint, c_void},
    sync::Arc,
};

type Status = c_int;
type Raw = *mut c_void;

/// Library names, newest runtime first.
#[cfg(windows)]
const LIBRARIES: &[&str] = &["amdhip64_7.dll", "amdhip64_6.dll", "amdhip64.dll"];
#[cfg(not(windows))]
const LIBRARIES: &[&str] = &["libamdhip64.so.7", "libamdhip64.so.6", "libamdhip64.so"];

struct Api {
    init: unsafe extern "C" fn(c_uint) -> Status,
    get_device_count: unsafe extern "C" fn(*mut c_int) -> Status,
    set_device: unsafe extern "C" fn(c_int) -> Status,
    device_get_name: unsafe extern "C" fn(*mut c_char, c_int, c_int) -> Status,
    error_string: unsafe extern "C" fn(Status) -> *const c_char,
    module_load_data: unsafe extern "C" fn(*mut Raw, *const c_void) -> Status,
    module_unload: unsafe extern "C" fn(Raw) -> Status,
    module_get_function: unsafe extern "C" fn(*mut Raw, Raw, *const c_char) -> Status,
    malloc: unsafe extern "C" fn(*mut Raw, usize) -> Status,
    free: unsafe extern "C" fn(Raw) -> Status,
    host_malloc: unsafe extern "C" fn(*mut Raw, usize, c_uint) -> Status,
    host_free: unsafe extern "C" fn(Raw) -> Status,
    memcpy_htod: unsafe extern "C" fn(Raw, *const c_void, usize) -> Status,
    memcpy_dtoh: unsafe extern "C" fn(*mut c_void, Raw, usize) -> Status,
    mem_get_info: unsafe extern "C" fn(*mut usize, *mut usize) -> Status,
    module_launch_kernel: unsafe extern "C" fn(
        Raw,
        c_uint,
        c_uint,
        c_uint,
        c_uint,
        c_uint,
        c_uint,
        c_uint,
        Raw,
        *mut *mut c_void,
        *mut *mut c_void,
    ) -> Status,
    device_synchronize: unsafe extern "C" fn() -> Status,
    set_device_flags: unsafe extern "C" fn(c_uint) -> Status,
}

/// `hipDeviceScheduleBlockingSync`: a thread waiting for the device sleeps
/// instead of spinning, leaving its core to the game.
const SCHEDULE_BLOCKING_SYNC: c_uint = 0x4;

/// One AMD GPU through HIP.
pub struct Hip {
    api: Api,
    device: c_int,
    name: String,
    // Last: the function pointers above point into it.
    _library: Library,
}

// SAFETY: HIP's runtime API is thread-safe; every call first selects the device
// on the calling thread (`select`).
unsafe impl Send for Hip {}
unsafe impl Sync for Hip {}

impl Hip {
    /// Loads the driver's HIP runtime and opens its first device.
    pub fn open() -> Result<Arc<Self>, GpuError> {
        let library = LIBRARIES
            .iter()
            // SAFETY: loading AMD's runtime library runs only its own initialisers.
            .find_map(|name| unsafe { Library::new(name) }.ok())
            .ok_or_else(|| GpuError::new("no HIP runtime (amdhip64) found"))?;
        // SAFETY: each symbol is the HIP runtime's C function of this signature.
        let api = unsafe {
            macro_rules! load {
                ($name:literal) => {
                    *library
                        .get(concat!($name, "\0").as_bytes())
                        .map_err(|e| GpuError::new(format!("HIP runtime lacks {}: {e}", $name)))?
                };
            }
            Api {
                init: load!("hipInit"),
                get_device_count: load!("hipGetDeviceCount"),
                set_device: load!("hipSetDevice"),
                device_get_name: load!("hipDeviceGetName"),
                error_string: load!("hipGetErrorString"),
                module_load_data: load!("hipModuleLoadData"),
                module_unload: load!("hipModuleUnload"),
                module_get_function: load!("hipModuleGetFunction"),
                malloc: load!("hipMalloc"),
                free: load!("hipFree"),
                host_malloc: load!("hipHostMalloc"),
                host_free: load!("hipHostFree"),
                memcpy_htod: load!("hipMemcpyHtoD"),
                memcpy_dtoh: load!("hipMemcpyDtoH"),
                mem_get_info: load!("hipMemGetInfo"),
                module_launch_kernel: load!("hipModuleLaunchKernel"),
                device_synchronize: load!("hipDeviceSynchronize"),
                set_device_flags: load!("hipSetDeviceFlags"),
            }
        };
        let mut hip = Self {
            api,
            device: 0,
            name: String::new(),
            _library: library,
        };
        // SAFETY: plain HIP calls with valid out pointers.
        unsafe {
            hip.check((hip.api.init)(0), "hipInit")?;
            let mut count = 0;
            hip.check((hip.api.get_device_count)(&mut count), "hipGetDeviceCount")?;
            if count < 1 {
                return Err(GpuError::new("HIP sees no device"));
            }
            // Before the device's context starts; a failure (one already started
            // in this process) leaves the default, which only costs CPU time.
            let _ = (hip.api.set_device_flags)(SCHEDULE_BLOCKING_SYNC);
            let mut name = [0 as c_char; 256];
            hip.check(
                (hip.api.device_get_name)(name.as_mut_ptr(), name.len() as c_int, hip.device),
                "hipDeviceGetName",
            )?;
            hip.name = CStr::from_ptr(name.as_ptr()).to_string_lossy().into_owned();
        }
        Ok(Arc::new(hip))
    }

    /// The device's marketing name, as the driver gives it.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Free and total device memory in bytes.
    pub fn memory(&self) -> Result<(usize, usize), GpuError> {
        self.select()?;
        let (mut free, mut total) = (0, 0);
        // SAFETY: valid out pointers.
        self.check(
            unsafe { (self.api.mem_get_info)(&mut free, &mut total) },
            "hipMemGetInfo",
        )?;
        Ok((free, total))
    }

    fn select(&self) -> Result<(), GpuError> {
        // SAFETY: the device index was checked at open.
        self.check(
            unsafe { (self.api.set_device)(self.device) },
            "hipSetDevice",
        )
    }

    fn check(&self, status: Status, call: &str) -> Result<(), GpuError> {
        if status == 0 {
            return Ok(());
        }
        // SAFETY: hipGetErrorString returns a static C string for any status.
        let text = unsafe { CStr::from_ptr((self.api.error_string)(status)) };
        Err(GpuError::new(format!(
            "{call} failed: {} ({status})",
            text.to_string_lossy()
        )))
    }

    /// Loads a code object (or a bundle of them, one per architecture).
    pub fn load_module(self: &Arc<Self>, image: &[u8]) -> Result<Module, GpuError> {
        if image.is_empty() {
            return Err(GpuError::new("this build has no HIP code objects"));
        }
        self.select()?;
        let mut raw = std::ptr::null_mut();
        // SAFETY: `image` is a whole code object or bundle, alive for the call.
        self.check(
            unsafe { (self.api.module_load_data)(&mut raw, image.as_ptr().cast()) },
            "hipModuleLoadData",
        )?;
        Ok(Module {
            hip: self.clone(),
            raw,
        })
    }

    /// Allocates `len` bytes of device memory.
    pub fn alloc(self: &Arc<Self>, len: usize) -> Result<Buffer, GpuError> {
        self.select()?;
        let mut raw = std::ptr::null_mut();
        // SAFETY: valid out pointer; a zero-size request still yields a freeable pointer.
        self.check(
            unsafe { (self.api.malloc)(&mut raw, len.max(1)) },
            "hipMalloc",
        )?;
        Ok(Buffer {
            hip: self.clone(),
            raw,
            len,
        })
    }

    /// Allocates a buffer holding a copy of `data`.
    pub fn upload<T: Copy>(self: &Arc<Self>, data: &[T]) -> Result<Buffer, GpuError> {
        let buffer = self.alloc(std::mem::size_of_val(data))?;
        buffer.write(data)?;
        Ok(buffer)
    }

    /// Allocates `len` bytes of page-locked host memory, which the device
    /// copies to and from at full bus speed (pageable memory goes through a
    /// staging copy).
    pub fn alloc_host(self: &Arc<Self>, len: usize) -> Result<HostBuffer, GpuError> {
        self.select()?;
        let mut raw = std::ptr::null_mut();
        // SAFETY: valid out pointer; flags 0 is hipHostMallocDefault.
        self.check(
            unsafe { (self.api.host_malloc)(&mut raw, len.max(1), 0) },
            "hipHostMalloc",
        )?;
        Ok(HostBuffer {
            hip: self.clone(),
            raw,
            len,
        })
    }

    /// Waits for every launched kernel to finish.
    pub fn synchronize(&self) -> Result<(), GpuError> {
        self.select()?;
        // SAFETY: no arguments.
        self.check(
            unsafe { (self.api.device_synchronize)() },
            "hipDeviceSynchronize",
        )
    }
}

/// A loaded code object.
pub struct Module {
    hip: Arc<Hip>,
    raw: Raw,
}

// SAFETY: a module handle may be used from any thread of the process.
unsafe impl Send for Module {}
unsafe impl Sync for Module {}

impl Module {
    pub fn function(&self, name: &str) -> Result<Function<'_>, GpuError> {
        let name = std::ffi::CString::new(name).map_err(|_| GpuError::new("bad kernel name"))?;
        self.hip.select()?;
        let mut raw = std::ptr::null_mut();
        // SAFETY: the module is loaded; `name` is a C string.
        self.hip.check(
            unsafe { (self.hip.api.module_get_function)(&mut raw, self.raw, name.as_ptr()) },
            "hipModuleGetFunction",
        )?;
        Ok(Function { module: self, raw })
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: loaded by hipModuleLoadData and not yet unloaded.
        unsafe { (self.hip.api.module_unload)(self.raw) };
    }
}

/// A kernel of a [`Module`].
pub struct Function<'a> {
    module: &'a Module,
    raw: Raw,
}

impl Function<'_> {
    /// Launches over `threads` threads in blocks of `block`, and waits.
    ///
    /// # Safety
    /// `args` must point at values matching the kernel's parameters, in order,
    /// and every device pointer among them must stay alive until it returns.
    pub unsafe fn launch(
        &self,
        threads: usize,
        block: u32,
        args: &mut [*mut c_void],
    ) -> Result<(), GpuError> {
        let hip = &self.module.hip;
        hip.select()?;
        let grid = threads.div_ceil(block as usize) as c_uint;
        // SAFETY: the caller vouches for `args`.
        hip.check(
            unsafe {
                (hip.api.module_launch_kernel)(
                    self.raw,
                    grid,
                    1,
                    1,
                    block,
                    1,
                    1,
                    0,
                    std::ptr::null_mut(),
                    args.as_mut_ptr(),
                    std::ptr::null_mut(),
                )
            },
            "hipModuleLaunchKernel",
        )?;
        hip.synchronize()
    }
}

/// Device memory, freed on drop.
pub struct Buffer {
    hip: Arc<Hip>,
    raw: Raw,
    len: usize,
}

// SAFETY: device memory may be used from any thread of the process.
unsafe impl Send for Buffer {}
unsafe impl Sync for Buffer {}

impl Buffer {
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    /// The device address, for a kernel argument.
    /// A pointer to the device pointer, as a kernel's argument array takes it.
    pub fn arg(&self) -> *mut c_void {
        (&raw const self.raw).cast_mut().cast()
    }
    pub fn device_ptr(&self) -> *mut c_void {
        self.raw
    }
    pub fn write<T: Copy>(&self, data: &[T]) -> Result<(), GpuError> {
        let bytes = std::mem::size_of_val(data);
        if bytes > self.len {
            return Err(GpuError::new("write past the end of a device buffer"));
        }
        self.hip.select()?;
        // SAFETY: `bytes` fits both the buffer and `data`.
        self.hip.check(
            unsafe { (self.hip.api.memcpy_htod)(self.raw, data.as_ptr().cast(), bytes) },
            "hipMemcpyHtoD",
        )
    }
    pub fn read<T: Copy>(&self, out: &mut [T]) -> Result<(), GpuError> {
        let bytes = std::mem::size_of_val(out);
        if bytes > self.len {
            return Err(GpuError::new("read past the end of a device buffer"));
        }
        self.hip.select()?;
        // SAFETY: `bytes` fits both the buffer and `out`; any bit pattern the
        // kernels write is a valid `T` for the plain number types used here.
        self.hip.check(
            unsafe { (self.hip.api.memcpy_dtoh)(out.as_mut_ptr().cast(), self.raw, bytes) },
            "hipMemcpyDtoH",
        )
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: allocated by hipMalloc and not yet freed.
        unsafe { (self.hip.api.free)(self.raw) };
    }
}

/// Page-locked host memory, freed on drop.
pub struct HostBuffer {
    hip: Arc<Hip>,
    raw: Raw,
    len: usize,
}

// SAFETY: plain host memory, owned by this value.
unsafe impl Send for HostBuffer {}
unsafe impl Sync for HostBuffer {}

impl HostBuffer {
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    /// The first `count` `f32`s.
    pub fn f32s(&self, count: usize) -> &[f32] {
        assert!(count * 4 <= self.len, "past the end of a host buffer");
        // SAFETY: inside the allocation, which hipHostMalloc aligns for any type;
        // every bit pattern is an f32.
        unsafe { std::slice::from_raw_parts(self.raw.cast::<f32>(), count) }
    }
    pub fn f32s_mut(&mut self, count: usize) -> &mut [f32] {
        assert!(count * 4 <= self.len, "past the end of a host buffer");
        // SAFETY: as `f32s`, borrowed mutably.
        unsafe { std::slice::from_raw_parts_mut(self.raw.cast::<f32>(), count) }
    }
}

impl Drop for HostBuffer {
    fn drop(&mut self) {
        // SAFETY: allocated by hipHostMalloc and not yet freed.
        unsafe { (self.hip.api.host_free)(self.raw) };
    }
}
