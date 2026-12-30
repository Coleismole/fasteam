//! What Windows may put into a crash report. It is here because both programs use this crate, and
//! the window has no `unsafe` code of its own.

use windows_sys::Win32::System::ErrorReporting::{WerSetFlags, WER_FAULT_REPORTING_FLAG_NOHEAP};

/// Call it first of all. Heap memory in a crash report could hold an account name or a password.
/// The setting is not passed on to other processes.
pub fn keep_heap_out_of_crash_reports() {
    // SAFETY: no pointers. If it fails, there is nothing better to do.
    unsafe { WerSetFlags(WER_FAULT_REPORTING_FLAG_NOHEAP) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::ErrorReporting::WerGetFlags;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    #[test]
    fn the_flag_is_set() {
        keep_heap_out_of_crash_reports();
        let mut flags = 0;
        // SAFETY: the handle of this process, and a live integer.
        let result = unsafe { WerGetFlags(GetCurrentProcess(), &mut flags) };
        assert_eq!((result, flags), (0, WER_FAULT_REPORTING_FLAG_NOHEAP));
    }
}
