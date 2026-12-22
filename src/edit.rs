//! "Edit" on text and script files: opens them in a text editor instead of running them
//! (a .bat double-clicked runs; Edit is how to change it).

use std::path::{Path, PathBuf};

/// Text, script and config files that get "Edit".
pub const TEXT_EXTENSIONS: &[&str] = &[
    // Scripts
    "bat", "cmd", "ps1", "psm1", "psd1", "vbs", "ahk", "sh", "bash", "zsh", "fish", "py", "lua", "js", "ts",
    // Text and notes
    "txt", "md", "markdown", "log", "nfo", "rst",
    // Settings and data
    "ini", "cfg", "conf", "config", "inf", "reg", "json", "jsonc", "toml", "yaml", "yml", "xml", "csv", "tsv", "ron", "env",
    "desktop", "service",
    // Code and markup
    "rs", "c", "h", "cpp", "hpp", "cs", "java", "go", "html", "htm", "css", "svg",
    // Subtitles
    "srt", "ass", "ssa", "vtt",
];

/// Scripts: double-clicking runs them, even with "Double-click opens text files in the editor".
const SCRIPT_EXTENSIONS: &[&str] = &["bat", "cmd", "ps1", "psm1", "psd1", "vbs", "ahk", "sh", "bash", "zsh", "fish", "py", "lua", "js", "ts", "reg", "desktop"];

/// A text file that isn't a script (for Settings > "Double-click opens text files in the editor").
pub fn is_plain_text(path: &Path) -> bool {
    is_text(path)
        && !path.extension().and_then(|e| e.to_str()).is_some_and(|e| SCRIPT_EXTENSIONS.iter().any(|t| t.eq_ignore_ascii_case(e)))
}

pub fn is_text(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| TEXT_EXTENSIONS.iter().any(|t| t.eq_ignore_ascii_case(e)))
}

/// Settings > Programs > Text editor (blank: Notepad on Windows; on Linux $VISUAL, else the default app).
pub fn editor(setting: &str) -> PathBuf {
    let setting = setting.trim().trim_matches('"');
    if !setting.is_empty() {
        return PathBuf::from(setting);
    }
    if cfg!(windows) {
        return PathBuf::from("notepad.exe");
    }
    match std::env::var_os("VISUAL") {
        Some(visual) if !visual.is_empty() => PathBuf::from(visual),
        _ => PathBuf::from("xdg-open"),
    }
}

/// Open each file in the editor (one start per file: Notepad takes one at a time).
pub fn open(setting: &str, paths: &[PathBuf]) -> Result<(), String> {
    let exe = editor(setting);
    for path in paths.iter().take(20) {
        let mut child = std::process::Command::new(&exe)
            .arg(path)
            .spawn()
            .map_err(|e| format!("Couldn't start the text editor ({}): {e}. Set one in Settings > Programs.", exe.display()))?;
        // Reap it when it closes, so nothing is left behind.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
    Ok(())
}
