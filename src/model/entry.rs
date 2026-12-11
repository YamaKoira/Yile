use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Clone, Debug)]
pub struct FileEntry {
    pub name: String,
    /// What selection, the cursor and renaming go by: the name, except in search results, where it is the path
    /// relative to the searched folder (two results can share a name).
    pub id: String,
    /// Lower-cased name, used for ordering and filtering.
    pub key: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_link: bool,
    pub hidden: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// Lower-case extension without the dot. Empty for folders.
    pub ext: String,
    /// In a trash: where the item was deleted from (its full original path).
    pub origin: Option<String>,
    /// In search results: the folder it is in, relative to the searched folder ("" = the searched folder itself).
    pub folder: Option<String>,
}

impl FileEntry {
    pub fn from_dir_entry(de: &fs::DirEntry) -> Option<Self> {
        let path = de.path();
        let name = de.file_name().to_string_lossy().into_owned();
        let Ok(mut md) = de.metadata() else {
            // Locked or half-written files (antivirus, downloads, cloud placeholders) can refuse metadata for a
            // moment. Still list them rather than silently dropping them.
            let is_dir = de.file_type().map(|t| t.is_dir()).unwrap_or(false);
            return Some(Self {
                key: name.to_lowercase(),
                ext: if is_dir { String::new() } else { ext_of(&name) },
                hidden: name.starts_with('.'),
                id: name.clone(),
                name,
                path,
                is_dir,
                is_link: false,
                size: 0,
                modified: None,
                origin: None,
                folder: None,
            });
        };
        let mut is_link = false;
        if md.file_type().is_symlink() {
            is_link = true;
            if let Ok(target) = fs::metadata(&path) {
                md = target;
            }
        }
        let hidden = is_hidden(&name, &md);
        let is_dir = md.is_dir();
        Some(Self {
            key: name.to_lowercase(),
            ext: if is_dir { String::new() } else { ext_of(&name) },
            id: name.clone(),
            name,
            path,
            is_dir,
            is_link,
            hidden,
            size: if is_dir { 0 } else { md.len() },
            modified: md.modified().ok(),
            origin: None,
            folder: None,
        })
    }

    /// Builds an entry without touching the disk (tests).
    #[allow(dead_code)]
    pub fn synthetic(name: &str, is_dir: bool, size: u64, modified: Option<SystemTime>) -> Self {
        Self {
            name: name.to_owned(),
            id: name.to_owned(),
            key: name.to_lowercase(),
            path: PathBuf::from(name),
            is_dir,
            is_link: false,
            hidden: name.starts_with('.'),
            size,
            modified,
            ext: if is_dir { String::new() } else { ext_of(name) },
            origin: None,
            folder: None,
        }
    }

    /// Turns an entry found `rel_folder` below the searched folder into a search result.
    pub fn into_result(mut self, rel_folder: &str) -> Self {
        self.id = if rel_folder.is_empty() { self.name.clone() } else { format!("{rel_folder}{}{}", std::path::MAIN_SEPARATOR, self.name) };
        self.folder = Some(rel_folder.to_owned());
        self
    }
}

pub fn ext_of(name: &str) -> String {
    Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

#[cfg(windows)]
fn is_hidden(_name: &str, md: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    const SYSTEM: u32 = 0x4;
    md.file_attributes() & (HIDDEN | SYSTEM) != 0
}

#[cfg(not(windows))]
fn is_hidden(name: &str, _md: &fs::Metadata) -> bool {
    name.starts_with('.')
}
