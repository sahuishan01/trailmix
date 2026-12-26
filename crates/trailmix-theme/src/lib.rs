//! Trailmix themes: a serializable set of design tokens, independent of any UI toolkit.
//!
//! The same `Theme` value is rendered by the app and handed to plugins, so a plugin
//! always matches the host without knowing anything about the renderer.

use serde::{Deserialize, Serialize};

/// A colour written as `#rrggbb` or `#rrggbbaa`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Hex(pub String);

impl Hex {
    pub fn is_valid(&self) -> bool {
        let s = self.0.as_str();
        s.starts_with('#')
            && matches!(s.len(), 7 | 9)
            && s[1..].chars().all(|c| c.is_ascii_hexdigit())
    }
}

fn h(s: &str) -> Hex {
    Hex(s.to_string())
}

/// Semantic design tokens: views ask for a role ("recessed surface", "subtle border"), never
/// for a colour. Any colour may carry alpha (`#rrggbbaa`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    // Surfaces, from the outside in.
    /// Sidebar, tab bar, status bar: the frame around the content.
    pub bg_window: Hex,
    /// The file list.
    pub bg_primary: Hex,
    /// Toolbar and preview pane.
    pub bg_secondary: Hex,
    /// Context menus and dialogs.
    pub bg_elevated: Hex,
    /// Wells: breadcrumb pill, code preview, input fields, segmented-control tracks.
    pub bg_recessed: Hex,
    // Borders.
    /// Pane dividers and table rules.
    pub border_subtle: Hex,
    /// Popovers, inputs and buttons.
    pub border_strong: Hex,
    // Text.
    pub text_primary: Hex,
    pub text_secondary: Hex,
    pub text_muted: Hex,
    // Interactive.
    pub row_hover: Hex,
    /// Faint tint on every other row when "Row colours" is on.
    pub row_zebra: Hex,
    pub row_selected_bg: Hex,
    pub row_selected_border: Hex,
    pub accent: Hex,
    pub accent_text: Hex,
    /// Folder icons.
    pub folder: Hex,
    // Status.
    pub drive_normal: Hex,
    /// A drive over 75% full.
    pub drive_warn: Hex,
    /// A drive over 90% full.
    pub drive_critical: Hex,
    pub danger_text: Hex,
    pub danger_hover_bg: Hex,
    // Glass: how opaque each kind of surface is while "Glass effect" is on (percent), and the
    // edge light that makes a floating surface read as glass.
    /// Sidebar.
    pub glass_sidebar_alpha: u8,
    /// Tab bar, toolbar, status bar, preview pane.
    pub glass_chrome_alpha: u8,
    /// The file list: kept high so names, sizes and dates stay sharp.
    pub glass_content_alpha: u8,
    /// Context menus and dialogs.
    pub glass_elevated_alpha: u8,
    /// 1px outline around floating surfaces.
    pub glass_border_outer: Hex,
    /// 1px highlight along the top inner edge of floating surfaces.
    pub glass_specular_top: Hex,
    /// The window colour with the alpha the operating system's acrylic tint should use
    /// (Windows 10's `ACCENT_ENABLE_ACRYLICBLURBEHIND` gradient colour).
    pub glass_tint: Hex,
}

