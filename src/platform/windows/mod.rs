use std::path::Path;

/// Opens a path using the Windows shell's default action.
#[cfg(target_os = "windows")]
pub fn shell_open(path: &Path) -> std::io::Result<()> {
    std::process::Command::new("explorer.exe").arg(path).spawn().map(|_| ())
}

#[cfg(not(target_os = "windows"))]
pub fn shell_open(path: &Path) -> std::io::Result<()> {
    std::process::Command::new("xdg-open").arg(path).spawn().map(|_| ())
}
