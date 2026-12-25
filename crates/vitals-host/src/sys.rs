#[cfg(windows)]
mod imp {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryPerformanceCounter(count: *mut i64) -> i32;
        fn QueryPerformanceFrequency(frequency: *mut i64) -> i32;
        fn CreateFileMappingW(
            file: *mut c_void,
            security: *const c_void,
            protect: u32,
            high: u32,
            low: u32,
            name: *const u16,
        ) -> *mut c_void;
        fn OpenFileMappingW(access: u32, inherit: i32, name: *const u16) -> *mut c_void;
        fn MapViewOfFile(mapping: *mut c_void, access: u32, high: u32, low: u32, bytes: usize) -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    const PAGE_READWRITE: u32 = 4;
    const FILE_MAP_WRITE_READ: u32 = 6;
    const INVALID_HANDLE: *mut c_void = -1isize as *mut c_void;

    /// In ticks. See [`frequency`].
    #[inline]
    pub fn now() -> u64 {
        let mut count = 0;
        // SAFETY: writes one i64.
        unsafe { QueryPerformanceCounter(&mut count) };
        count as u64
    }

    /// Ticks of [`now`] per second.
    pub fn frequency() -> u64 {
        let mut frequency = 0;
        // SAFETY: writes one i64.
        unsafe { QueryPerformanceFrequency(&mut frequency) };
        frequency.max(1) as u64
    }

    fn wide(pid: u32) -> Vec<u16> {
        format!("Local\\VItals-1-{pid}\0").encode_utf16().collect()
    }

    /// The view is never unmapped, so the pointer stays valid.
    pub fn map(pid: u32, bytes: usize, create: bool) -> Option<*mut u8> {
        let name = wide(pid);
        // SAFETY: the name is NUL-terminated and the handles are checked.
        unsafe {
            let mapping = if create {
                CreateFileMappingW(
                    INVALID_HANDLE,
                    std::ptr::null(),
                    PAGE_READWRITE,
                    0,
                    bytes as u32,
                    name.as_ptr(),
                )
            } else {
                OpenFileMappingW(FILE_MAP_WRITE_READ, 0, name.as_ptr())
            };
            if mapping.is_null() {
                return None;
            }
            let view = MapViewOfFile(mapping, FILE_MAP_WRITE_READ, 0, 0, bytes);
            if view.is_null() {
                CloseHandle(mapping);
                return None;
            }
            // The handle stays open on purpose. Closing it could free the name while others still need it.
            Some(view.cast())
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::sync::OnceLock;
    use std::time::Instant;

    pub fn now() -> u64 {
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_nanos() as u64
    }

    pub fn frequency() -> u64 {
        1_000_000_000
    }

    pub fn map(_pid: u32, _bytes: usize, _create: bool) -> Option<*mut u8> {
        None
    }
}

pub(crate) use imp::map;
pub use imp::{frequency, now};