impl Tokens {
    /// Every token with its name, for validation and tooling.
    pub fn all(&self) -> [(&'static str, &Hex); 25] {
        [
            ("bg_window", &self.bg_window),
            ("bg_primary", &self.bg_primary),
            ("bg_secondary", &self.bg_secondary),
            ("bg_elevated", &self.bg_elevated),
            ("bg_recessed", &self.bg_recessed),
            ("border_subtle", &self.border_subtle),
            ("border_strong", &self.border_strong),
            ("text_primary", &self.text_primary),
            ("text_secondary", &self.text_secondary),
            ("text_muted", &self.text_muted),
            ("row_hover", &self.row_hover),
            ("row_zebra", &self.row_zebra),
            ("row_selected_bg", &self.row_selected_bg),
            ("row_selected_border", &self.row_selected_border),
            ("accent", &self.accent),
            ("accent_text", &self.accent_text),
            ("folder", &self.folder),
            ("drive_normal", &self.drive_normal),
            ("drive_warn", &self.drive_warn),
            ("drive_critical", &self.drive_critical),
            ("danger_text", &self.danger_text),
            ("danger_hover_bg", &self.danger_hover_bg),
            ("glass_border_outer", &self.glass_border_outer),
            ("glass_specular_top", &self.glass_specular_top),
            ("glass_tint", &self.glass_tint),
        ]
    }

    /// Sets the token called `name` (as `all` names them). False for an unknown name.
    pub fn set(&mut self, name: &str, value: Hex) -> bool {
        let slot = match name {
            "bg_window" => &mut self.bg_window,
            "bg_primary" => &mut self.bg_primary,
            "bg_secondary" => &mut self.bg_secondary,
            "bg_elevated" => &mut self.bg_elevated,
            "bg_recessed" => &mut self.bg_recessed,
            "border_subtle" => &mut self.border_subtle,
            "border_strong" => &mut self.border_strong,
            "text_primary" => &mut self.text_primary,
            "text_secondary" => &mut self.text_secondary,
            "text_muted" => &mut self.text_muted,
            "row_hover" => &mut self.row_hover,
            "row_zebra" => &mut self.row_zebra,
            "row_selected_bg" => &mut self.row_selected_bg,
            "row_selected_border" => &mut self.row_selected_border,
            "accent" => &mut self.accent,
            "accent_text" => &mut self.accent_text,
            "folder" => &mut self.folder,
            "drive_normal" => &mut self.drive_normal,
            "drive_warn" => &mut self.drive_warn,
            "drive_critical" => &mut self.drive_critical,
            "danger_text" => &mut self.danger_text,
            "danger_hover_bg" => &mut self.danger_hover_bg,
            "glass_border_outer" => &mut self.glass_border_outer,
            "glass_specular_top" => &mut self.glass_specular_top,
            "glass_tint" => &mut self.glass_tint,
            _ => return false,
        };
        *slot = value;
        true
    }

    /// The small, stable set of colours plugins are given (the original token names), so
    /// restyling the app never breaks a plugin.
    pub fn plugin_view(&self) -> serde_json::Value {
        serde_json::json!({
            "bg": self.bg_primary, "surface": self.bg_secondary,
            "surface_hover": self.row_hover, "border": self.border_subtle,
            "text": self.text_primary, "text_muted": self.text_secondary,
            "accent": self.accent, "accent_text": self.accent_text,
            "danger": self.danger_text, "folder": self.folder,
            "selection": self.row_selected_bg,
        })
    }
}

/// `#rrggbb` plus an alpha percentage.
fn alpha(hex: &str, percent: u32) -> Hex {
    let base = &hex[..7];
    Hex(format!("{base}{:02x}", (percent * 255 + 50) / 100))
}

/// Everything a theme author chooses; the rest follows from whether it is dark or light.
struct Palette {
    dark: bool,
    window: &'static str,
    primary: &'static str,
    secondary: &'static str,
    elevated: &'static str,
    recessed: &'static str,
    text: [&'static str; 3],
    accent: &'static str,
    accent_text: &'static str,
    folder: &'static str,
}

impl Palette {
    fn tokens(&self) -> Tokens {
        let ink = if self.dark { "#ffffff" } else { "#000000" };
        let (sub, strong, hover, zebra) = if self.dark {
            (9, 17, 5, 3)
        } else {
            (8, 15, 5, 3)
        };
        let (warn, crit, danger) = if self.dark {
            ("#d9a441", "#e5786d", "#f87171")
        } else {
            ("#b7791f", "#c2410c", "#dc2626")
        };
        Tokens {
            bg_window: h(self.window),
            bg_primary: h(self.primary),
            bg_secondary: h(self.secondary),
            bg_elevated: h(self.elevated),
            bg_recessed: h(self.recessed),
            border_subtle: alpha(ink, sub),
            border_strong: alpha(ink, strong),
            text_primary: h(self.text[0]),
            text_secondary: h(self.text[1]),
            text_muted: h(self.text[2]),
            row_hover: alpha(ink, hover),
            row_zebra: alpha(ink, zebra),
            row_selected_bg: alpha(self.accent, 20),
            row_selected_border: alpha(self.accent, 45),
            accent: h(self.accent),
            accent_text: h(self.accent_text),
            folder: h(self.folder),
            drive_normal: alpha(self.accent, 80),
            drive_warn: h(warn),
            drive_critical: h(crit),
            danger_text: h(danger),
            danger_hover_bg: alpha(danger, 14),
            glass_sidebar_alpha: if self.dark { 68 } else { 72 },
            glass_chrome_alpha: if self.dark { 72 } else { 76 },
            glass_content_alpha: if self.dark { 90 } else { 92 },
            glass_elevated_alpha: if self.dark { 80 } else { 84 },
            glass_border_outer: if self.dark {
                alpha("#ffffff", 12)
            } else {
                alpha("#000000", 8)
            },
            glass_tint: alpha(self.window, if self.dark { 62 } else { 66 }),
            glass_specular_top: if self.dark {
                alpha("#ffffff", 18)
            } else {
                alpha("#ffffff", 75)
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Theme {
    /// Stable identifier, e.g. `trailmix-dark`.
    pub id: String,
    pub name: String,
    pub dark: bool,
    pub tokens: Tokens,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ThemeError {
    Parse(String),
    BadColor(&'static str),
    EmptyId,
    InvalidId,
}

impl std::fmt::Display for ThemeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ThemeError::Parse(e) => write!(f, "theme parse error: {e}"),
            ThemeError::BadColor(t) => write!(f, "token `{t}` is not a #rrggbb[aa] colour"),
            ThemeError::EmptyId => write!(f, "theme id is empty"),
            ThemeError::InvalidId => write!(f, "theme id cannot contain path separators or '..'"),
        }
    }
}
impl std::error::Error for ThemeError {}

impl Theme {
    pub fn from_toml(src: &str) -> Result<Theme, ThemeError> {
        let t: Theme = toml::from_str(src).map_err(|e| ThemeError::Parse(e.to_string()))?;
        t.validate()?;
        Ok(t)
    }

    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).expect("theme serializes")
    }

    pub fn validate(&self) -> Result<(), ThemeError> {
        if self.id.trim().is_empty() {
            return Err(ThemeError::EmptyId);
        }
        if self.id == "."
            || self.id.contains("..")
            || self.id.contains(['/', '\\'])
            || self.id.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
            return Err(ThemeError::InvalidId);
        }
        for (name, v) in self.tokens.all() {
            if !v.is_valid() {
                return Err(ThemeError::BadColor(name));
            }
        }
        Ok(())
    }

