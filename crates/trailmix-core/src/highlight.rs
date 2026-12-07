//! A small syntax highlighter for the preview pane: comments, strings, numbers and keywords for
//! the common languages. It scans once, never backtracks, and works on bytes, so a huge or
//! hostile file costs time proportional to its length and nothing more.

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Comment,
    Str,
    Number,
    Keyword,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
}

struct Lang {
    line_comment: &'static [&'static str],
    block_comment: Option<(&'static str, &'static str)>,
    keywords: &'static [&'static str],
}

const RUST: Lang = Lang {
    line_comment: &["//"],
    block_comment: Some(("/*", "*/")),
    keywords: &[
        "fn", "let", "mut", "pub", "struct", "enum", "impl", "trait", "use", "mod", "match", "if",
        "else", "for", "while", "loop", "return", "self", "Self", "const", "static", "as", "in",
        "where", "move", "async", "await", "true", "false", "type", "ref", "break", "continue",
        "unsafe", "dyn", "crate", "super",
    ],
};
const C_LIKE: Lang = Lang {
    line_comment: &["//"],
    block_comment: Some(("/*", "*/")),
    keywords: &[
        "if",
        "else",
        "for",
        "while",
        "do",
        "return",
        "switch",
        "case",
        "break",
        "continue",
        "class",
        "struct",
        "enum",
        "new",
        "this",
        "public",
        "private",
        "protected",
        "static",
        "const",
        "let",
        "var",
        "function",
        "import",
        "export",
        "from",
        "default",
        "try",
        "catch",
        "finally",
        "throw",
        "typeof",
        "void",
        "int",
        "char",
        "bool",
        "true",
        "false",
        "null",
        "undefined",
        "async",
        "await",
        "interface",
        "type",
        "extends",
        "implements",
        "package",
        "using",
        "namespace",
        "func",
        "go",
        "defer",
        "range",
        "fn",
        "in",
        "of",
    ],
};
const PYTHON: Lang = Lang {
    line_comment: &["#"],
    block_comment: None,
    keywords: &[
        "def", "class", "if", "elif", "else", "for", "while", "return", "import", "from", "as",
        "with", "try", "except", "finally", "raise", "lambda", "pass", "break", "continue", "in",
        "is", "not", "and", "or", "None", "True", "False", "self", "yield", "async", "await",
        "global", "del", "assert",
    ],
};
const SHELL: Lang = Lang {
    line_comment: &["#"],
    block_comment: None,
    keywords: &[
        "if", "then", "else", "elif", "fi", "for", "while", "do", "done", "case", "esac",
        "function", "return", "in", "export", "local", "echo", "exit",
    ],
};
const CONFIG: Lang = Lang {
    line_comment: &["#", ";"],
    block_comment: None,
    keywords: &["true", "false", "null"],
};
const JSON: Lang = Lang {
    line_comment: &[],
    block_comment: None,
    keywords: &["true", "false", "null"],
};
const SQL: Lang = Lang {
    line_comment: &["--"],
    block_comment: Some(("/*", "*/")),
    keywords: &[
        "select", "from", "where", "insert", "into", "values", "update", "set", "delete", "create",
        "table", "drop", "alter", "join", "left", "right", "inner", "on", "and", "or", "not",
        "null", "group", "by", "order", "limit", "as", "distinct", "having", "SELECT", "FROM",
        "WHERE", "INSERT", "INTO", "VALUES", "UPDATE", "SET", "DELETE", "CREATE", "TABLE", "DROP",
        "ALTER", "JOIN", "LEFT", "RIGHT", "INNER", "ON", "AND", "OR", "NOT", "NULL", "GROUP", "BY",
        "ORDER", "LIMIT", "AS", "DISTINCT", "HAVING",
    ],
};
const MARKUP: Lang = Lang {
    line_comment: &[],
    block_comment: Some(("<!--", "-->")),
    keywords: &[],
};

fn lang_of(path: &Path) -> Option<&'static Lang> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "rs" => &RUST,
        "c" | "h" | "cc" | "cpp" | "hpp" | "cs" | "java" | "js" | "mjs" | "ts" | "tsx" | "jsx"
        | "go" | "kt" | "swift" | "php" | "scala" | "dart" => &C_LIKE,
        "py" | "rb" | "pyw" => &PYTHON,
        "sh" | "bash" | "zsh" | "fish" | "ps1" => &SHELL,
        "toml" | "ini" | "cfg" | "conf" | "yaml" | "yml" | "env" | "properties" => &CONFIG,
        "json" | "jsonc" => &JSON,
        "sql" => &SQL,
        "html" | "htm" | "xml" | "svg" | "xaml" => &MARKUP,
        _ => return None,
    })
}

