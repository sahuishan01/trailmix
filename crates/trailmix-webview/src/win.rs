//! Windows WebView2 (`ICoreWebView2`) backend adapter.
//!
//! Isolates all Windows COM / WebView2 FFI from `trailmix-app`, enforces the URL allowlist on
//! `NavigationStarting`, cancels popups and downloads by default, denies permission prompts by
//! default, disables DevTools and default context menus in release builds, and supports idle
//! suspension (`TrySuspend` + `MemoryUsageTargetLevel::LOW`) and clean `Close()` teardown.

use crate::{Bounds, MemoryTarget, NativeWebView, WebViewConfig};
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

thread_local! {
    static SHARED_ENV: RefCell<Option<(PathBuf, ICoreWebView2Environment)>> = const { RefCell::new(None) };
}
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    COREWEBVIEW2_PERMISSION_STATE_DENY, CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2,
    ICoreWebView2_3, ICoreWebView2_8, ICoreWebView2_19, ICoreWebView2Controller,
    ICoreWebView2Environment,
};
use webview2_com::{
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    DownloadStartingEventHandler, ExecuteScriptCompletedHandler, NavigationCompletedEventHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler,
    PermissionRequestedEventHandler, TrySuspendCompletedHandler, take_pwstr,
};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::core::{HSTRING, Interface, PCWSTR};

/// Releases the cached shared WebView2 environment when all browser tabs are closed.
pub fn release_environment() {
    SHARED_ENV.with(|slot| {
        *slot.borrow_mut() = None;
    });
}

/// Returns Win32 keyboard focus to the host window when the user clicks back on Trailmix UI.
pub fn focus_owner(hwnd: usize) {
    if hwnd != 0 {
        unsafe {
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(HWND(hwnd as _)));
        }
    }
}

/// Trims working sets of `root_pid` and all its descendant processes (GPU, renderer, utility)
/// so Windows moves idle WebView2 pages into its compressed memory store.
pub(crate) fn trim_process_tree(root_pid: u32) {
    use std::collections::HashMap;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::ProcessStatus::K32EmptyWorkingSet;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_INFORMATION, PROCESS_SET_QUOTA,
    };

    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    if let Ok(snap) = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) } {
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if unsafe { Process32FirstW(snap, &mut entry) }.is_ok() {
            loop {
                children
                    .entry(entry.th32ParentProcessID)
                    .or_default()
                    .push(entry.th32ProcessID);
                if unsafe { Process32NextW(snap, &mut entry) }.is_err() {
                    break;
                }
            }
        }
        unsafe {
            let _ = CloseHandle(snap);
        }
    }
    let mut pids = vec![root_pid];
    let mut i = 0;
    while i < pids.len() && pids.len() < 128 {
        let cur = pids[i];
        i += 1;
        if let Some(kids) = children.get(&cur) {
            for &kid in kids {
                if !pids.contains(&kid) {
                    pids.push(kid);
                }
            }
        }
    }
    for pid in pids {
        if let Ok(h) =
            unsafe { OpenProcess(PROCESS_SET_QUOTA | PROCESS_QUERY_INFORMATION, false, pid) }
        {
            unsafe {
                let _ = K32EmptyWorkingSet(h);
                let _ = CloseHandle(h);
            }
        }
    }
}

/// Holds UI-thread-only WebView2 COM handles. `WebViewHost` is owned exclusively by `App` on the
/// UI thread.
struct ComState {
    env: ICoreWebView2Environment,
    controller: Option<ICoreWebView2Controller>,
    webview: Option<ICoreWebView2>,
}

// SAFETY: `WebViewHost` lives exclusively inside `trailmix_app::App` on the UI thread (STA).
unsafe impl Send for ComState {}

pub struct WebView2Adapter {
    data_dir: Option<PathBuf>,
    parent_hwnd: usize,
    bounds: Bounds,
    url: Option<String>,
    dev_tools: bool,
    suspended: bool,
    memory_target: MemoryTarget,
    live_url: Arc<Mutex<Option<String>>>,
    com: Option<ComState>,
}

