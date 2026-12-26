//! Settings of the C library's allocator.

/// From this size on, a buffer goes back to the system as soon as it is freed.
#[cfg(target_env = "gnu")]
const LARGE: core::ffi::c_int = 1024 * 1024;

/// Has large buffers go back to the system. By default glibc raises that size to the largest it has
/// freed, and then every thread that once needed 16 MiB to derive a key holds on to them.
pub fn return_large_buffers() {
    // SAFETY: `mallopt` takes two numbers by value and locks what it changes.
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, LARGE);
    }
}

/// Gives back to the system what many small buffers have left behind, which otherwise stays with
/// the thread that needed them. It takes a while, so it is for after something large.
pub fn return_free_memory() {
    // SAFETY: `malloc_trim` takes a number by value and locks what it changes.
    #[cfg(target_env = "gnu")]
    unsafe {
        libc::malloc_trim(0);
    }
}
