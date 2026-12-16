use std::path::{Component, Path, PathBuf, Prefix};

#[derive(Clone, Debug, PartialEq)]
pub struct Crumb {
    pub label: String,
    pub path: PathBuf,
}

/// Splits a path into clickable segments. On Windows the drive and its root form one segment ("C:").
pub fn crumbs(path: &Path) -> Vec<Crumb> {
    if crate::trash::is_all(path) {
        return vec![Crumb { label: "Trash".into(), path: path.to_path_buf() }];
    }
    let mut out = Vec::new();
    let mut acc = PathBuf::new();
    let mut prefix_label: Option<String> = None;
    for c in path.components() {
        match c {
            Component::Prefix(p) => {
                acc.push(c.as_os_str());
                prefix_label = Some(match p.kind() {
                    Prefix::Disk(d) | Prefix::VerbatimDisk(d) => format!("{}:", d as char),
                    _ => p.as_os_str().to_string_lossy().into_owned(),
                });
            }
            Component::RootDir => {
                acc.push(c.as_os_str());
                out.push(Crumb { label: prefix_label.take().unwrap_or_else(|| "/".into()), path: acc.clone() });
            }
            Component::Normal(n) => {
                acc.push(n);
                out.push(Crumb { label: n.to_string_lossy().into_owned(), path: acc.clone() });
            }
            Component::CurDir | Component::ParentDir => {}
        }
    }
    if let Some(label) = prefix_label {
        out.push(Crumb { label, path: acc });
    }
    out
}

/// Identifies the volume a path lives on ("c:" on Windows, "/" elsewhere); used to pick move vs copy for drops.
pub fn drive_key(path: &Path) -> String {
    match path.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => format!("{}:", (d as char).to_ascii_lowercase()),
            _ => p.as_os_str().to_string_lossy().to_lowercase(),
        },
        // Linux: the mount point, so a drop onto another drive copies (like between Windows drives).
        _ => crate::ycore::mount_point(path).map(|m| m.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))]
    #[test]
    fn unix_crumbs() {
        let c = crumbs(Path::new("/home/yama/docs"));
        let labels: Vec<_> = c.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["/", "home", "yama", "docs"]);
        assert_eq!(c[2].path, PathBuf::from("/home/yama"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_crumbs() {
        let c = crumbs(Path::new(r"C:\Users\Yama"));
        let labels: Vec<_> = c.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["C:", "Users", "Yama"]);
        assert_eq!(c[0].path, PathBuf::from(r"C:\"));
    }
}
