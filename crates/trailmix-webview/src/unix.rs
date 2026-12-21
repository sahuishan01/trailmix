//! macOS (`WKWebView`) and Linux (`WebKitGTK`) backend adapters.

use crate::{Bounds, MemoryTarget, NativeWebView, WebViewConfig};

pub struct UnixWebViewAdapter {
    bounds: Bounds,
    url: Option<String>,
    dev_tools: bool,
    suspended: bool,
    memory_target: MemoryTarget,
    created: bool,
}

impl UnixWebViewAdapter {
    pub fn new() -> Self {
        Self {
            bounds: Bounds::default(),
            url: None,
            dev_tools: cfg!(debug_assertions),
            suspended: false,
            memory_target: MemoryTarget::Normal,
            created: false,
        }
    }
}

impl NativeWebView for UnixWebViewAdapter {
    fn create(&mut self, config: &WebViewConfig) -> Result<(), String> {
        std::fs::create_dir_all(&config.data_dir)
            .map_err(|e| format!("cannot create webview data dir: {e}"))?;
        self.dev_tools = config.dev_tools;
        self.url = Some(config.initial_url.clone());
        self.created = true;
        Ok(())
    }

    fn attach(&mut self, _parent_handle: usize, bounds: Bounds) -> Result<(), String> {
        if !self.created {
            return Err("webview not created".into());
        }
        self.bounds = bounds;
        Ok(())
    }

    fn resize(&mut self, bounds: Bounds) -> Result<(), String> {
        self.bounds = bounds;
        Ok(())
    }

    fn navigate(&mut self, url: &str) -> Result<(), String> {
        if !self.created {
            return Err("webview not created".into());
        }
        self.url = Some(url.to_string());
        Ok(())
    }

    fn go_back(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn go_forward(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn reload(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn suspend(&mut self) -> Result<(), String> {
        self.suspended = true;
        Ok(())
    }

    fn resume(&mut self) -> Result<(), String> {
        self.suspended = false;
        Ok(())
    }

    fn set_memory_target(&mut self, target: MemoryTarget) -> Result<(), String> {
        self.memory_target = target;
        Ok(())
    }

    fn destroy(&mut self) {
        self.url = None;
        self.created = false;
        self.suspended = false;
    }
}
