use std::path::{Component, Path};

pub fn path_parts(path: &Path) -> Vec<(String, std::path::PathBuf)> {
    let mut parts = Vec::new();
    let mut accumulated = std::path::PathBuf::new();
    for component in path.components() {
        accumulated.push(component.as_os_str());
        let label = match component {
            Component::Prefix(prefix) => prefix.as_os_str().to_string_lossy().into_owned(),
            Component::RootDir => "\\".to_owned(),
            Component::Normal(name) => name.to_string_lossy().into_owned(),
            Component::CurDir => ".".to_owned(),
            Component::ParentDir => "..".to_owned(),
        };
        parts.push((label, accumulated.clone()));
    }
    parts
}
