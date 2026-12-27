//! Global `Ctrl+Alt+E` hotkey backed by Win32 `RegisterHotKey` on a dedicated message thread.
//!
//! Dropping [`HotkeyHandle`] unregisters the hotkey and stops the thread cleanly. Non-Windows
//! platforms get a safe no-op stub.

#[cfg(windows)]
mod imp {
    use std::sync::mpsc;
    use std::thread::JoinHandle;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_HOTKEY, WM_QUIT,
    };

    const HOTKEY_ID: i32 = 1;
    const VK_E: u32 = b'E' as u32;

    pub struct HotkeyHandle {
        thread_id: u32,
        join: Option<JoinHandle<()>>,
    }

    impl Drop for HotkeyHandle {
        fn drop(&mut self) {
            if self.thread_id != 0 {
                // SAFETY: `thread_id` belongs to our own live message-loop thread.
                unsafe {
                    let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
                }
            }
            if let Some(j) = self.join.take() {
                let _ = j.join();
            }
        }
    }

    pub fn register_open_hotkey(
        on_press: impl Fn() + Send + 'static,
    ) -> Result<HotkeyHandle, String> {
        let (ready_tx, ready_rx) = mpsc::channel::<Result<u32, String>>();
        let join = std::thread::Builder::new()
            .name("trailmix-hotkey".into())
            .spawn(move || {
                // Ensure the thread message queue exists before returning `tid`.
                let mut msg = MSG::default();
                // SAFETY: thread-local queue init with valid `msg` pointer.
                unsafe {
                    let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                    if let Err(e) =
                        RegisterHotKey(None, HOTKEY_ID, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_E)
                    {
                        let _ = ready_tx.send(Err(format!(
                            "Global shortcut Ctrl+Alt+E is already in use ({e})"
                        )));
                        return;
                    }
                    let tid = GetCurrentThreadId();
                    let _ = ready_tx.send(Ok(tid));
                    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                        if msg.message == WM_HOTKEY && msg.wParam.0 as i32 == HOTKEY_ID {
                            on_press();
                        }
                    }
                    let _ = UnregisterHotKey(None, HOTKEY_ID);
                }
            })
            .map_err(|e| format!("Could not start hotkey thread: {e}"))?;

        match ready_rx
            .recv()
            .map_err(|_| "Hotkey thread exited before reporting status".to_string())?
        {
            Ok(thread_id) => Ok(HotkeyHandle {
                thread_id,
                join: Some(join),
            }),
            Err(e) => {
                let _ = join.join();
                Err(e)
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub struct HotkeyHandle;

    pub fn register_open_hotkey(
        _on_press: impl Fn() + Send + 'static,
    ) -> Result<HotkeyHandle, String> {
        Ok(HotkeyHandle)
    }
}

pub use imp::{HotkeyHandle, register_open_hotkey};
