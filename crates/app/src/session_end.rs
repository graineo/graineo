//! Windows signs the user out or shuts down: graineo leaves the graphics driver before it is ended.
//!
//! winit does not pass `WM_ENDSESSION` on, and Windows ends the process once every window of it has answered – also in the
//! middle of work in the driver. A hidden window on a thread of its own gets the message as well and answers only when the
//! driver is empty ([`crate::gpu_guard::end_card_work`]). Edits are not its business: they are saved as they are made.

/// Starts the hidden window (Windows; elsewhere nothing: macOS and Linux end graineo through its window).
pub fn listen() {
    #[cfg(windows)]
    let _ = sysdirs::thread::Builder::new().name("session-end".into()).spawn(windows::run);
}

#[cfg(windows)]
mod windows {
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW, MSG, WM_ENDSESSION, WNDCLASSW};

    unsafe extern "system" fn on_message(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if message == WM_ENDSESSION && w != 0 {
            crate::crash_log::start_note("Windows ends the session");
            crate::gpu_guard::at_quit();
            crate::gpu_guard::end_card_work();
            return 0;
        }
        // SAFETY: hands the message on unchanged
        unsafe { DefWindowProcW(window, message, w, l) }
    }

    pub fn run() {
        let name: Vec<u16> = "graineo-session-end\0".encode_utf16().collect();
        // SAFETY: a top-level window that is never shown (message-only windows do not get the message), used on this
        // thread only; `name` outlives the calls
        unsafe {
            let module = GetModuleHandleW(std::ptr::null());
            let class = WNDCLASSW { lpfnWndProc: Some(on_message), hInstance: module, lpszClassName: name.as_ptr(), ..std::mem::zeroed() };
            if RegisterClassW(&class) == 0 {
                return;
            }
            let window = CreateWindowExW(0, name.as_ptr(), name.as_ptr(), 0, 0, 0, 0, 0, std::ptr::null_mut(), std::ptr::null_mut(), module, std::ptr::null());
            if window.is_null() {
                return;
            }
            let mut message: MSG = std::mem::zeroed();
            while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                DispatchMessageW(&message);
            }
        }
    }
}
