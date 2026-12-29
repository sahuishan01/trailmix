//! Host-managed, OS-native WebView abstraction for Trailmix plugins.
//!
//! All platform FFI is isolated inside `win` (WebView2 on Windows) and `unix` (`WKWebView` /
//! `WebKitGTK` adapters), keeping `trailmix-app` `#![forbid(unsafe_code)]`.

#![deny(unsafe_op_in_unsafe_fn)]

pub mod policy;

#[cfg(not(windows))]
mod unix;
#[cfg(windows)]
mod win;

use policy::{PolicyError, origin_of, validate_url};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

static OWNER_HWND: AtomicUsize = AtomicUsize::new(0);

/// Records the host window handle (`HWND` on Windows) that embedded WebViews attach to.
pub fn set_owner_hwnd(hwnd: usize) {
    OWNER_HWND.store(hwnd, Ordering::Relaxed);
}

/// Returns the recorded host window handle (`0` if unset).
pub fn owner_hwnd() -> usize {
    OWNER_HWND.load(Ordering::Relaxed)
}

/// Releases the cached shared WebView2 environment when all browser tabs are closed.
pub fn release_environment() {
    #[cfg(windows)]
    win::release_environment();
}

/// Best-effort removal of the sandboxed WebView user-data directory (cookies, cache, history).
pub fn clear_browsing_data(plugin_dir: &std::path::Path) {
    if let Ok(dir) = policy::user_data_dir(plugin_dir) {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Returns Win32 keyboard focus to the host window so overlaid text inputs can receive typing.
pub fn focus_owner() {
    #[cfg(windows)]
    win::focus_owner(owner_hwnd());
}

/// Rectangle of the embedded WebView relative to its host parent surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Memory usage target for the underlying WebView runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryTarget {
    Normal,
    Low,
}

/// Configuration for creating a WebView instance.
#[derive(Clone, Debug)]
pub struct WebViewConfig {
    /// Sandboxed user-data directory inside the plugin's own folder.
    pub data_dir: PathBuf,
    /// Initial validated `https://` URL.
    pub initial_url: String,
    /// Whether DevTools / context menu inspection are enabled (false in release builds).
    pub dev_tools: bool,
}

impl WebViewConfig {
    pub fn new(plugin_dir: &std::path::Path, initial_url: &str) -> Result<Self, PolicyError> {
        Ok(Self {
            data_dir: policy::user_data_dir(plugin_dir)?,
            initial_url: validate_url(initial_url)?,
            dev_tools: cfg!(debug_assertions),
        })
    }
}

/// Lightweight state captured before hibernating a tab so scroll/video position restores on wake.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TabSnapshot {
    pub scroll_y: f64,
    pub video_time: Option<f64>,
}

/// Thin OS abstraction implemented by each platform backend.
pub trait NativeWebView: Send {
    fn create(&mut self, config: &WebViewConfig) -> Result<(), String>;
    fn attach(&mut self, parent_handle: usize, bounds: Bounds) -> Result<(), String>;
    fn resize(&mut self, bounds: Bounds) -> Result<(), String>;
    fn navigate(&mut self, url: &str) -> Result<(), String>;
    fn go_back(&mut self) -> Result<(), String>;
    fn go_forward(&mut self) -> Result<(), String>;
    fn reload(&mut self) -> Result<(), String>;
    fn suspend(&mut self) -> Result<(), String>;
    fn resume(&mut self) -> Result<(), String>;
    fn set_memory_target(&mut self, target: MemoryTarget) -> Result<(), String>;
    fn poll_url(&mut self) -> Option<String> {
        None
    }
    fn capture_snapshot(&mut self) -> TabSnapshot {
        TabSnapshot::default()
    }
    fn restore_snapshot(&mut self, _snap: &TabSnapshot) {}
    fn is_playing_audio(&self) -> bool {
        false
    }
    fn browser_process_id(&self) -> Option<u32> {
        None
    }
    fn destroy(&mut self);
}

/// Creates the platform's default [`NativeWebView`] adapter.
pub fn platform_backend() -> Box<dyn NativeWebView> {
    #[cfg(windows)]
    {
        Box::new(win::WebView2Adapter::new())
    }
    #[cfg(not(windows))]
    {
        Box::new(unix::UnixWebViewAdapter::new())
    }
}

/// High-level safe wrapper enforcing URL policy, idle suspension, and clean teardown.
pub struct WebViewHost {
    backend: Box<dyn NativeWebView>,
    config: WebViewConfig,
    current_url: String,
    allowed_origin: String,
    suspended: bool,
    memory_target: MemoryTarget,
    last_bounds: Bounds,
    destroyed: bool,
}