    pub fn dark() -> Theme {
        Theme {
            id: "trailmix-dark".into(),
            name: "Trailmix Dark".into(),
            dark: true,
            tokens: Palette {
                dark: true,
                window: "#111318",
                primary: "#161920",
                secondary: "#13161C",
                elevated: "#1C2029",
                recessed: "#0D0F14",
                text: ["#E6E8EE", "#8B92A5", "#52586A"],
                accent: "#3B82F6",
                accent_text: "#FFFFFF",
                folder: "#E5B04A",
            }
            .tokens(),
        }
    }

    pub fn light() -> Theme {
        Theme {
            id: "trailmix-light".into(),
            name: "Trailmix Light".into(),
            dark: false,
            tokens: Palette {
                dark: false,
                window: "#F3F4F6",
                primary: "#FFFFFF",
                secondary: "#F9FAFB",
                elevated: "#FFFFFF",
                recessed: "#ECEEF2",
                text: ["#111827", "#4B5563", "#9CA3AF"],
                accent: "#2563EB",
                accent_text: "#FFFFFF",
                folder: "#D9A21B",
            }
            .tokens(),
        }
    }

    pub fn midnight() -> Theme {
        Theme {
            id: "trailmix-midnight".into(),
            name: "Midnight".into(),
            dark: true,
            tokens: Palette {
                dark: true,
                window: "#0B0D12",
                primary: "#10131A",
                secondary: "#0D1017",
                elevated: "#171B24",
                recessed: "#080A0E",
                text: ["#E2E8F0", "#94A3B8", "#475569"],
                accent: "#6366F1",
                accent_text: "#FFFFFF",
                folder: "#E5B04A",
            }
            .tokens(),
        }
    }

