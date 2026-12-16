//! Everything that talks to the operating system lives behind this module. Windows gets the real thing
//! (Shell file operations, native menus, OLE drag-and-drop...); other platforms get small fallbacks so the
//! project still builds and its logic can be tested anywhere.

use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct DriveInfo {
    pub path: PathBuf,
    pub label: String,
    pub total: u64,
    pub free: u64,
    pub removable: bool,
    /// Linux: the device ("/dev/sdb1"), to mount or unmount it. Empty on Windows.
    pub device: String,
    /// False: a Linux drive that isn't mounted (shown under "Not mounted"; `path` is empty).
    pub mounted: bool,
}

#[derive(Clone, Debug)]
pub struct ClipFiles {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))] // Copied/Moved/Linked come from Windows drags
pub enum DragOutcome {
    Cancelled,
    Copied,
    Moved,
    Linked,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OpenWithApp {
    pub name: String,
    pub id: String,
}

/// Files being dragged into Yile from another application.
#[derive(Clone, Debug)]
pub struct ExtDragInfo {
    pub paths: Vec<PathBuf>,
    /// Pointer position in client pixels (divide by pixels-per-point for egui).
    pub client_px: (f32, f32),
    pub ctrl: bool,
    pub shift: bool,
    /// The drag carries a web link instead of files.
    pub is_url: bool,
    /// The files were copied into a private staging folder because the source (7-Zip, browsers...) only makes them
    /// available during the drop; moving them out of there is the actual copy.
    pub staged: bool,
    /// A dropped link: the page it was dragged from (the browser's "HTML Format" says), sent as the referrer.
    pub referer: Option<String>,
}

#[derive(Clone, Debug)]
pub enum ExtEvent {
    Hover(ExtDragInfo),
    Dropped(ExtDragInfo),
    DroppedUrl(ExtDragInfo, String),
    Left,
}

#[cfg(windows)]
mod windows_impl;
#[cfg(windows)]
pub use windows_impl::*;

#[cfg(not(windows))]
mod generic;
#[cfg(not(windows))]
mod linux;
#[cfg(not(windows))]
pub use generic::*;
