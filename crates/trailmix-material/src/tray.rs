//! Minimal Windows system tray icon (`Shell_NotifyIconW`) on a dedicated message thread.
//!
//! Left-click opens/restores Trailmix; right-click shows a popup menu with "Open Trailmix" and
//! "Quit Trailmix". Dropping [`TrayHandle`] cleanly removes the tray icon and stops the thread.
//! Non-Windows platforms get a safe no-op stub.

/// Action triggered by the user clicking the system tray icon or its menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Open,
    Quit,
}

#[cfg(windows)]
mod imp {
    use super::TrayAction;
    use std::cell::RefCell;
    use std::sync::mpsc;
    use std::thread::JoinHandle;
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        DispatchMessageW, GetCursorPos, GetMessageW, HWND_MESSAGE, IDI_APPLICATION, LoadIconW,
        MF_SEPARATOR, MF_STRING, MSG, PostThreadMessageW, RegisterClassW, SetForegroundWindow,
        TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON, TrackPopupMenuEx, TranslateMessage,
        WM_APP, WM_COMMAND, WM_DESTROY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_QUIT,
        WM_RBUTTONUP, WNDCLASSW,
    };
    use windows::core::{PCWSTR, w};

    const WM_TRAY: u32 = WM_APP + 1;
    const TRAY_ID: u32 = 1;
    const CMD_OPEN: usize = 1;
    const CMD_QUIT: usize = 2;

    type Callback = Box<dyn Fn(TrayAction) + Send + 'static>;

    thread_local! {
        static TRAY_CB: RefCell<Option<Callback>> = const { RefCell::new(None) };
    }

    pub struct TrayHandle {
        thread_id: u32,
        join: Option<JoinHandle<()>>,
    }

    impl Drop for TrayHandle {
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

    fn emit(action: TrayAction) {
        TRAY_CB.with(|cell| {
            if let Some(cb) = cell.borrow().as_ref() {
                cb(action);
            }
        });
    }

    fn show_menu(hwnd: HWND) {
        // SAFETY: called on the tray window's own thread with a valid `hwnd`.
        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN, w!("Open Trailmix"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CMD_QUIT, w!("Quit Trailmix"));
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let _ = TrackPopupMenuEx(
                menu,
                (TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON).0,
                pt.x,
                pt.y,
                hwnd,
                None,
            );
            // Required by MSDN so the popup dismisses cleanly when clicking outside it.
            let _ = PostThreadMessageW(GetCurrentThreadId(), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
        }
    }

    unsafe extern "system" fn tray_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_TRAY => {
                let ev = (lparam.0 & 0xffff) as u32;
                match ev {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => emit(TrayAction::Open),
                    WM_RBUTTONUP => show_menu(hwnd),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                match wparam.0 & 0xffff {
                    CMD_OPEN => emit(TrayAction::Open),
                    CMD_QUIT => emit(TrayAction::Quit),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_DESTROY => LRESULT(0),
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    pub fn start_tray(
        on_action: impl Fn(TrayAction) + Send + 'static,
    ) -> Result<TrayHandle, String> {
        let (tx, rx) = mpsc::channel::<Result<u32, String>>();
        let join = std::thread::Builder::new()
            .name("trailmix-tray".into())
            .spawn(move || {
                let res = (|| -> Result<(HWND, u32), String> {
                    // SAFETY: creates a private message-only window owned by this thread.
                    unsafe {
                        let hmod = GetModuleHandleW(None).map_err(|e| e.to_string())?;
                        let hinst = HINSTANCE(hmod.0);
                        let class_name = w!("TrailmixTrayWindow");
                        let wc = WNDCLASSW {
                            lpfnWndProc: Some(tray_wndproc),
                            hInstance: hinst,
                            lpszClassName: class_name,
                            ..Default::default()
                        };
                        let _ = RegisterClassW(&wc);
                        let hwnd = CreateWindowExW(
                            Default::default(),
                            class_name,
                            w!("TrailmixTray"),
                            Default::default(),
                            0,
                            0,
                            0,
                            0,
                            Some(HWND_MESSAGE),
                            None,
                            Some(hinst),
                            None,
                        )
                        .map_err(|e| format!("cannot create tray window: {e}"))?;

                        let icon = LoadIconW(Some(hinst), PCWSTR(std::ptr::without_provenance(1)))
                            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
                            .map_err(|e| format!("cannot load tray icon: {e}"))?;

                        let mut nid = NOTIFYICONDATAW {
                            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                            hWnd: hwnd,
                            uID: TRAY_ID,
                            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
                            uCallbackMessage: WM_TRAY,
                            hIcon: icon,
                            ..Default::default()
                        };
                        let tip: Vec<u16> = "Trailmix".encode_utf16().collect();
                        let n = tip.len().min(nid.szTip.len() - 1);
                        nid.szTip[..n].copy_from_slice(&tip[..n]);

                        if !Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                            let _ = DestroyWindow(hwnd);
                            return Err("Shell_NotifyIconW(NIM_ADD) failed".into());
                        }
                        Ok((hwnd, GetCurrentThreadId()))
                    }
                })();

                let hwnd = match res {
                    Ok((hwnd, tid)) => {
                        let _ = tx.send(Ok(tid));
                        hwnd
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        return;
                    }
                };

                TRAY_CB.with(|cell| *cell.borrow_mut() = Some(Box::new(on_action)));

                let mut msg = MSG::default();
                // SAFETY: standard Win32 message loop for the thread's own tray window.
                unsafe {
                    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    let nid = NOTIFYICONDATAW {
                        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                        hWnd: hwnd,
                        uID: TRAY_ID,
                        ..Default::default()
                    };
                    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                    let _ = DestroyWindow(hwnd);
                }
                TRAY_CB.with(|cell| *cell.borrow_mut() = None);
            })
            .map_err(|e| format!("cannot start tray thread: {e}"))?;

        let thread_id = rx
            .recv()
            .map_err(|_| "tray thread exited early".to_string())??;
        Ok(TrayHandle {
            thread_id,
            join: Some(join),
        })
    }

    pub fn trim_working_set() {
        use windows::Win32::System::ProcessStatus::K32EmptyWorkingSet;
        use windows::Win32::System::Threading::GetCurrentProcess;
        // SAFETY: `GetCurrentProcess()` returns the pseudo-handle for this process.
        unsafe {
            let _ = K32EmptyWorkingSet(GetCurrentProcess());
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::TrayAction;

    pub struct TrayHandle;

    pub fn start_tray(
        _on_action: impl Fn(TrayAction) + Send + 'static,
    ) -> Result<TrayHandle, String> {
        Ok(TrayHandle)
    }

    pub fn trim_working_set() {}
}

pub use imp::{TrayHandle, start_tray, trim_working_set};
