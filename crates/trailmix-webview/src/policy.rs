//! Pure, platform-independent security policy for the host-managed native WebView.
//!
//! Every URL and user-data directory path is validated here before touching any OS WebView API.

use std::path::{Component, Path, PathBuf};

/// Maximum URL length accepted by the WebView policy (bytes).
pub const MAX_URL_BYTES: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PolicyError {
    /// Only `https://` URLs are allowed by default.
    InvalidScheme(String),
    /// URL contains ASCII control characters.
    ControlChars,
    /// URL exceeds the maximum allowed byte length.
    TooLong,
    /// URL is missing a valid host.
    InvalidHost,
    /// Data directory path attempts to escape the plugin's sandbox directory.
    PathEscape,
}

impl std::fmt::Display for PolicyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PolicyError::InvalidScheme(s) => write!(f, "blocked URL scheme: {s}"),
            PolicyError::ControlChars => write!(f, "input contains control characters"),
            PolicyError::TooLong => write!(f, "input exceeds maximum allowed length"),
            PolicyError::InvalidHost => write!(f, "URL is missing a valid host"),
            PolicyError::PathEscape => write!(f, "user-data path escapes plugin directory"),
        }
    }
}

impl std::error::Error for PolicyError {}

/// Validates a URL before navigation or WebView creation.
///
/// Enforces:
/// - No ASCII control characters
/// - Max [`MAX_URL_BYTES`] bytes
/// - `https://` scheme only (blocks `http://`, `file://`, `javascript:`, `data:`, `blob:`, `about:`)
/// - Non-empty host
pub fn validate_url(raw: &str) -> Result<String, PolicyError> {
    let url = raw.trim();
    if url.len() > MAX_URL_BYTES {
        return Err(PolicyError::TooLong);
    }
    if url.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return Err(PolicyError::ControlChars);
    }
    if url.contains('\\') {
        return Err(PolicyError::InvalidHost);
    }
    let Some(rest) = url.strip_prefix("https://").or_else(|| {
        url.get(..8)
            .filter(|p| p.eq_ignore_ascii_case("https://"))
            .and_then(|_| url.get(8..))
    }) else {
        let scheme = url
            .split_once(':')
            .map(|(s, _)| s.to_ascii_lowercase())
            .unwrap_or_else(|| "<none>".to_string());
        return Err(PolicyError::InvalidScheme(scheme));
    };
    let authority = rest.split(['/', '\\', '?', '#']).next().unwrap_or("");
    if authority.contains('@') || authority.is_empty() || authority.starts_with(':') {
        return Err(PolicyError::InvalidHost);
    }
    Ok(format!("https://{rest}"))
}

/// Extracts the normalized origin (`https://host[:port]`) of an already-validated HTTPS URL.
pub fn origin_of(url: &str) -> Option<String> {
    let valid = validate_url(url).ok()?;
    let rest = valid.strip_prefix("https://")?;
    let authority = rest.split(['/', '\\', '?', '#']).next()?;
    Some(format!("https://{}", authority.to_ascii_lowercase()))
}

/// Resolves the sandboxed WebView user-data directory inside `plugin_dir`.
///
/// Rejects parent-directory traversal (`..`) so data is never written outside the plugin folder.
pub fn user_data_dir(plugin_dir: &Path) -> Result<PathBuf, PolicyError> {
    if plugin_dir
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(PolicyError::PathEscape);
    }
    Ok(plugin_dir.join("webview-data"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_valid_https_urls() {
        assert_eq!(
            validate_url("https://duckduckgo.com").unwrap(),
            "https://duckduckgo.com"
        );
        assert_eq!(
            validate_url("HTTPS://Example.COM/path?a=1#frag").unwrap(),
            "https://Example.COM/path?a=1#frag"
        );
    }

    #[test]
    fn blocks_disallowed_schemes_and_bad_urls() {
        for bad in [
            "http://example.com",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,<h1>x</h1>",
            "blob:https://example.com/123",
            "about:blank",
            "https://",
            "https:///path",
            "https://example.com/\nfoo",
            "https://example.com /foo",
            "https://evil.com\\@duckduckgo.com",
            "https://user:pass@duckduckgo.com",
        ] {
            assert!(validate_url(bad).is_err(), "expected block for {bad}");
        }
        let long = format!("https://example.com/{}", "a".repeat(MAX_URL_BYTES));
        assert_eq!(validate_url(&long), Err(PolicyError::TooLong));
    }

    #[test]
    fn user_data_dir_stays_inside_plugin_folder() {
        assert_eq!(
            user_data_dir(Path::new("/cfg/trailmix/plugins/web")).unwrap(),
            PathBuf::from("/cfg/trailmix/plugins/web/webview-data")
        );
        assert_eq!(
            user_data_dir(Path::new("/cfg/../escape")),
            Err(PolicyError::PathEscape)
        );
    }
}
