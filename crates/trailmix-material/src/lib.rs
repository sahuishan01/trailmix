//! Which window material each operating system can draw, and the Windows 10 backend.
//!
//! The decision (`resolve`, `support`) is pure and tested everywhere. Only the Windows backend
//! (`win`) touches the OS, through `SetWindowCompositionAttribute` and DWM calls.
//!
//! | OS                              | Mica / Mica Alt | Acrylic    | Blur             |
//! |---------------------------------|-----------------|------------|------------------|
//! | Windows 11 22H2+ (22621+)       | DWM backdrop    | DWM        | accent blur      |
//! | Windows 10 1803+ (17134–22620)  | tinted blur     | accent     | accent blur      |
//! | older Windows 10 (< 17134)      | tinted blur     | blur       | accent blur      |
//! | Linux / Wayland                 | none            | none       | compositor blur  |

#![deny(unsafe_op_in_unsafe_fn)]

pub mod autostart;
mod hotkey;
pub mod perf;
mod tray;
mod win;

pub use hotkey::{HotkeyHandle, parse_vk, register_hotkey};
pub use tray::{TrayAction, TrayHandle, start_tray, trim_working_set};
pub use win::{attach, reapply, set_accent, status};

/// A choice in the Window setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    None,
    Mica,
    MicaAlt,
    Acrylic,
    Blur,
}

impl Kind {
    pub fn parse(name: &str) -> Kind {
        match name {
            "mica" => Kind::Mica,
            "mica-alt" => Kind::MicaAlt,
            "acrylic" => Kind::Acrylic,
            "blur" => Kind::Blur,
            _ => Kind::None,
        }
    }
}

/// What the host can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    /// Windows 11 22H2 or later: system backdrops (`DWMWA_SYSTEMBACKDROP_TYPE`).
    Win11,
    /// Windows 10 1803 up to Windows 11 21H2: accent blur and acrylic.
    Win10,
    /// Windows 10 before 1803: accent blur only.
    Win10Old,
    /// Linux: Wayland compositor blur.
    Linux,
    /// Anything else (macOS, web): no window material.
    Other,
}

pub const BUILD_WIN11_22H2: u32 = 22621;
pub const BUILD_WIN10_1803: u32 = 17134;

impl Os {
    /// From a Windows build number (`RtlGetVersion`).
    pub fn from_build(build: u32) -> Os {
        if build >= BUILD_WIN11_22H2 {
            Os::Win11
        } else if build >= BUILD_WIN10_1803 {
            Os::Win10
        } else {
            Os::Win10Old
        }
    }

    pub fn detect() -> Os {
        if cfg!(windows) {
            win::build_number().map_or(Os::Win10Old, Os::from_build)
        } else if cfg!(target_os = "linux") {
            Os::Linux
        } else {
            Os::Other
        }
    }
}

/// How a choice reaches the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolved {
    /// An opaque window.
    Plain,
    /// The windowing layer draws it (Rune's `WindowBackdrop`): a DWM backdrop or Wayland blur.
    Native(Kind),
    /// Windows' composition attribute draws it behind our transparent window.
    Accent(Accent),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Accent {
    /// `ACCENT_ENABLE_BLURBEHIND`.
    Blur,
    /// `ACCENT_ENABLE_ACRYLICBLURBEHIND`.
    Acrylic,
    /// What Mica / Mica Alt become on Windows 10: blur under a muted theme wash.
    MicaWash,
}

