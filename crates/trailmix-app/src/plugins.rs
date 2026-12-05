//! Connects the plugin host to the app: starts it, runs plugin commands, applies what plugins
//! ask for, and keeps them told about the theme.

use crate::app::{App, Msg};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use trailmix_explorer::Command;
use trailmix_plugin::{Action, Context, Event, Host};

const MAX_NOTICE_CHARS: usize = 200;
const MAX_COPY_BYTES: usize = 64 * 1024;

/// Plugin text goes in the status bar: one line, bounded, no control characters.
fn tidy(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control())
        .take(MAX_NOTICE_CHARS)
        .collect()
}

impl App {
    pub fn plugins_dir(&self) -> PathBuf {
        self.config_path
            .parent()
            .map(|p| p.join("plugins"))
            .unwrap_or_else(|| PathBuf::from("plugins"))
    }

    /// Reads the manifests under `dir` (nothing else) and registers their commands.
    pub fn start_plugins(&mut self, dir: &Path) {
        let (tx, waker) = (self.tx.clone(), self.waker.clone());
        let sink = Arc::new(move |e: Event| {
            let _ = tx.send(Msg::Plugin(e));
            if let Some(w) = &waker {
                w();
            }
        });
        let (host, problems) = Host::scan(dir, &self.settings.disabled_plugins, sink);
        self.plugin_problems = problems
            .iter()
            .map(|p| format!("{}: {}", p.dir.display(), p.error))
            .collect();
        self.plugins = Some(Arc::new(host));
        self.push_theme_to_plugins();
        self.refresh_plugin_commands();
    }

    pub fn refresh_plugin_commands(&mut self) {
        let cmds = self
            .plugins
            .as_ref()
            .map(|h| h.commands())
            .unwrap_or_default();
        self.set_extra_commands(cmds);
    }

    pub fn push_theme_to_plugins(&self) {
        if let (Some(h), Ok(json)) = (
            &self.plugins,
            serde_json::to_string(&serde_json::json!({
                "id": self.theme.id,
                "name": self.theme.name,
                "dark": self.theme.dark,
                "tokens": self.theme.tokens.plugin_view(),
            })),
        ) {
            h.push_theme(&json);
        }
    }

    /// Runs a plugin's command. False if no plugin provides it.
    pub(crate) fn run_plugin_command(&mut self, id: &str) -> bool {
        let Some(host) = self.plugins.clone().filter(|h| h.owns(id)) else {
            return false;
        };
        let t = self.explorer.active();
        let ctx = Context {
            cwd: t.path().display().to_string(),
            selection: t
                .selected_paths()
                .iter()
                .map(|p| p.display().to_string())
                .collect(),
        };
        if let Err(e) = host.run_command(id, &ctx) {
            self.notice = Some(tidy(&e));
        }
        true
    }

    pub(crate) fn plugin_event(&mut self, e: Event) {
        match e {
            Event::Actions {
                plugin,
                actions,
                denied,
                ..
            } => {
                for a in actions {
                    self.apply_action(a);
                }
                if !denied.is_empty() {
                    self.notice = Some(tidy(&format!(
                        "{plugin} asked for {} without permission",
                        denied.join(", ")
                    )));
                }
            }
            Event::Failed { plugin, error } => {
                self.notice = Some(tidy(&format!("{plugin} failed: {error}")))
            }
            Event::Tripped { plugin, reason } => {
                self.notice = Some(tidy(&format!(
                    "{plugin} is switched off for this session: {reason}"
                )));
                self.refresh_plugin_commands();
            }
        }
    }

    fn apply_action(&mut self, a: Action) {
        match a {
            Action::Notify { text } => self.info = Some(tidy(&text)),
            Action::Copy { text } => {
                if text.len() <= MAX_COPY_BYTES {
                    self.clipboard_out = Some(text);
                } else {
                    self.notice = Some("A plugin tried to copy more than 64 KiB; ignored".into());
                }
            }
            Action::Navigate { path } => {
                let p = PathBuf::from(path);
                if p.is_dir() {
                    self.dispatch(Command::Navigate(p));
                } else {
                    self.notice = Some(tidy(&format!(
                        "A plugin asked to open a folder that does not exist: {}",
                        p.display()
                    )));
                }
            }
        }
    }

    pub fn set_plugin_enabled(&mut self, id: &str, on: bool) {
        self.settings.disabled_plugins.retain(|d| d != id);
        if !on {
            self.settings.disabled_plugins.push(id.to_string());
        }
        if let Some(h) = &self.plugins {
            h.set_enabled(id, on);
        }
        self.refresh_plugin_commands();
        self.save_settings();
    }
}
