//! Files on the RDP clipboard, by way of IronRDP's own Windows clipboard. It is used for nothing
//! else, and has a thread to itself: whoever pastes waits for it while it waits for the server.

use ironrdp_cliprdr::backend::{ClipboardMessage, CliprdrBackend};

/// Takes the files off the clipboard and ends the thread when dropped.
#[derive(Debug)]
pub struct Running(#[cfg_attr(not(windows), allow(dead_code))] u32);

#[cfg(not(windows))]
pub fn start(
    _: impl Fn(ClipboardMessage) + Send + 'static,
) -> Option<(Box<dyn CliprdrBackend>, Running)> {
    None
}

#[cfg(windows)]
pub fn start(
    send: impl Fn(ClipboardMessage) + Send + 'static,
) -> Option<(Box<dyn CliprdrBackend>, Running)> {
    use std::{ptr::null_mut, sync::mpsc, time::Duration};

    use ironrdp_cliprdr::backend::ClipboardMessageProxy;
    use ironrdp_cliprdr_native::WinClipboard;
    use windows_sys::Win32::{
        System::{
            Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
            Threading::GetCurrentThreadId,
        },
        UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, TranslateMessage, MSG},
    };

    struct Proxy<F>(F);
    impl<F> std::fmt::Debug for Proxy<F> {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("Proxy")
        }
    }
    impl<F: Fn(ClipboardMessage) + Send> ClipboardMessageProxy for Proxy<F> {
        fn send_clipboard_message(&self, message: ClipboardMessage) {
            (self.0)(message);
        }
    }

    let (ready, started) = mpsc::channel();
    std::thread::spawn(move || {
        // SAFETY: undone at the end of this thread.
        if unsafe { CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED as u32) } < 0 {
            return;
        }
        if let Ok(clipboard) = WinClipboard::with_file_transfer(Proxy(send), true) {
            // This app decides itself when to tell a server.
            clipboard.set_announce_while_active(true);
            let backend = clipboard.backend_factory().build_cliprdr_backend();
            // SAFETY: no preconditions.
            let running = Running(unsafe { GetCurrentThreadId() });
            if ready.send((backend, running)).is_ok() {
                // SAFETY: a plain message loop.
                unsafe {
                    let mut message: MSG = std::mem::zeroed();
                    while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                        TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
            }
        }
        // SAFETY: initialized above, and the clipboard is gone.
        unsafe { CoUninitialize() };
    });
    started.recv_timeout(Duration::from_secs(5)).ok()
}

#[cfg(windows)]
impl Drop for Running {
    fn drop(&mut self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
        // SAFETY: safe for any thread, and this one only ends because of it.
        unsafe { PostThreadMessageW(self.0, WM_QUIT, 0, 0) };
    }
}