    pub fn sand() -> Theme {
        Theme {
            id: "trailmix-sand".into(),
            name: "Sand".into(),
            dark: false,
            tokens: Palette {
                dark: false,
                window: "#F2EFE9",
                primary: "#FAF8F5",
                secondary: "#F5F2EC",
                elevated: "#FFFFFF",
                recessed: "#EAE5DC",
                text: ["#292524", "#57534E", "#A8A29E"],
                accent: "#D97706",
                accent_text: "#FFFFFF",
                folder: "#D99A1E",
            }
            .tokens(),
        }
    }

    pub fn aurora_night() -> Theme {
        Theme {
            id: "trailmix-aurora-night".into(),
            name: "Aurora Night".into(),
            dark: true,
            tokens: Palette {
                dark: true,
                window: "#12171D",
                primary: "#171E26",
                secondary: "#141A21",
                elevated: "#1E2731",
                recessed: "#0E1318",
                text: ["#E2ECE9", "#8BA0A8", "#53666E"],
                accent: "#14B8A6",
                accent_text: "#04201C",
                folder: "#E5B04A",
            }
            .tokens(),
        }
    }

    pub fn aurora_day() -> Theme {
        Theme {
            id: "trailmix-aurora-day".into(),
            name: "Aurora Day".into(),
            dark: false,
            tokens: Palette {
                dark: false,
                window: "#EBF0F0",
                primary: "#F7FAFA",
                secondary: "#F0F5F5",
                elevated: "#FFFFFF",
                recessed: "#E2E9E9",
                text: ["#0F172A", "#475569", "#94A3B8"],
                accent: "#0D9488",
                accent_text: "#FFFFFF",
                folder: "#D99A1E",
            }
            .tokens(),
        }
    }

    pub fn nord() -> Theme {
        Theme {
            id: "trailmix-nord".into(),
            name: "Nord".into(),
            dark: true,
            tokens: Palette {
                dark: true,
                window: "#242933",
                primary: "#2E3440",
                secondary: "#2A303B",
                elevated: "#3B4252",
                recessed: "#20242D",
                text: ["#ECEFF4", "#A7B0C0", "#6B7589"],
                accent: "#88C0D0",
                accent_text: "#1F2A30",
                folder: "#EBCB8B",
            }
            .tokens(),
        }
    }

    pub fn dracula() -> Theme {
        Theme {
            id: "trailmix-dracula".into(),
            name: "Dracula".into(),
            dark: true,
            tokens: Palette {
                dark: true,
                window: "#1E1F29",
                primary: "#282A36",
                secondary: "#232530",
                elevated: "#343746",
                recessed: "#191A23",
                text: ["#F8F8F2", "#B6B8CF", "#6C6F93"],
                accent: "#BD93F9",
                accent_text: "#1E1230",
                folder: "#FFB86C",
            }
            .tokens(),
        }
    }

    pub fn solarized_dark() -> Theme {
        Theme {
            id: "trailmix-solarized-dark".into(),
            name: "Solarized Dark".into(),
            dark: true,
            tokens: Palette {
                dark: true,
                window: "#00212B",
                primary: "#002B36",
                secondary: "#00252F",
                elevated: "#073642",
                recessed: "#001E26",
                text: ["#EEE8D5", "#93A1A1", "#657B83"],
                accent: "#268BD2",
                accent_text: "#FDF6E3",
                folder: "#B58900",
            }
            .tokens(),
        }
    }

    pub fn solarized_light() -> Theme {
        Theme {
            id: "trailmix-solarized-light".into(),
            name: "Solarized Light".into(),
            dark: false,
            tokens: Palette {
                dark: false,
                window: "#EEE8D5",
                primary: "#FDF6E3",
                secondary: "#F5EFDC",
                elevated: "#FFFBF0",
                recessed: "#E6DFC8",
                text: ["#073642", "#586E75", "#93A1A1"],
                accent: "#2AA198",
                accent_text: "#FDF6E3",
                folder: "#B58900",
            }
            .tokens(),
        }
    }

