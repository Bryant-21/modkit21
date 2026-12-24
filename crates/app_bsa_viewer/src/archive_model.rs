use std::path::{Path, PathBuf};

pub const AUDIO_EXTS: [&str; 6] = ["wav", "xwm", "fuz", "ogg", "mp3", "flac"];
pub const TEXTURE_EXTS: [&str; 1] = ["dds"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub path: String,
    pub folder: String,
    pub name: String,
    pub ext: String,
}

pub fn build_file_entries(paths: &[String]) -> Vec<FileEntry> {
    let mut normalized: Vec<String> = paths.iter().map(|p| p.replace('\\', "/").to_lowercase()).collect();
    normalized.sort();
    normalized
        .into_iter()
        .map(|path| {
            let (folder, name) = path.rsplit_once('/').map_or((String::new(), path.clone()), |(f, n)| (f.into(), n.into()));
            let ext = name.rsplit_once('.').map_or(String::new(), |(_, e)| e.into());
            FileEntry { path, folder, name, ext }
        })
        .collect()
}

#[derive(Debug, Clone, Default)]
pub struct ArchiveDocument {
    /// The absolute path as opened; also the first half of every preview cache key.
    pub path: String,
    pub archive_name: String,
    pub format: String,
    pub version: Option<u32>,
    pub file_count: usize,
    pub backend: String,
    pub files: Vec<FileEntry>,
}

pub fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn suffix_lower(path: &str) -> String {
    Path::new(path).extension().and_then(|e| e.to_str()).map(str::to_lowercase).unwrap_or_default()
}

pub fn is_audio_member(path: &str) -> bool {
    AUDIO_EXTS.contains(&suffix_lower(path).as_str())
}

pub fn is_texture_member(path: &str) -> bool {
    TEXTURE_EXTS.contains(&suffix_lower(path).as_str())
}

pub fn archive_format_for_path(path: &str) -> &'static str {
    if suffix_lower(path) == "bsa" { "bsa" } else { "ba2" }
}

/// Absolute path, without following links.
pub fn normalize_archive_path(path: &str) -> String {
    let p = Path::new(path);
    std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()).to_string_lossy().into_owned()
}

/// Refuses empty, `..` and drive-qualified member paths (path-traversal guard).
pub fn safe_member_output_path(output_dir: &Path, member_path: &str) -> anyhow::Result<PathBuf> {
    let normalized = member_path.replace('\\', "/");
    let parts: Vec<&str> = normalized.trim_start_matches('/').split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    if parts.is_empty() || parts.iter().any(|p| *p == ".." || p.contains(':')) {
        anyhow::bail!("Unsafe archive member path: {member_path}");
    }
    let root = std::path::absolute(output_dir).unwrap_or_else(|_| output_dir.to_path_buf());
    Ok(parts.iter().fold(root, |acc, p| acc.join(p)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortColumn {
    Path,
    Folder,
    Type,
}

/// The Files panel's filtered list and search position. Indices point into `ArchiveDocument::files`.
#[derive(Debug, Clone, Default)]
pub struct FileFilter {
    pub search_text: String,
    /// Member path, `""` for none. Clicking a row sets it without moving `current_match`.
    pub selected: String,
    pub current_match: Option<usize>,
    /// `(column, descending)` from the table header; `None` keeps the path order.
    pub sort: Option<(SortColumn, bool)>,
    pub focus_requested: bool,
    filtered: Vec<usize>,
    valid: bool,
}

impl FileFilter {
    pub fn mark_dirty(&mut self) {
        self.valid = false;
    }

    pub fn filtered(&self) -> &[usize] {
        &self.filtered
    }

    pub fn search_active(&self) -> bool {
        !self.search_text.trim().is_empty()
    }

    pub fn set_sort(&mut self, sort: Option<(SortColumn, bool)>) {
        if self.sort != sort {
            self.sort = sort;
            self.mark_dirty();
        }
    }

    /// Recomputes when dirty. An unmatched selection jumps to the first row.
    pub fn ensure(&mut self, archive: Option<&ArchiveDocument>) {
        if self.valid {
            return;
        }
        self.valid = true;
        let Some(archive) = archive else {
            self.filtered.clear();
            self.current_match = None;
            return;
        };
        let query = self.search_text.trim().to_lowercase();
        self.filtered = (0..archive.files.len()).filter(|&i| archive.files[i].path.contains(&query)).collect();
        if let Some((column, descending)) = self.sort {
            let key = |i: &usize| {
                let e = &archive.files[*i];
                match column {
                    SortColumn::Path => (e.path.as_str(), ""),
                    SortColumn::Folder => (e.folder.as_str(), e.path.as_str()),
                    SortColumn::Type => (e.ext.as_str(), e.path.as_str()),
                }
            };
            self.filtered.sort_by(|a, b| key(a).cmp(&key(b)));
            if descending {
                self.filtered.reverse();
            }
        }
        match self.filtered.iter().position(|&i| archive.files[i].path == self.selected) {
            Some(pos) => self.current_match = Some(pos),
            None if self.filtered.is_empty() => {
                self.selected.clear();
                self.current_match = None;
            }
            None => {
                self.current_match = Some(0);
                self.selected = archive.files[self.filtered[0]].path.clone();
            }
        }
    }

    pub fn advance(&mut self, archive: Option<&ArchiveDocument>, delta: i64) {
        self.ensure(archive);
        let Some(archive) = archive else { return };
        let n = self.filtered.len();
        if n == 0 {
            return;
        }
        let next = self.current_match.map_or(0, |cur| (cur as i64 + delta).rem_euclid(n as i64) as usize);
        self.current_match = Some(next);
        self.selected = archive.files[self.filtered[next]].path.clone();
    }

    pub fn clear_search(&mut self) {
        if !self.search_text.is_empty() {
            self.search_text.clear();
            self.mark_dirty();
        }
    }
}
