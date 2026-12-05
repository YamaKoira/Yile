# Yile 0.0.1

A small, local-first Windows file manager prototype built with Rust and egui.

## Requirements

- Rust toolchain (stable), including Cargo
- Windows 10/11 recommended
- First build requires Cargo to fetch crates from crates.io; the application itself does not make network requests

## Build

- Run `build-dev.bat` for a debug build
- Run `make-release.bat` for an optimized release build
- Or run `cargo run`

## Included in 0.0.1

- Dark desktop window
- Directory enumeration on a background thread (one directory at a time; no recursive walk)
- Drive shortcuts and clickable breadcrumb navigation
- Click unused breadcrumb-bar space to edit the path; Enter navigates, Escape exits edit mode
- Basic file/directory list, double-click open, and right-click menu with Open, containing folder, and Copy path
- Bookmarks stored in the user's local application config directory
- No tabs

## Current limitations

- The right-click menu is an egui menu, not yet the Windows Shell's native `IContextMenu`. Native shell integration is planned for a follow-up; this prototype does not pretend otherwise.
- The tree-view navigation widget is not included in this first package; drive shortcuts, breadcrumbs, and file listing provide navigation.
- View preferences, grouping, thumbnail support, and custom action configuration are not implemented yet.
- Directory list is refreshed when navigating; there is no live filesystem watcher yet.

## Architecture

Filesystem enumeration is kept separate from UI code. The app asks a worker thread to enumerate the active directory and receives its result over a standard-library channel. UI state and filesystem work are distinct modules.