    pub fn gruvbox_dark() -> Theme {
        Theme {
            id: "trailmix-gruvbox-dark".into(),
            name: "Gruvbox Dark".into(),
            dark: true,
            tokens: Palette {
                dark: true,
                window: "#1D2021",
                primary: "#282828",
                secondary: "#242424",
                elevated: "#3C3836",
                recessed: "#181A1B",
                text: ["#EBDBB2", "#BDAE93", "#7C6F64"],
                accent: "#D79921",
                accent_text: "#282828",
                folder: "#FABD2F",
            }
            .tokens(),
        }
    }

    pub fn gruvbox_light() -> Theme {
        Theme {
            id: "trailmix-gruvbox-light".into(),
            name: "Gruvbox Light".into(),
            dark: false,
            tokens: Palette {
                dark: false,
                window: "#EBDBB2",
                primary: "#FBF1C7",
                secondary: "#F2E5BC",
                elevated: "#FFF8DC",
                recessed: "#E0D0A5",
                text: ["#3C3836", "#665C54", "#928374"],
                accent: "#B57614",
                accent_text: "#FBF1C7",
                folder: "#D79921",
            }
            .tokens(),
        }
    }

    pub fn tokyo_night() -> Theme {
        Theme {
            id: "trailmix-tokyo-night".into(),
            name: "Tokyo Night".into(),
            dark: true,
            tokens: Palette {
                dark: true,
                window: "#16161E",
                primary: "#1A1B26",
                secondary: "#181925",
                elevated: "#24283B",
                recessed: "#13141C",
                text: ["#C0CAF5", "#9AA5CE", "#565F89"],
                accent: "#7AA2F7",
                accent_text: "#10131F",
                folder: "#E0AF68",
            }
            .tokens(),
        }
    }

    pub fn catppuccin_mocha() -> Theme {
        Theme {
            id: "trailmix-catppuccin-mocha".into(),
            name: "Catppuccin Mocha".into(),
            dark: true,
            tokens: Palette {
                dark: true,
                window: "#181825",
                primary: "#1E1E2E",
                secondary: "#1A1A28",
                elevated: "#313244",
                recessed: "#11111B",
                text: ["#CDD6F4", "#A6ADC8", "#6C7086"],
                accent: "#CBA6F7",
                accent_text: "#1E1E2E",
                folder: "#F9E2AF",
            }
            .tokens(),
        }
    }

    pub fn catppuccin_latte() -> Theme {
        Theme {
            id: "trailmix-catppuccin-latte".into(),
            name: "Catppuccin Latte".into(),
            dark: false,
            tokens: Palette {
                dark: false,
                window: "#E6E9EF",
                primary: "#EFF1F5",
                secondary: "#E9ECF1",
                elevated: "#FFFFFF",
                recessed: "#DCE0E8",
                text: ["#4C4F69", "#6C6F85", "#9CA0B0"],
                accent: "#8839EF",
                accent_text: "#FFFFFF",
                folder: "#DF8E1D",
            }
            .tokens(),
        }
    }

    pub fn rose_pine() -> Theme {
        Theme {
            id: "trailmix-rose-pine".into(),
            name: "Rosé Pine".into(),
            dark: true,
            tokens: Palette {
                dark: true,
                window: "#191724",
                primary: "#1F1D2E",
                secondary: "#1B1929",
                elevated: "#26233A",
                recessed: "#14121F",
                text: ["#E0DEF4", "#908CAA", "#6E6A86"],
                accent: "#EBBCBA",
                accent_text: "#191724",
                folder: "#F6C177",
            }
            .tokens(),
        }
    }

    pub fn builtin() -> Vec<Theme> {
        vec![
            Theme::dark(),
            Theme::light(),
            Theme::midnight(),
            Theme::sand(),
            Theme::aurora_night(),
            Theme::aurora_day(),
            Theme::nord(),
            Theme::dracula(),
            Theme::solarized_dark(),
            Theme::solarized_light(),
            Theme::gruvbox_dark(),
            Theme::gruvbox_light(),
            Theme::tokyo_night(),
            Theme::catppuccin_mocha(),
            Theme::catppuccin_latte(),
            Theme::rose_pine(),
        ]
    }