impl WebView2Adapter {
    pub fn new() -> Self {
        Self {
            data_dir: None,
            parent_hwnd: 0,
            bounds: Bounds::default(),
            url: None,
            dev_tools: cfg!(debug_assertions),
            suspended: false,
            memory_target: MemoryTarget::Normal,
            live_url: Arc::new(Mutex::new(None)),
            com: None,
        }
    }

    fn apply_security_handlers(
        webview: &ICoreWebView2,
        dev_tools: bool,
        live_url: Arc<Mutex<Option<String>>>,
    ) -> Result<(), String> {
        unsafe {
            let settings = webview.Settings().map_err(|e| e.to_string())?;
            let _ = settings.SetAreDevToolsEnabled(dev_tools);
            let _ = settings.SetAreDefaultContextMenusEnabled(dev_tools);
            let _ = settings.SetIsStatusBarEnabled(false);

            let mut nav_token: i64 = 0;
            let _ = webview.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_sender, args| {
                    if let Some(args) = args {
                        let mut raw_uri = windows::core::PWSTR::null();
                        if args.Uri(&mut raw_uri).is_ok() {
                            let uri = take_pwstr(raw_uri);
                            if crate::policy::validate_url(&uri).is_err() {
                                let _ = args.SetCancel(true);
                            } else if let Ok(mut g) = live_url.lock() {
                                *g = Some(uri);
                            }
                        }
                    }
                    Ok(())
                })),
                &mut nav_token,
            );

            // Enforce the exact same URL allowlist on embedded `<iframe>` subframe navigations.
            let mut frame_nav_token: i64 = 0;
            let _ = webview.add_FrameNavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_sender, args| {
                    if let Some(args) = args {
                        let mut raw_uri = windows::core::PWSTR::null();
                        if args.Uri(&mut raw_uri).is_ok() {
                            let uri = take_pwstr(raw_uri);
                            if crate::policy::validate_url(&uri).is_err() {
                                let _ = args.SetCancel(true);
                            }
                        }
                    }
                    Ok(())
                })),
                &mut frame_nav_token,
            );

            let mut popup_token: i64 = 0;
            let _ = webview.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(|_sender, args| {
                    if let Some(args) = args {
                        let _ = args.SetHandled(true);
                    }
                    Ok(())
                })),
                &mut popup_token,
            );

            let mut perm_token: i64 = 0;
            let _ = webview.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(|_sender, args| {
                    if let Some(args) = args {
                        let _ = args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY);
                    }
                    Ok(())
                })),
                &mut perm_token,
            );

            if let Ok(wv4) =
                webview.cast::<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_4>()
            {
                let mut dl_token: i64 = 0;
                let _ = wv4.add_DownloadStarting(
                    &DownloadStartingEventHandler::create(Box::new(|_sender, args| {
                        if let Some(args) = args {
                            let _ = args.SetCancel(true);
                        }
                        Ok(())
                    })),
                    &mut dl_token,
                );
            }
        }
        Ok(())
    }
}

impl NativeWebView for WebView2Adapter {
    fn create(&mut self, config: &WebViewConfig) -> Result<(), String> {
        std::fs::create_dir_all(&config.data_dir)
            .map_err(|e| format!("cannot create webview data dir: {e}"))?;
        self.data_dir = Some(config.data_dir.clone());
        self.dev_tools = config.dev_tools;
        self.url = Some(config.initial_url.clone());

        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }

        let cached = SHARED_ENV.with(|slot| {
            slot.borrow()
                .as_ref()
                .filter(|(dir, _)| *dir == config.data_dir)
                .map(|(_, env)| env.clone())
        });
        let env: ICoreWebView2Environment = if let Some(env) = cached {
            env
        } else {
            let user_data = HSTRING::from(config.data_dir.as_os_str());
            let opts = webview2_com::CoreWebView2EnvironmentOptions::default();
            unsafe {
                opts.set_additional_browser_arguments(
                    "--disable-features=BackForwardCache,Translate,OptimizationHints,MediaRouter --disable-background-networking --disable-component-update".to_string(),
                );
            }
            let opts_iface: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2EnvironmentOptions = opts.into();
            let created = std::rc::Rc::new(std::cell::RefCell::new(None));
            let env_ref = std::rc::Rc::clone(&created);
            let res = CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
                Box::new(move |handler| {
                    unsafe {
                        CreateCoreWebView2EnvironmentWithOptions(
                            PCWSTR::null(),
                            PCWSTR(user_data.as_ptr()),
                            &opts_iface,
                            &handler,
                        )
                    }
                    .map_err(webview2_com::Error::WindowsError)
                }),
                Box::new(move |err, env| {
                    err?;
                    *env_ref.borrow_mut() = env;
                    Ok(())
                }),
            );
            res.map_err(|e| format!("WebView2 environment failed: {e}"))?;
            let out = created
                .borrow_mut()
                .take()
                .ok_or_else(|| "WebView2 environment was empty".to_string())?;
            SHARED_ENV.with(|slot| {
                *slot.borrow_mut() = Some((config.data_dir.clone(), out.clone()));
            });
            out
        };

        self.com = Some(ComState {
            env,
            controller: None,
            webview: None,
        });
        Ok(())
    }

    fn attach(&mut self, parent_handle: usize, bounds: Bounds) -> Result<(), String> {
        let Some(com) = self.com.as_mut() else {
            return Err("webview not created".into());
        };
        if com.controller.is_some() {
            return self.resize(bounds);
        }
        let hwnd = HWND(parent_handle as *mut core::ffi::c_void);
        let env = com.env.clone();
        let controller: ICoreWebView2Controller = {
            let created = std::rc::Rc::new(std::cell::RefCell::new(None));
            let ctrl_ref = std::rc::Rc::clone(&created);
            let res = CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
                Box::new(move |handler| {
                    unsafe { env.CreateCoreWebView2Controller(hwnd, &handler) }
                        .map_err(webview2_com::Error::WindowsError)
                }),
                Box::new(move |err, ctrl| {
                    err?;
                    *ctrl_ref.borrow_mut() = ctrl;
                    Ok(())
                }),
            );
            res.map_err(|e| format!("WebView2 controller failed: {e}"))?;
            let out = created.borrow_mut().take();
            out.ok_or_else(|| "WebView2 controller was empty".to_string())?
        };

        let webview = unsafe { controller.CoreWebView2() }.map_err(|e| e.to_string())?;
        Self::apply_security_handlers(&webview, self.dev_tools, Arc::clone(&self.live_url))?;
        let rect = RECT {
            left: bounds.x,
            top: bounds.y,
            right: bounds.x + bounds.width as i32,
            bottom: bounds.y + bounds.height as i32,
        };
        unsafe {
            let _ = controller.SetBounds(rect);
            let _ = controller.SetIsVisible(true);
        }
        if let Some(url) = &self.url {
            let hurl = HSTRING::from(url.as_str());
            unsafe {
                let _ = webview.Navigate(PCWSTR(hurl.as_ptr()));
            }
        }
        com.controller = Some(controller);
        com.webview = Some(webview);
        self.parent_hwnd = parent_handle;
        self.bounds = bounds;
        Ok(())
    }

    fn resize(&mut self, bounds: Bounds) -> Result<(), String> {
        self.bounds = bounds;
        if let Some(ctrl) = self.com.as_ref().and_then(|c| c.controller.as_ref()) {
            let rect = RECT {
                left: bounds.x,
                top: bounds.y,
                right: bounds.x + bounds.width as i32,
                bottom: bounds.y + bounds.height as i32,
            };
            unsafe {
                ctrl.SetBounds(rect).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    fn navigate(&mut self, url: &str) -> Result<(), String> {
        self.url = Some(url.to_string());
        if let Some(wv) = self.com.as_ref().and_then(|c| c.webview.as_ref()) {
            let hurl = HSTRING::from(url);
            unsafe {
                wv.Navigate(PCWSTR(hurl.as_ptr()))
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }

    fn go_back(&mut self) -> Result<(), String> {
        if let Some(wv) = self.com.as_ref().and_then(|c| c.webview.as_ref()) {
            unsafe {
                let _ = wv.GoBack();
            }
        }
        Ok(())
    }

    fn go_forward(&mut self) -> Result<(), String> {
        if let Some(wv) = self.com.as_ref().and_then(|c| c.webview.as_ref()) {
            unsafe {
                let _ = wv.GoForward();
            }
        }
        Ok(())
    }

    fn reload(&mut self) -> Result<(), String> {
        if let Some(wv) = self.com.as_ref().and_then(|c| c.webview.as_ref()) {
            unsafe {
                let _ = wv.Reload();
            }
        }
        Ok(())
    }

    fn is_playing_audio(&self) -> bool {
        let Some(wv) = self.com.as_ref().and_then(|c| c.webview.as_ref()) else {
            return false;
        };
        let Ok(wv8) = wv.cast::<ICoreWebView2_8>() else {
            return false;
        };
        let mut playing = windows::core::BOOL(0);
        unsafe { wv8.IsDocumentPlayingAudio(&mut playing) }.is_ok() && playing.as_bool()
    }

    fn suspend(&mut self) -> Result<(), String> {
        self.suspended = true;
        let audio = self.is_playing_audio();
        if let Some(com) = self.com.as_ref() {
            if let Some(ctrl) = com.controller.as_ref() {
                unsafe {
                    let _ = ctrl.SetIsVisible(false);
                }
            }
            if !audio
                && let Some(wv) = com.webview.as_ref()
                && let Ok(wv3) = wv.cast::<ICoreWebView2_3>()
            {
                let handler = TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
                unsafe {
                    let _ = wv3.TrySuspend(&handler);
                }
            }
        }
        Ok(())
    }

    fn browser_process_id(&self) -> Option<u32> {
        let wv = self.com.as_ref()?.webview.as_ref()?;
        let mut bpid: u32 = 0;
        (unsafe { wv.BrowserProcessId(&mut bpid) }.is_ok() && bpid != 0).then_some(bpid)
    }

    fn resume(&mut self) -> Result<(), String> {
        self.suspended = false;
        if let Some(com) = self.com.as_ref()
            && let Some(ctrl) = com.controller.as_ref()
        {
            let rect = RECT {
                left: self.bounds.x,
                top: self.bounds.y,
                right: self.bounds.x + self.bounds.width as i32,
                bottom: self.bounds.y + self.bounds.height as i32,
            };
            unsafe {
                let _ = ctrl.SetIsVisible(true);
                let _ = ctrl.SetBounds(rect);
                let _ = ctrl.NotifyParentWindowPositionChanged();
            }
        }
        Ok(())
    }

    fn set_memory_target(&mut self, target: MemoryTarget) -> Result<(), String> {
        self.memory_target = target;
        if let Some(wv) = self.com.as_ref().and_then(|c| c.webview.as_ref())
            && let Ok(wv19) = wv.cast::<ICoreWebView2_19>()
        {
            let level = match target {
                MemoryTarget::Normal => COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
                MemoryTarget::Low => COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
            };
            unsafe {
                let _ = wv19.SetMemoryUsageTargetLevel(level);
            }
        }
        Ok(())
    }

    fn poll_url(&mut self) -> Option<String> {
        self.live_url.lock().ok()?.take()
    }

    fn capture_snapshot(&mut self) -> crate::TabSnapshot {
        let Some(wv) = self.com.as_ref().and_then(|c| c.webview.as_ref()).cloned() else {
            return crate::TabSnapshot::default();
        };
        let script = HSTRING::from(
            "JSON.stringify({scroll_y:window.scrollY||0,video_time:(function(){var v=document.querySelector('video');return v&&!isNaN(v.currentTime)?v.currentTime:null;})()})",
        );
        let out = std::rc::Rc::new(std::cell::RefCell::new(None::<String>));
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let out_ref = std::rc::Rc::clone(&out);
        let done_ref = std::rc::Rc::clone(&done);
        let handler = ExecuteScriptCompletedHandler::create(Box::new(move |err, json| {
            if err.is_ok() {
                *out_ref.borrow_mut() = Some(json);
            }
            done_ref.set(true);
            Ok(())
        }));
        if unsafe { wv.ExecuteScript(PCWSTR(script.as_ptr()), &handler) }.is_err() {
            return crate::TabSnapshot::default();
        }
        // Bound the snapshot wait so a hung or alerting page never freezes Trailmix.
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
        let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
        while !done.get() && std::time::Instant::now() < deadline {
            let got = unsafe {
                windows::Win32::UI::WindowsAndMessaging::PeekMessageW(
                    &mut msg,
                    None,
                    0,
                    0,
                    windows::Win32::UI::WindowsAndMessaging::PM_REMOVE,
                )
            };
            if got.as_bool() {
                unsafe {
                    let _ = windows::Win32::UI::WindowsAndMessaging::TranslateMessage(&msg);
                    windows::Win32::UI::WindowsAndMessaging::DispatchMessageW(&msg);
                }
            } else {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        let Some(raw) = out.borrow_mut().take() else {
            return crate::TabSnapshot::default();
        };
        // ExecuteScript returns a JSON-encoded string containing our JSON object.
        let inner: String = serde_json::from_str(&raw).unwrap_or(raw);
        let val: serde_json::Value = match serde_json::from_str(&inner) {
            Ok(v) => v,
            Err(_) => return crate::TabSnapshot::default(),
        };
        crate::TabSnapshot {
            scroll_y: val.get("scroll_y").and_then(|v| v.as_f64()).unwrap_or(0.0),
            video_time: val.get("video_time").and_then(|v| v.as_f64()),
        }
    }

    fn restore_snapshot(&mut self, snap: &crate::TabSnapshot) {
        let Some(wv) = self.com.as_ref().and_then(|c| c.webview.as_ref()).cloned() else {
            return;
        };
        let scroll_y = if snap.scroll_y.is_finite() && snap.scroll_y >= 0.0 {
            snap.scroll_y
        } else {
            0.0
        };
        let video_js = match snap.video_time.filter(|t| t.is_finite() && *t >= 0.0) {
            Some(t) => format!(
                "setTimeout(function(){{var v=document.querySelector('video');if(v){{try{{v.currentTime={t};}}catch(e){{}}}}}},1200);"
            ),
            None => String::new(),
        };
        let js = format!("setTimeout(function(){{window.scrollTo(0,{scroll_y});}},400);{video_js}");
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let token_slot = std::sync::Arc::new(std::sync::atomic::AtomicI64::new(0));
        let token_cb = token_slot.clone();
        let wv_cb = wv.clone();
        let mut token: i64 = 0;
        let ok = unsafe {
            wv.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |_sender, _args| {
                    if !done.swap(true, std::sync::atomic::Ordering::Relaxed) {
                        let hjs = HSTRING::from(js.as_str());
                        let _ = wv_cb.ExecuteScript(PCWSTR(hjs.as_ptr()), None);
                        let tok = token_cb.load(std::sync::atomic::Ordering::Acquire);
                        if tok != 0 {
                            let _ = wv_cb.remove_NavigationCompleted(tok);
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )
        };
        if ok.is_ok() {
            token_slot.store(token, std::sync::atomic::Ordering::Release);
        }
    }

    fn destroy(&mut self) {
        if let Some(com) = self.com.take()
            && let Some(ctrl) = com.controller
        {
            unsafe {
                let _ = ctrl.Close();
            }
        }
        self.parent_hwnd = 0;
        self.url = None;
        self.suspended = false;
    }
}
