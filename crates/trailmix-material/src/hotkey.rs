//! Global open/raise hotkey backed by Win32 `RegisterHotKey` on a dedicated message thread.
//!
//! Dropping [`HotkeyHandle`] unregisters the hotkey and stops the thread cleanly. Non-Windows
//! platforms get a safe no-op stub.

/// Maps a lowercase key name (from `trailmix_commands::Chord::key`) to a Win32 virtual-key code.
pub fn parse_vk(key: &str) -> Option<u32> {
    let lower = key.to_ascii_lowercase();
    if lower.len() == 1 {
        let b = lower.as_bytes()[0];
        if b.is_ascii_lowercase() {
            return Some(b.to_ascii_uppercase() as u32);
        }
        if b.is_ascii_digit() {
            return Some(b as u32);
        }
    }
    if let Some(rest) = lower.strip_prefix('f')
        && let Ok(n) = rest.parse::<u32>()
        && (1..=24).contains(&n)
    {
        return Some(0x6F + n); // VK_F1 = 0x70 .. VK_F24 = 0x87
    }
    match lower.as_str() {
        "space" => Some(0x20),
        "enter" => Some(0x0D),
        "tab" => Some(0x09),
        "escape" => Some(0x1B),
        "backspace" => Some(0x08),
        "delete" => Some(0x2E),
        "insert" => Some(0x2D),
        "home" => Some(0x24),
        "end" => Some(0x23),
        "pageup" => Some(0x21),
        "pagedown" => Some(0x22),
        "left" => Some(0x25),
        "up" => Some(0x26),
        "right" => Some(0x27),
        "down" => Some(0x28),
        "contextmenu" => Some(0x5D),
        "printscreen" => Some(0x2C),
        "pause" => Some(0x13),
        "-" => Some(0xBD),
        "=" => Some(0xBB),
        "[" => Some(0xDB),
        "]" => Some(0xDD),
        "\\" => Some(0xDC),
        ";" => Some(0xBA),
        "'" => Some(0xDE),
        "," => Some(0xBC),
        "." => Some(0xBE),
        "/" => Some(0xBF),
        "`" => Some(0xC0),
        _ => None,
    }
}

#[cfg(windows)]
mod imp {
    use super::parse_vk;
    use std::sync::mpsc;
    use std::thread::JoinHandle;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey,
        UnregisterHotKey,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_HOTKEY, WM_QUIT,
    };

    const HOTKEY_ID: i32 = 1;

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

    pub fn register_hotkey(
        ctrl: bool,
        alt: bool,
        shift: bool,
        key: &str,
        display: String,
        on_press: impl Fn() + Send + 'static,
    ) -> Result<HotkeyHandle, String> {
        if !(ctrl || alt || shift) {
            return Err("Global hotkey needs at least one modifier (Ctrl, Alt, or Shift)".into());
        }
        let Some(vk) = parse_vk(key) else {
            return Err(format!("Unsupported global hotkey key: `{key}`"));
        };
        let mut mods: HOT_KEY_MODIFIERS = MOD_NOREPEAT;
        if ctrl {
            mods |= MOD_CONTROL;
        }
        if alt {
            mods |= MOD_ALT;
        }
        if shift {
            mods |= MOD_SHIFT;
        }
        let (ready_tx, ready_rx) = mpsc::channel::<Result<u32, String>>();
        let join = std::thread::Builder::new()
            .name("trailmix-hotkey".into())
            .spawn(move || {
                let mut msg = MSG::default();
                // SAFETY: thread-local queue init with valid `msg` pointer.
                unsafe {
                    let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                    if let Err(e) = RegisterHotKey(None, HOTKEY_ID, mods, vk) {
                        let _ = ready_tx.send(Err(format!(
                            "Global shortcut {display} is already in use ({e})"
                        )));
                        return;
                    }
                    let tid = GetCurrentThreadId();
                    let _ = ready_tx.send(Ok(tid));
                    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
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

    pub fn register_hotkey(
        _ctrl: bool,
        _alt: bool,
        _shift: bool,
        _key: &str,
        _display: String,
        _on_press: impl Fn() + Send + 'static,
    ) -> Result<HotkeyHandle, String> {
        Ok(HotkeyHandle)
    }
}

pub use imp::{HotkeyHandle, register_hotkey};

#[cfg(test)]
mod tests {
    use super::parse_vk;

    #[test]
    fn parses_letters_digits_function_and_named_keys() {
        assert_eq!(parse_vk("e"), Some(b'E' as u32));
        assert_eq!(parse_vk("E"), Some(b'E' as u32));
        assert_eq!(parse_vk("5"), Some(b'5' as u32));
        assert_eq!(parse_vk("f1"), Some(0x70));
        assert_eq!(parse_vk("f12"), Some(0x7B));
        assert_eq!(parse_vk("f13"), Some(0x7C));
        assert_eq!(parse_vk("f24"), Some(0x87));
        assert_eq!(parse_vk("f25"), None);
        assert_eq!(parse_vk("space"), Some(0x20));
        assert_eq!(parse_vk("left"), Some(0x25));
        assert_eq!(parse_vk("down"), Some(0x28));
        assert_eq!(parse_vk("contextmenu"), Some(0x5D));
        assert_eq!(parse_vk(","), Some(0xBC));
        assert_eq!(parse_vk(";"), Some(0xBA));
        assert_eq!(parse_vk(""), None);
    }
}
