# Yile

A fast, **local-only** file manager for Windows, written in Rust with egui. No network drives, no network
connections, no telemetry. Inspired by Dolphin and Thunar, built around what Explorer lacks: tabs that
come back after a restart, grouping, split view and a keyboard-first workflow.

## Features (0.1.0)

- **Tabs** with full session restore (tabs, folders, view settings, window size and position). Middle-click closes, Ctrl+Shift+T reopens.
- **Split view** (F3), per tab. Drag between panes, or Copy/Move to other pane from the menu.
- **Views**: Details (resizable, sortable columns), List, Icons (Ctrl+scroll to zoom).
- **Grouping** by name, type, size or date, with collapsible headers; natural sorting (file2 before file10).
- **Fast**: scanning runs on a worker thread, lists are virtualised, folders refresh themselves (file watching).
- **Selection**: mouse, Shift/Ctrl, rubber band, keyboard, type-to-select, filter box (`*.png` globs work).
- **Real Windows behaviour**: copy/move/delete go through the Shell (progress dialog, conflict prompts, Recycle Bin),
  Explorer's own context menu under "More options…" (Shift+F10), Properties, Open with, drag files out to other apps,
  Cut/Copy/Paste with the real clipboard.
- **Breadcrumb path bar** with sub-folder drop-downs; click empty space (or Ctrl+L) to type a path.
- Sidebar: places, bookmarks (drop a folder to add one), local drives with free-space bars.

## Keys

| | |
|---|---|
| Ctrl+T / Ctrl+W / Ctrl+Shift+T | new / close / reopen tab |
| Ctrl+Tab, Alt+1..9 | switch tab |
| F3, F6 | split view, switch pane |
| Alt+Left/Right/Up, Backspace | back, forward, up |
| Ctrl+L, F4 | edit path |
| Ctrl+F | filter |
| F2, F5 | rename, refresh |
| Del / Shift+Del | Recycle Bin / delete permanently |
| Ctrl+C / X / V | copy / cut / paste |
| Ctrl+Shift+N | new folder |
| Ctrl+Shift+C | copy path |
| Ctrl+H | hidden files |
| Ctrl+1/2/3 | Details / List / Icons |
| Enter, Ctrl+Enter, Alt+Enter | open, open in new tab, properties |

## Building

    build-dev.bat        :: debug build
    make-release.bat     :: release build (target\release\yile.exe)

Settings, session, bookmarks and `crash.log` (if it ever panics) live in `%APPDATA%\Yama\Yile\config`.
Network paths (`\\server\share`, mapped network drives) are refused on purpose.

## Not done yet

Thumbnails, folder tree panel, batch rename, undo, search across folders, installer/file association.
