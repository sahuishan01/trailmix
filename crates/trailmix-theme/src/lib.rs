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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub bg: Hex,
    pub surface: Hex,
    pub surface_hover: Hex,
    pub border: Hex,
    pub text: Hex,
    pub text_muted: Hex,
    pub accent: Hex,
    pub accent_text: Hex,
    pub danger: Hex,
    /// Folder icons.
    #[serde(default = "default_folder")]
    pub folder: Hex,
    /// Background of selected rows (may carry alpha).
    #[serde(default = "default_selection")]
    pub selection: Hex,
}

fn default_folder() -> Hex {
    h("#e0a82e")
}

fn default_selection() -> Hex {
    h("#6ea8fe38")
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
}

impl std::fmt::Display for ThemeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ThemeError::Parse(e) => write!(f, "theme parse error: {e}"),
            ThemeError::BadColor(t) => write!(f, "token `{t}` is not a #rrggbb[aa] colour"),
            ThemeError::EmptyId => write!(f, "theme id is empty"),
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
        let k = &self.tokens;
        for (name, v) in [
            ("bg", &k.bg),
            ("surface", &k.surface),
            ("surface_hover", &k.surface_hover),
            ("border", &k.border),
            ("text", &k.text),
            ("text_muted", &k.text_muted),
            ("accent", &k.accent),
            ("accent_text", &k.accent_text),
            ("danger", &k.danger),
            ("folder", &k.folder),
            ("selection", &k.selection),
        ] {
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
            tokens: Tokens {
                bg: h("#101216"),
                surface: h("#171a20"),
                surface_hover: h("#1f232b"),
                border: h("#272c36"),
                text: h("#e8eaee"),
                text_muted: h("#8b93a1"),
                accent: h("#7c9cff"),
                accent_text: h("#0a0f1f"),
                danger: h("#ff6b6b"),
                folder: h("#f2b84b"),
                selection: h("#7c9cff2e"),
            },
        }
    }

    pub fn light() -> Theme {
        Theme {
            id: "trailmix-light".into(),
            name: "Trailmix Light".into(),
            dark: false,
            tokens: Tokens {
                bg: h("#f4f5f7"),
                surface: h("#ffffff"),
                surface_hover: h("#eceef2"),
                border: h("#dcdfe5"),
                text: h("#16181d"),
                text_muted: h("#5f6776"),
                accent: h("#4f6df5"),
                accent_text: h("#ffffff"),
                danger: h("#d92d20"),
                folder: h("#e0a21b"),
                selection: h("#4f6df524"),
            },
        }
    }

    pub fn midnight() -> Theme {
        Theme {
            id: "trailmix-midnight".into(),
            name: "Midnight".into(),
            dark: true,
            tokens: Tokens {
                bg: h("#0b0d17"),
                surface: h("#12162a"),
                surface_hover: h("#1a2040"),
                border: h("#232a4d"),
                text: h("#e4e8ff"),
                text_muted: h("#8089b3"),
                accent: h("#8b7bff"),
                accent_text: h("#0d0b1f"),
                danger: h("#ff7a90"),
                folder: h("#ffb454"),
                selection: h("#8b7bff33"),
            },
        }
    }

    pub fn sand() -> Theme {
        Theme {
            id: "trailmix-sand".into(),
            name: "Sand".into(),
            dark: false,
            tokens: Tokens {
                bg: h("#f3efe7"),
                surface: h("#fbf8f2"),
                surface_hover: h("#ebe5d8"),
                border: h("#d9d1c0"),
                text: h("#2b2620"),
                text_muted: h("#7a6f5f"),
                accent: h("#c2570c"),
                accent_text: h("#ffffff"),
                danger: h("#b42318"),
                folder: h("#d99a1e"),
                selection: h("#c2570c24"),
            },
        }
    }

    /// Deep teal-indigo with a mint accent: made for the glass look (the washes behind the
    /// panels pick up the accent and read as northern lights).
    pub fn aurora_night() -> Theme {
        Theme {
            id: "trailmix-aurora-night".into(),
            name: "Aurora Night".into(),
            dark: true,
            tokens: Tokens {
                bg: h("#0a1118"),
                surface: h("#10202b"),
                surface_hover: h("#173043"),
                border: h("#24465c"),
                text: h("#e6f4f1"),
                text_muted: h("#86a8ad"),
                accent: h("#5eead4"),
                accent_text: h("#04201c"),
                danger: h("#ff7b8a"),
                folder: h("#f6c667"),
                selection: h("#5eead433"),
            },
        }
    }

    /// Pearl white with a teal accent: the light counterpart of Aurora Night.
    pub fn aurora_day() -> Theme {
        Theme {
            id: "trailmix-aurora-day".into(),
            name: "Aurora Day".into(),
            dark: false,
            tokens: Tokens {
                bg: h("#eef5f6"),
                surface: h("#fafdfd"),
                surface_hover: h("#e1eef0"),
                border: h("#c6dadd"),
                text: h("#12292e"),
                text_muted: h("#56747a"),
                accent: h("#0f9f8f"),
                accent_text: h("#ffffff"),
                danger: h("#c9302c"),
                folder: h("#d99a1e"),
                selection: h("#0f9f8f24"),
            },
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
        assert_eq!(all.len(), 4);
        let mut ids: Vec<_> = all.iter().map(|t| t.id.clone()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 4, "ids are unique");
    }

    #[test]
    fn old_theme_files_without_the_new_tokens_still_load() {
        let mut v: toml::Table = toml::from_str(&Theme::dark().to_toml()).unwrap();
        let tokens = v.get_mut("tokens").unwrap().as_table_mut().unwrap();
        tokens.remove("folder");
        tokens.remove("selection");
        let t = Theme::from_toml(&toml::to_string(&v).unwrap()).unwrap();
        assert!(t.tokens.folder.is_valid() && t.tokens.selection.is_valid());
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
        let mut t = Theme::light();
        t.id = " ".into();
        assert_eq!(t.validate(), Err(ThemeError::EmptyId));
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
