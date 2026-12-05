//! Windows 10 (and 11) blur and acrylic through `SetWindowCompositionAttribute`, plus the DWM
//! frame extension that lets the blur show behind custom chrome. This is the only code in the
//! project that talks to the OS directly; everywhere else is safe Rust.

use crate::Accent;

/// What to draw behind the window: the kind and its `0xAABBGGRR` tint.
pub type Wanted = Option<(Accent, u32)>;

#[cfg(not(windows))]
pub fn build_number() -> Option<u32> {
    None
}

/// One line saying what the Windows backend did, for the Settings screen and bug reports.
#[cfg(not(windows))]
pub fn status() -> String {
    "no Windows backend on this system".into()
}

/// Remembers the window to draw behind. On Windows, extends the frame, hooks the resize
/// messages and applies what was asked for before the window existed.
#[cfg(not(windows))]
pub fn attach(_hwnd: isize) {}

/// Asks for a material behind the window (`None` clears it). Returns whether the OS took it.
#[cfg(not(windows))]
pub fn set_accent(_wanted: Wanted) -> bool {
    false
}

#[cfg(windows)]
pub use imp::{attach, build_number, set_accent, status};

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use super::Wanted;
    use crate::Accent;
    use std::ffi::c_void;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicIsize, Ordering};

    const WCA_ACCENT_POLICY: u32 = 19;
    const ACCENT_DISABLED: u32 = 0;
    const ACCENT_ENABLE_BLURBEHIND: u32 = 3;
    const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;
    const WM_ENTERSIZEMOVE: u32 = 0x0231;
    const WM_EXITSIZEMOVE: u32 = 0x0232;
    const WM_NCDESTROY: u32 = 0x0082;
    const GWLP_WNDPROC: i32 = -4;

    #[repr(C)]
    struct AccentPolicy {
        state: u32,
        flags: u32,
        gradient_color: u32,
        animation_id: u32,
    }

    #[repr(C)]
    struct CompositionAttribute {
        attribute: u32,
        data: *mut c_void,
        size: usize,
    }

    #[repr(C)]
    struct Margins {
        left: i32,
        right: i32,
        top: i32,
        bottom: i32,
    }

    #[repr(C)]
    struct OsVersionInfo {
        size: u32,
        major: u32,
        minor: u32,
        build: u32,
        platform: u32,
        csd: [u16; 128],
    }

    #[link(name = "ntdll", kind = "raw-dylib")]
    unsafe extern "system" {
        fn RtlGetVersion(info: *mut OsVersionInfo) -> i32;
    }

    #[link(name = "kernel32", kind = "raw-dylib")]
    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> isize;
        fn GetProcAddress(module: isize, name: *const u8) -> *const c_void;
    }

    #[link(name = "user32", kind = "raw-dylib")]
    unsafe extern "system" {
        fn SetWindowLongPtrW(hwnd: isize, index: i32, value: isize) -> isize;
        fn CallWindowProcW(prev: isize, hwnd: isize, msg: u32, w: usize, l: isize) -> isize;
    }

    #[link(name = "dwmapi", kind = "raw-dylib")]
    unsafe extern "system" {
        fn DwmExtendFrameIntoClientArea(hwnd: isize, margins: *const Margins) -> i32;
    }

    type SetCompositionAttribute =
        unsafe extern "system" fn(isize, *mut CompositionAttribute) -> i32;

    struct State {
        hwnd: isize,
        wanted: Wanted,
        /// True between WM_ENTERSIZEMOVE and WM_EXITSIZEMOVE.
        dragging: bool,
        applied: bool,
        /// What the last call to the OS returned: `None` if never called.
        last_write: Option<bool>,
    }

    static STATE: Mutex<State> = Mutex::new(State {
        hwnd: 0,
        wanted: None,
        dragging: false,
        applied: false,
        last_write: None,
    });

    /// The window procedure ours replaced. Kept out of `STATE` because applying a material makes
    /// Windows send messages to our procedure while `STATE` is locked.
    static PREV_PROC: AtomicIsize = AtomicIsize::new(0);

    fn lock() -> std::sync::MutexGuard<'static, State> {
        STATE.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn status() -> String {
        let st = lock();
        format!(
            "build {} · window {} · asked for {} · OS {}",
            build_number().map_or("?".into(), |b| b.to_string()),
            if st.hwnd == 0 {
                "not attached"
            } else {
                "attached"
            },
            match st.wanted {
                None => "nothing",
                Some((Accent::Blur, _)) => "blur",
                Some((Accent::Acrylic, _)) => "acrylic",
                Some((Accent::MicaWash, _)) => "tinted blur",
            },
            match st.last_write {
                None => "not called yet",
                Some(true) => "accepted it",
                Some(false) => "refused it",
            }
        )
    }

    pub fn build_number() -> Option<u32> {
        let mut info = OsVersionInfo {
            size: size_of::<OsVersionInfo>() as u32,
            major: 0,
            minor: 0,
            build: 0,
            platform: 0,
            csd: [0; 128],
        };
        // SAFETY: `info` is a correctly sized, initialised OSVERSIONINFOW; ntdll is in every
        // process. RtlGetVersion reports the true version whatever the app manifest says.
        let status = unsafe { RtlGetVersion(&mut info) };
        (status >= 0).then_some(info.build)
    }

    fn setter() -> Option<SetCompositionAttribute> {
        let user32: Vec<u16> = "user32.dll\0".encode_utf16().collect();
        // SAFETY: valid NUL-terminated names; the export, when present, has this signature.
        unsafe {
            let module = GetModuleHandleW(user32.as_ptr());
            if module == 0 {
                return None;
            }
            let f = GetProcAddress(module, c"SetWindowCompositionAttribute".as_ptr().cast());
            (!f.is_null()).then(|| std::mem::transmute::<*const c_void, SetCompositionAttribute>(f))
        }
    }

    /// Writes the accent policy; `None` turns it off.
    fn write(hwnd: isize, accent: Option<(u32, u32)>) -> bool {
        let Some(set) = setter() else { return false };
        let (state, color) = accent.unwrap_or((ACCENT_DISABLED, 0));
        let mut policy = AccentPolicy {
            state,
            flags: 0,
            gradient_color: color,
            animation_id: 0,
        };
        let mut data = CompositionAttribute {
            attribute: WCA_ACCENT_POLICY,
            data: (&raw mut policy).cast(),
            size: size_of::<AccentPolicy>(),
        };
        // SAFETY: `hwnd` is our live top-level window; `data` points at a valid policy that
        // outlives the call.
        unsafe { set(hwnd, &mut data) != 0 }
    }

    fn extend_frame(hwnd: isize, on: bool) {
        let m = if on { -1 } else { 0 };
        let margins = Margins {
            left: m,
            right: m,
            top: m,
            bottom: m,
        };
        // SAFETY: `hwnd` is our live window; `margins` is valid for the call.
        unsafe {
            DwmExtendFrameIntoClientArea(hwnd, &margins);
        }
    }

    /// What the OS should draw now: acrylic is downgraded to blur while the window is being
    /// dragged or resized, which acrylic on Windows 10 cannot keep up with.
    fn draw(st: &mut State) -> bool {
        if st.hwnd == 0 {
            return false;
        }
        match st.wanted {
            None => {
                let was = st.applied;
                st.applied = false;
                let ok = write(st.hwnd, None);
                if was {
                    extend_frame(st.hwnd, false);
                }
                ok
            }
            Some((kind, tint)) => {
                let (state, tint) = match kind {
                    Accent::Acrylic if !st.dragging => (ACCENT_ENABLE_ACRYLICBLURBEHIND, tint),
                    // Acrylic's tint is mostly opaque; a plain blur needs a lighter one.
                    Accent::Acrylic => {
                        (ACCENT_ENABLE_BLURBEHIND, (tint & 0x00ff_ffff) | 0x66 << 24)
                    }
                    Accent::Blur | Accent::MicaWash => (ACCENT_ENABLE_BLURBEHIND, tint),
                };
                if !st.applied {
                    extend_frame(st.hwnd, true);
                }
                st.applied = write(st.hwnd, Some((state, tint)));
                st.last_write = Some(st.applied);
                st.applied
            }
        }
    }

    unsafe extern "system" fn proc(hwnd: isize, msg: u32, w: usize, l: isize) -> isize {
        // `try_lock`: a message sent from inside `draw` (which holds the lock) must not wait.
        if let Ok(mut st) = STATE.try_lock() {
            match msg {
                WM_ENTERSIZEMOVE | WM_EXITSIZEMOVE => {
                    st.dragging = msg == WM_ENTERSIZEMOVE;
                    if matches!(st.wanted, Some((Accent::Acrylic, _))) {
                        draw(&mut st);
                    }
                }
                WM_NCDESTROY => st.hwnd = 0,
                _ => {}
            }
        }
        // SAFETY: the stored procedure is the one this one replaced.
        unsafe { CallWindowProcW(PREV_PROC.load(Ordering::Acquire), hwnd, msg, w, l) }
    }

    type WndProc = unsafe extern "system" fn(isize, u32, usize, isize) -> isize;

    pub fn attach(hwnd: isize) {
        let wndproc: WndProc = proc;
        let mut st = lock();
        if st.hwnd == hwnd {
            return;
        }
        st.hwnd = hwnd;
        // SAFETY: subclassing our own window from its UI thread; `proc` matches WNDPROC.
        let prev = unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, wndproc as usize as isize) };
        PREV_PROC.store(prev, Ordering::Release);
        draw(&mut st);
    }

    pub fn set_accent(wanted: Wanted) -> bool {
        let mut st = lock();
        st.wanted = wanted;
        // Before the window exists the request is kept and applied by `attach`.
        wanted.is_some() && (st.hwnd == 0 || draw(&mut st))
    }
}