pub fn resolve(os: Os, kind: Kind) -> Resolved {
    use Kind::*;
    match (os, kind) {
        (_, None) => Resolved::Plain,
        (Os::Win11, Mica | MicaAlt | Acrylic) => Resolved::Native(kind),
        (Os::Win11 | Os::Win10 | Os::Win10Old, Blur) => Resolved::Accent(Accent::Blur),
        (Os::Win10, Acrylic) => Resolved::Accent(Accent::Acrylic),
        (Os::Win10Old, Acrylic) => Resolved::Accent(Accent::Blur),
        (Os::Win10 | Os::Win10Old, Mica | MicaAlt) => Resolved::Accent(Accent::MicaWash),
        (Os::Linux, Blur) => Resolved::Native(Blur),
        _ => Resolved::Plain,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    Yes,
    /// Works, as a different (documented) material.
    Fallback,
    No,
}

pub fn support(os: Os, kind: Kind) -> Support {
    match (kind, resolve(os, kind)) {
        (Kind::None, _) => Support::Yes,
        (_, Resolved::Plain) => Support::No,
        (Kind::Mica | Kind::MicaAlt, Resolved::Accent(_)) => Support::Fallback,
        (Kind::Acrylic, Resolved::Accent(Accent::Blur)) => Support::Fallback,
        _ => Support::Yes,
    }
}

/// `0xAABBGGRR`, the colour order of the accent policy, from `#rrggbb[aa]` and an optional
/// alpha (0–255) that replaces the one in `hex`.
pub fn abgr(hex: &str, alpha: Option<u8>) -> u32 {
    let h = hex.trim_start_matches('#');
    let byte = |i: usize| h.get(i..i + 2).and_then(|p| u8::from_str_radix(p, 16).ok());
    let (r, g, b) = (
        byte(0).unwrap_or(0),
        byte(2).unwrap_or(0),
        byte(4).unwrap_or(0),
    );
    let a = alpha.or_else(|| byte(6)).unwrap_or(0xff);
    u32::from(a) << 24 | u32::from(b) << 16 | u32::from(g) << 8 | u32::from(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Kind::*;

    #[test]
    fn builds_pick_the_right_os() {
        assert_eq!(Os::from_build(22621), Os::Win11);
        assert_eq!(Os::from_build(26100), Os::Win11);
        assert_eq!(Os::from_build(22620), Os::Win10); // Windows 11 21H2/22H1: no system backdrop
        assert_eq!(Os::from_build(19045), Os::Win10);
        assert_eq!(Os::from_build(17134), Os::Win10);
        assert_eq!(Os::from_build(17133), Os::Win10Old);
    }

    #[test]
    fn windows_11_uses_system_backdrops_and_accent_blur() {
        assert_eq!(resolve(Os::Win11, Mica), Resolved::Native(Mica));
        assert_eq!(resolve(Os::Win11, MicaAlt), Resolved::Native(MicaAlt));
        assert_eq!(resolve(Os::Win11, Acrylic), Resolved::Native(Acrylic));
        assert_eq!(resolve(Os::Win11, Blur), Resolved::Accent(Accent::Blur));
    }

    #[test]
    fn windows_10_falls_back_without_leaving_the_window_opaque() {
        assert_eq!(
            resolve(Os::Win10, Acrylic),
            Resolved::Accent(Accent::Acrylic)
        );
        assert_eq!(resolve(Os::Win10, Mica), Resolved::Accent(Accent::MicaWash));
        assert_eq!(
            resolve(Os::Win10, MicaAlt),
            Resolved::Accent(Accent::MicaWash)
        );
        assert_eq!(
            resolve(Os::Win10Old, Acrylic),
            Resolved::Accent(Accent::Blur)
        );
        assert_eq!(resolve(Os::Win10Old, Blur), Resolved::Accent(Accent::Blur));
        assert_eq!(
            resolve(Os::Win10Old, Mica),
            Resolved::Accent(Accent::MicaWash)
        );
    }

    #[test]
    fn linux_has_compositor_blur_only_and_other_has_nothing() {
        assert_eq!(resolve(Os::Linux, Blur), Resolved::Native(Blur));
        for k in [Mica, MicaAlt, Acrylic] {
            assert_eq!(resolve(Os::Linux, k), Resolved::Plain);
            assert_eq!(resolve(Os::Other, k), Resolved::Plain);
        }
        assert_eq!(resolve(Os::Other, Blur), Resolved::Plain);
        assert_eq!(resolve(Os::Win11, None), Resolved::Plain);
    }

    #[test]
    fn support_levels_for_the_settings_controls() {
        assert_eq!(support(Os::Win11, Mica), Support::Yes);
        assert_eq!(support(Os::Win10, Acrylic), Support::Yes);
        assert_eq!(support(Os::Win10, Mica), Support::Fallback);
        assert_eq!(support(Os::Win10Old, Acrylic), Support::Fallback);
        assert_eq!(support(Os::Linux, Blur), Support::Yes);
        assert_eq!(support(Os::Linux, Mica), Support::No);
        assert_eq!(support(Os::Other, None), Support::Yes);
    }

    #[test]
    fn colours_are_written_abgr() {
        assert_eq!(abgr("#112233", Some(0x80)), 0x8033_2211);
        assert_eq!(abgr("#11223344", Option::None), 0x4433_2211);
        assert_eq!(abgr("#112233", Option::None), 0xff33_2211);
        assert_eq!(abgr("junk", Option::None), 0xff00_0000);
    }
}
