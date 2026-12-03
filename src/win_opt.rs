//! Low-overhead Windows process optimizations for gaming sessions.

#[cfg(target_os = "windows")]
mod imp {
    use core::ffi::c_void;

    const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
    const NORMAL_PRIORITY_CLASS: u32 = 0x0000_0020;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn SetPriorityClass(process: *mut c_void, priority_class: u32) -> i32;
        fn SetProcessWorkingSetSize(
            process: *mut c_void,
            min_working_set_size: usize,
            max_working_set_size: usize,
        ) -> i32;
    }

    pub fn set_gaming_priority(enabled: bool) {
        let class = if enabled {
            BELOW_NORMAL_PRIORITY_CLASS
        } else {
            NORMAL_PRIORITY_CLASS
        };
        // SAFETY: GetCurrentProcess returns a pseudo-handle valid for the current process.
        unsafe {
            let _ = SetPriorityClass(GetCurrentProcess(), class);
        }
    }

    pub fn trim_working_set() {
        // SAFETY: Passing usize::MAX (-1) for both bounds instructs Windows to trim unused pages.
        unsafe {
            let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    pub fn set_gaming_priority(_enabled: bool) {}
    pub fn trim_working_set() {}
}

pub use imp::{set_gaming_priority, trim_working_set};
