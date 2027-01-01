//! Not about the log. It sits here because all our programs use this crate, and the window has no
//! `unsafe` of its own.

use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;

/// Puts the windows of this process behind the taskbar button of `id`. Call it before the first
/// window, and not in a mock. False if Windows refuses; nothing but the button is wrong then.
#[allow(unsafe_code)]
pub fn set_app_id(id: &str) -> bool {
    let id: Vec<u16> = id.encode_utf16().chain(Some(0)).collect();
    // SAFETY: a zero-terminated string that outlives the call.
    unsafe { SetCurrentProcessExplicitAppUserModelID(id.as_ptr()) >= 0 }
}

#[cfg(test)]
mod tests {
    #[test]
    #[allow(unsafe_code)]
    fn windows_knows_the_id_afterwards() {
        use windows_sys::Win32::System::Com::CoTaskMemFree;
        use windows_sys::Win32::UI::Shell::GetCurrentProcessExplicitAppUserModelID;
        assert!(super::set_app_id("Hushwisp.Test"));
        let mut text = std::ptr::null_mut();
        // SAFETY: `text` receives a zero-terminated string that we free.
        let read = unsafe {
            assert!(GetCurrentProcessExplicitAppUserModelID(&mut text) >= 0);
            let len = (0..).take_while(|i| *text.add(*i) != 0).count();
            let read = String::from_utf16(std::slice::from_raw_parts(text, len)).unwrap();
            CoTaskMemFree(text.cast());
            read
        };
        assert_eq!(read, "Hushwisp.Test");
    }
}
