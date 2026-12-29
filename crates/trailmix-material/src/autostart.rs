//! Per-user auto-start on login (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`).
//!
//! Requires no administrator privileges and uses `"<exe>" --background` when `start_in_background`
//! is enabled. Non-Windows platforms get safe stubs.

use std::path::Path;

/// Formats the Run-key command string for `exe`.
pub fn run_command_for(exe: &Path, start_in_background: bool) -> String {
    let quoted = format!("\"{}\"", exe.display());
    if start_in_background {
        format!("{quoted} --background")
    } else {
        quoted
    }
}

#[cfg(windows)]
mod imp {
    use super::run_command_for;
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
        RegSetValueExW,
    };
    use windows::core::w;

    const VALUE_NAME: windows::core::PCWSTR = w!("Trailmix");
    const RUN_KEY: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

    fn open_run_key(access: u32) -> Result<HKEY, windows::Win32::Foundation::WIN32_ERROR> {
        let mut hkey = HKEY::default();
        // SAFETY: `RUN_KEY` is a valid static NUL-terminated UTF-16 string and `hkey` is valid.
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                Some(0),
                windows::Win32::System::Registry::REG_SAM_FLAGS(access),
                &mut hkey,
            )
        };
        if status.is_err() {
            return Err(status);
        }
        Ok(hkey)
    }

    fn create_run_key(access: u32) -> Result<HKEY, String> {
        let mut hkey = HKEY::default();
        // SAFETY: `RUN_KEY` is a valid static NUL-terminated UTF-16 string and `hkey` is valid.
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                Some(0),
                None,
                REG_OPTION_NON_VOLATILE,
                windows::Win32::System::Registry::REG_SAM_FLAGS(access),
                None,
                &mut hkey,
                None,
            )
        };
        if status.is_err() {
            return Err(format!("could not create Run registry key: {status:?}"));
        }
        Ok(hkey)
    }

    pub fn set_enabled(enabled: bool, start_in_background: bool) -> Result<(), String> {
        let hkey = if enabled {
            create_run_key(KEY_SET_VALUE.0)?
        } else {
            match open_run_key(KEY_SET_VALUE.0) {
                Ok(h) => h,
                Err(status) if status == ERROR_FILE_NOT_FOUND => return Ok(()),
                Err(status) => return Err(format!("could not open Run registry key: {status:?}")),
            }
        };
        let res = if enabled {
            let exe = std::env::current_exe().map_err(|e| format!("cannot locate executable: {e}"));
            match exe {
                Ok(exe) => {
                    let cmd = run_command_for(&exe, start_in_background);
                    let mut wide: Vec<u16> = cmd.encode_utf16().collect();
                    wide.push(0);
                    // SAFETY: `wide` is NUL-terminated UTF-16 and outlives `RegSetValueExW`.
                    let bytes = unsafe {
                        std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2)
                    };
                    let status =
                        unsafe { RegSetValueExW(hkey, VALUE_NAME, Some(0), REG_SZ, Some(bytes)) };
                    if status.is_err() {
                        Err(format!("could not write Run registry value: {status:?}"))
                    } else {
                        Ok(())
                    }
                }
                Err(e) => Err(e),
            }
        } else {
            // SAFETY: deletes our own per-user value; missing value counts as already disabled.
            let status = unsafe { RegDeleteValueW(hkey, VALUE_NAME) };
            if status.is_err() && status != ERROR_FILE_NOT_FOUND {
                Err(format!("could not remove Run registry value: {status:?}"))
            } else {
                Ok(())
            }
        };
        // SAFETY: closes the key opened above.
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        res
    }

    pub fn is_enabled() -> bool {
        let Ok(hkey) = open_run_key(KEY_QUERY_VALUE.0) else {
            return false;
        };
        // SAFETY: queries whether `VALUE_NAME` exists without reading its payload.
        let status = unsafe { RegQueryValueExW(hkey, VALUE_NAME, None, None, None, None) };
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        status.is_ok()
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn set_enabled(enabled: bool, _start_in_background: bool) -> Result<(), String> {
        if enabled {
            Err("Auto-start is currently supported on Windows only".into())
        } else {
            Ok(())
        }
    }

    pub fn is_enabled() -> bool {
        false
    }
}

pub use imp::{is_enabled, set_enabled};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_quoted_run_command_with_optional_background_flag() {
        let exe = Path::new(r"C:\Program Files\Trailmix\trailmix.exe");
        assert_eq!(
            run_command_for(exe, true),
            r#""C:\Program Files\Trailmix\trailmix.exe" --background"#
        );
        assert_eq!(
            run_command_for(exe, false),
            r#""C:\Program Files\Trailmix\trailmix.exe""#
        );
    }
}
