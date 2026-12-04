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
                bg: h("#14161a"),
                surface: h("#1c1f25"),
                surface_hover: h("#252932"),
                border: h("#2d323c"),
                text: h("#e6e8ec"),
                text_muted: h("#8d94a3"),
                accent: h("#6ea8fe"),
                accent_text: h("#0b1220"),
                danger: h("#ff6b6b"),
            },
        }
    }

    pub fn light() -> Theme {
        Theme {
            id: "trailmix-light".into(),
            name: "Trailmix Light".into(),
            dark: false,
            tokens: Tokens {
                bg: h("#f6f7f9"),
                surface: h("#ffffff"),
                surface_hover: h("#eceef2"),
                border: h("#d8dce3"),
                text: h("#1b1e24"),
                text_muted: h("#667085"),
                accent: h("#2563eb"),
                accent_text: h("#ffffff"),
                danger: h("#d92d20"),
            },
        }
    }

    pub fn builtin() -> Vec<Theme> {
        vec![Theme::dark(), Theme::light()]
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
        assert_eq!(all.len(), 2);
        assert_ne!(all[0].id, all[1].id);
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