    pub fn find_builtin(id: &str) -> Option<Theme> {
        Theme::builtin().into_iter().find(|t| t.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_themes_are_valid_and_unique() {
        let all = Theme::builtin();
        for t in &all {
            t.validate().unwrap();
        }
        assert_eq!(all.len(), 16);
        let mut ids: Vec<_> = all.iter().map(|t| t.id.clone()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 16, "ids are unique");
    }

    #[test]
    fn presets_use_the_specified_surfaces_text_and_accent() {
        let d = Theme::dark().tokens;
        assert_eq!(d.bg_window.0, "#111318");
        assert_eq!(d.bg_recessed.0, "#0D0F14");
        assert_eq!(d.text_muted.0, "#52586A");
        assert_eq!(d.accent.0, "#3B82F6");
        let l = Theme::aurora_day().tokens;
        assert_eq!(l.bg_primary.0, "#F7FAFA");
        assert_eq!(l.accent.0, "#0D9488");
        // Light themes tint with black, dark ones with white.
        assert!(Theme::light().tokens.row_zebra.0.starts_with("#000000"));
        assert!(Theme::midnight().tokens.row_zebra.0.starts_with("#ffffff"));
    }

    #[test]
    fn glass_tokens_follow_the_spec() {
        let (d, l) = (Theme::dark().tokens, Theme::sand().tokens);
        assert_eq!(
            [
                d.glass_sidebar_alpha,
                d.glass_chrome_alpha,
                d.glass_content_alpha,
                d.glass_elevated_alpha
            ],
            [68, 72, 90, 80]
        );
        assert_eq!(
            [
                l.glass_sidebar_alpha,
                l.glass_chrome_alpha,
                l.glass_content_alpha,
                l.glass_elevated_alpha
            ],
            [72, 76, 92, 84]
        );
        assert_eq!(d.glass_border_outer.0, "#ffffff1f");
        assert_eq!(l.glass_specular_top.0, "#ffffffbf");
    }

    #[test]
    fn alpha_is_written_as_two_hex_digits() {
        assert_eq!(alpha("#ffffff", 100).0, "#ffffffff");
        assert_eq!(alpha("#3B82F6", 0).0, "#3B82F600");
        assert_eq!(alpha("#000000", 50).0, "#00000080");
    }

    #[test]
    fn plugins_still_get_the_original_token_names() {
        let v = Theme::dark().tokens.plugin_view();
        for key in [
            "bg",
            "surface",
            "surface_hover",
            "border",
            "text",
            "text_muted",
            "accent",
            "accent_text",
            "danger",
            "folder",
            "selection",
        ] {
            assert!(v.get(key).is_some(), "{key}");
        }
    }

    #[test]
    fn toml_round_trip() {
        let t = Theme::dark();
        assert_eq!(Theme::from_toml(&t.to_toml()).unwrap(), t);
    }

    #[test]
    fn rejects_bad_colours_and_empty_ids() {
        let mut t = Theme::light();
        t.tokens.accent = Hex("blue".into());
        assert_eq!(t.validate(), Err(ThemeError::BadColor("accent")));
        let mut g = Theme::light();
        assert!(g.tokens.set("glass_tint", Hex("nope".into())));
        assert_eq!(g.validate(), Err(ThemeError::BadColor("glass_tint")));
        let mut t = Theme::light();
        t.id = " ".into();
        assert_eq!(t.validate(), Err(ThemeError::EmptyId));
        for bad in ["../settings", "a/b", "a\\b", ".", "bad\nid"] {
            let mut t = Theme::light();
            t.id = bad.into();
            assert_eq!(t.validate(), Err(ThemeError::InvalidId), "for {bad:?}");
        }
        assert!(matches!(
            Theme::from_toml("nope"),
            Err(ThemeError::Parse(_))
        ));
    }

    #[test]
    fn hex_accepts_rgb_and_rgba_only() {
        assert!(Hex("#aabbcc".into()).is_valid());
        assert!(Hex("#aabbccdd".into()).is_valid());
        assert!(!Hex("#abc".into()).is_valid());
        assert!(!Hex("aabbcc".into()).is_valid());
        assert!(!Hex("#gggggg".into()).is_valid());
    }
}
