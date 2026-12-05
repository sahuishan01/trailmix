//! Broad file categories from the name, used for icons, grouping and sorting by type.
//! Only the extension is looked at; file contents are never read.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Category {
    Folder,
    Image,
    Video,
    Audio,
    Document,
    Sheet,
    Archive,
    Code,
    Other,
}

impl Category {
    /// Plural, for group headings.
    pub fn plural(self) -> &'static str {
        match self {
            Category::Folder => "Folders",
            Category::Image => "Images",
            Category::Video => "Videos",
            Category::Audio => "Audio",
            Category::Document => "Documents",
            Category::Sheet => "Spreadsheets",
            Category::Archive => "Archives",
            Category::Code => "Code",
            Category::Other => "Other files",
        }
    }
}

pub fn category_of_name(name: &str) -> Category {
    let ext = match name.rsplit_once('.') {
        Some((stem, e)) if !stem.is_empty() => e.to_ascii_lowercase(),
        _ => return Category::Other,
    };
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "ico" | "tif" | "tiff"
        | "heic" | "avif" | "raw" => Category::Image,
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "wmv" | "flv" | "m4v" | "mpg" | "mpeg" => {
            Category::Video
        }
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "aac" | "opus" | "wma" | "aiff" => Category::Audio,
        "pdf" | "doc" | "docx" | "odt" | "rtf" | "txt" | "md" | "markdown" | "ppt" | "pptx"
        | "odp" | "epub" | "tex" => Category::Document,
        "xls" | "xlsx" | "ods" | "csv" | "tsv" => Category::Sheet,
        "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "7z" | "rar" | "zst" | "iso" | "dmg"
        | "jar" => Category::Archive,
        "rs" | "c" | "h" | "cpp" | "hpp" | "cc" | "cs" | "go" | "py" | "js" | "mjs" | "ts"
        | "tsx" | "jsx" | "java" | "kt" | "swift" | "rb" | "php" | "sh" | "bat" | "ps1" | "lua"
        | "zig" | "html" | "css" | "json" | "toml" | "yaml" | "yml" | "xml" | "sql" | "wasm"
        | "wat" => Category::Code,
        _ => Category::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_map_to_categories_ignoring_case() {
        assert_eq!(category_of_name("Photo.JPG"), Category::Image);
        assert_eq!(category_of_name("a.tar.gz"), Category::Archive);
        assert_eq!(category_of_name("main.rs"), Category::Code);
        assert_eq!(category_of_name("budget.xlsx"), Category::Sheet);
        assert_eq!(category_of_name("notes.txt"), Category::Document);
    }

    #[test]
    fn dotfiles_and_unknown_extensions_are_other() {
        assert_eq!(
            category_of_name(".png"),
            Category::Other,
            "a dotfile has no extension"
        );
        assert_eq!(category_of_name("README"), Category::Other);
        assert_eq!(category_of_name("weird.zzz"), Category::Other);
    }
}