/// Whether `highlight` knows this file's language.
pub fn supported(path: &Path) -> bool {
    lang_of(path).is_some()
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// The coloured parts of `src`, in order and not overlapping. Everything else is plain.
pub fn highlight(path: &Path, src: &str) -> Vec<Token> {
    let Some(lang) = lang_of(path) else {
        return Vec::new();
    };
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let rest = &src[i..];
        if let Some((open, close)) = lang.block_comment
            && rest.starts_with(open)
        {
            let end = rest[open.len()..]
                .find(close)
                .map_or(b.len(), |p| i + open.len() + p + close.len());
            out.push(Token {
                start: i,
                end,
                kind: Kind::Comment,
            });
            i = end;
        } else if lang.line_comment.iter().any(|c| rest.starts_with(c)) {
            let end = rest.find('\n').map_or(b.len(), |p| i + p);
            out.push(Token {
                start: i,
                end,
                kind: Kind::Comment,
            });
            i = end;
        } else if matches!(b[i], b'"' | b'\'' | b'`') {
            let q = b[i];
            let mut j = i + 1;
            while j < b.len() && b[j] != q && b[j] != b'\n' {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            // An apostrophe with no closing quote on its line is not a string (Rust lifetimes).
            // In Rust a single quote starts a character (`'x'`, `'\n'`) or a lifetime (`'a`).
            let rust_lifetime = std::ptr::eq(lang, &RUST) && q == b'\'' && j - i > 4;
            if j < b.len() && b[j] == q && !rust_lifetime {
                out.push(Token {
                    start: i,
                    end: j + 1,
                    kind: Kind::Str,
                });
                i = j + 1;
            } else {
                i += 1;
            }
        } else if b[i].is_ascii_digit() && (i == 0 || !is_word(b[i - 1])) {
            let mut j = i;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'.' || b[j] == b'_') {
                j += 1;
            }
            out.push(Token {
                start: i,
                end: j,
                kind: Kind::Number,
            });
            i = j;
        } else if is_word(b[i]) && !b[i].is_ascii_digit() {
            let mut j = i;
            while j < b.len() && is_word(b[j]) {
                j += 1;
            }
            if lang.keywords.contains(&&src[i..j]) {
                out.push(Token {
                    start: i,
                    end: j,
                    kind: Kind::Keyword,
                });
            }
            i = j;
        } else {
            // Step over a whole character so slices stay on boundaries.
            i += src[i..].chars().next().map_or(1, char::len_utf8);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(file: &str, src: &str) -> Vec<(String, Kind)> {
        highlight(Path::new(file), src)
            .into_iter()
            .map(|t| (src[t.start..t.end].to_string(), t.kind))
            .collect()
    }

    #[test]
    fn rust_comments_strings_numbers_and_keywords() {
        let got = kinds("a.rs", "fn main() { let x = 42; // hi\n let s = \"a b\"; }");
        assert!(got.contains(&("fn".into(), Kind::Keyword)));
        assert!(got.contains(&("42".into(), Kind::Number)));
        assert!(got.contains(&("// hi".into(), Kind::Comment)));
        assert!(got.contains(&("\"a b\"".into(), Kind::Str)));
        assert!(!got.iter().any(|(t, _)| t == "main"));
    }

    #[test]
    fn a_lone_apostrophe_is_not_a_string_and_unknown_files_are_plain() {
        let got = kinds("a.rs", "fn f<'a>(x: &'a str) {}");
        assert!(!got.iter().any(|(_, k)| *k == Kind::Str));
        assert!(highlight(Path::new("notes.txt"), "fn x").is_empty());
        assert!(!supported(Path::new("notes.txt")) && supported(Path::new("x.py")));
    }

    #[test]
    fn unterminated_block_comments_and_unicode_do_not_panic() {
        let src = "/* open é ✓ \n more";
        let got = kinds("a.js", src);
        assert_eq!(got.len(), 1);
        let _ = highlight(Path::new("a.py"), "é = 'ü' # ✓");
    }
}