impl WebViewHost {
    /// Lazily creates and navigates a new host-managed WebView instance.
    pub fn open(config: WebViewConfig) -> Result<Self, String> {
        let initial_url = validate_url(&config.initial_url).map_err(|e| e.to_string())?;
        let allowed_origin = origin_of(&initial_url).unwrap_or_default();
        let mut backend = platform_backend();
        backend.create(&config)?;
        let owner = owner_hwnd();
        if owner != 0 {
            backend.attach(owner, Bounds::default())?;
        } else {
            backend.navigate(&initial_url)?;
        }
        Ok(Self {
            backend,
            config,
            current_url: initial_url,
            allowed_origin,
            suspended: false,
            memory_target: MemoryTarget::Normal,
            last_bounds: Bounds::default(),
            destroyed: false,
        })
    }

    pub fn current_url(&self) -> &str {
        &self.current_url
    }

    pub fn allowed_origin(&self) -> &str {
        &self.allowed_origin
    }

    pub fn is_suspended(&self) -> bool {
        self.suspended
    }

    pub fn memory_target(&self) -> MemoryTarget {
        self.memory_target
    }

    pub fn dev_tools_enabled(&self) -> bool {
        self.config.dev_tools
    }

    pub fn data_dir(&self) -> &std::path::Path {
        &self.config.data_dir
    }

    pub fn navigate(&mut self, url: &str) -> Result<(), String> {
        let valid = validate_url(url).map_err(|e| e.to_string())?;
        self.backend.navigate(&valid)?;
        self.current_url = valid.clone();
        self.allowed_origin = origin_of(&valid).unwrap_or_default();
        Ok(())
    }

    pub fn go_back(&mut self) -> Result<(), String> {
        self.backend.go_back()
    }

    pub fn go_forward(&mut self) -> Result<(), String> {
        self.backend.go_forward()
    }

    pub fn reload(&mut self) -> Result<(), String> {
        self.backend.reload()
    }

    pub fn resize(&mut self, bounds: Bounds) -> Result<(), String> {
        self.last_bounds = bounds;
        self.backend.resize(bounds)
    }

    pub fn set_bounds_if_changed(&mut self, bounds: Bounds) {
        if bounds != self.last_bounds && !self.destroyed {
            let _ = self.resize(bounds);
        }
    }

    pub fn poll_url(&mut self) -> Option<String> {
        if self.destroyed {
            return None;
        }
        let url = self.backend.poll_url()?;
        self.current_url = url.clone();
        self.allowed_origin = origin_of(&url).unwrap_or_default();
        Some(url)
    }

    pub fn capture_snapshot(&mut self) -> TabSnapshot {
        if self.destroyed {
            return TabSnapshot::default();
        }
        self.backend.capture_snapshot()
    }

    pub fn restore_snapshot(&mut self, snap: &TabSnapshot) {
        if !self.destroyed {
            self.backend.restore_snapshot(snap);
        }
    }

    pub fn is_playing_audio(&self) -> bool {
        !self.destroyed && self.backend.is_playing_audio()
    }

    /// Trims the shared WebView2 process tree's OS working set. Call only when ALL tabs are
    /// suspended/idle so active or audio-playing tabs are not paged out.
    pub fn trim_browser_working_set(&self) {
        #[cfg(windows)]
        if !self.destroyed
            && let Some(bpid) = self.backend.browser_process_id()
        {
            win::trim_process_tree(bpid);
        }
    }

    /// Suspends rendering and lowers the memory usage target when the pane is hidden/unfocused.
    /// Tabs playing audio stay active in the background so playback is never interrupted.
    pub fn suspend(&mut self) -> Result<(), String> {
        if self.suspended || self.destroyed {
            return Ok(());
        }
        if !self.is_playing_audio() {
            self.backend.set_memory_target(MemoryTarget::Low)?;
            self.memory_target = MemoryTarget::Low;
        }
        self.backend.suspend()?;
        self.suspended = true;
        Ok(())
    }

    /// Resumes rendering and restores normal memory target when the pane becomes active again.
    pub fn resume(&mut self) -> Result<(), String> {
        if !self.suspended || self.destroyed {
            return Ok(());
        }
        self.backend.set_memory_target(MemoryTarget::Normal)?;
        self.backend.resume()?;
        self.memory_target = MemoryTarget::Normal;
        self.suspended = false;
        Ok(())
    }

    /// Explicitly unregisters handlers and disposes the native WebView.
    pub fn close(&mut self) {
        if !self.destroyed {
            self.backend.destroy();
            self.destroyed = true;
        }
    }
}

impl Drop for WebViewHost {
    fn drop(&mut self) {
        self.close();
    }
}
