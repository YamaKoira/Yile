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
}

#[derive(Clone, Debug)]
pub struct ClipFiles {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragOutcome {
    Cancelled,
    Copied,
    Moved,
    Linked,
}

#[cfg(windows)]
mod windows_impl;
#[cfg(windows)]
pub use windows_impl::*;

#[cfg(not(windows))]
mod generic;
#[cfg(not(windows))]
pub use generic::*;
