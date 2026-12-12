# Yile

A fast, **local-only** file manager for Windows, written in Rust with egui. No network drives, no network
connections, no telemetry. Inspired by Dolphin and Thunar, built around what Explorer lacks: tabs that
come back after a restart, grouping, split view and a keyboard-first workflow.

## Features (0.5.1)

- **Tabs** with full session restore (tabs, folders, view settings, window size and position). Middle-click closes, Ctrl+Shift+T reopens.
- **Split view** (F3), per tab. Drag between panes, or Copy/Move to other pane from the menu.
- **Views**: Details (resizable, sortable columns), List, Icons (Ctrl+scroll to zoom).
- **Grouping** by name, type, size or date, with collapsible headers; natural sorting (file2 before file10).
- **Fast**: scanning runs on a worker thread, lists are virtualised, folders refresh themselves (file watching).
- **Selection**: mouse, Shift/Ctrl, rubber band, keyboard, type-to-select, filter box (`*.png` globs work; the button next to it searches every subfolder too, results stream in with a Folder column).
- **Real Windows behaviour**: copy/move/delete go through the Shell (progress dialog, conflict prompts, Recycle Bin),
  Explorer's own context menu under "More options…" (Shift+F10), Properties, Open with, drag files out to other apps,
  Cut/Copy/Paste with the real clipboard.
- **Breadcrumb path bar** with sub-folder drop-downs; click empty space (or Ctrl+L) to type a path.
- **Sidebar you can shape**: collapsible groups, your own groups, separators, drag to reorder entries, groups and drives, drop a folder on a group to add it, nested sub-groups, bookmarks for files (e.g. a start.bat), remove anything except the Drives group (Settings can restore the defaults).
- **Thumbnails** in Icons view (jpg, png, webp, gif, bmp, ico, exe icons; videos if ffmpeg is next to yile.exe or on PATH), generated in the background and cached in `.yuva\thumbs` at the root of each drive (the system drive uses a local cache).
- **Edit**: right-click text and script files (.bat, .cmd, .ps1, .txt, .ini, .json…) > "Edit" opens them in a text editor instead of running them (Settings > Text editor; blank = Notepad).
- **Play in Yuva**: right-click sound files, or folders with songs somewhere inside, > "Play in Yuva" or "Add to queue" sends them to [Yuva](https://github.com/YamaKoira/Yuva)'s music player (Settings > Yuva says where yuva.exe is; blank finds `C:\Program Files\Yuva`).
- **Folder icons**: right-click folder(s) > Folder icon… picks a picture (png, jpg, ico, gif, webp, bmp) for the normal look and, optionally, for "has loose files". Kept inside the folder (hidden `.yuva`) or in the drive's icon index; shown in every view and the sidebar.
- **Views**: Details, List (files flow side by side in uniform columns), Icons (cells stretch to fill the row). Sizes (Ctrl+scroll) are the same in every folder; spacing is Small/Medium/Large; optional small thumbnails in Details/List. Per-folder view memory, and a global default view for folders you haven't set.
- **Drag and drop**: Shift = move, Ctrl = copy, same drive = move (or ask in a menu, see Settings). Files dragged in from other apps can be dropped onto a specific folder, and bookmarks accept files too.
- **Open with** from the apps Windows has registered, **7-Zip** actions when 7-Zip is installed, **Templates**: put files in a `Templates` folder next to yile.exe and they show up under New.
- **Rename several at once**: F2 with several selected renames in place and they all follow, numbered ("name (1).ext", "name (2).ext"...). **Shift+F2** opens the rename window: remove first/last characters, remove/add prefix and suffix, find & replace (optional regular expression), case, numbering, with a live old -> new list; clashes are marked before anything happens.
- **Ctrl+Z** undoes renames (a whole batch at once), new items, copies, moves and Recycle Bin deletions; **Ctrl+Y** (or Ctrl+Shift+Z) redoes renames, moves and deletions.
- **`yile --tab <path>`** opens the path in a new tab of the Yile that's already open (a file selected in its folder), or a new window when none is. [Reynard](https://github.com/YamaKoira/Reynard) and Niffler use it for their Folder button. Mouse back/forward buttons work.
- **Own trash** with a movable sidebar Trash entry; **List view** flows top-to-bottom in columns (scrolls sideways, column width follows the longest name, capped by Label length); end/middle name cutting; Minimal spacing puts names on the thumbnail; Icons tiles take the folder's shape (wide for screenshots, tall for portraits) in every spacing.
- **Open in new window** (folders, folder background, sidebar) and **Move tab to new window**; Yile's own **Properties** window (size and contents counted in the background, attributes, drive capacity); dialogs open as separate windows; progress bar with Cancel for shredding.
- Links dragged from a browser download the file (Windows' curl.exe), Ctrl keeps a `.url` shortcut; files dragged from 7-Zip and similar land correctly; renaming a folder onto an existing one merges them.
- Group by **Media type** (images, videos, documents...).

## Keys

| | |
|---|---|
| Ctrl+T / Ctrl+W / Ctrl+Shift+T | new / close / reopen tab |
| Ctrl+Tab, Alt+1..9 | switch tab |
| F3, F6 | split view, switch pane |
| Alt+Left/Right/Up, Backspace | back, forward, up |
| Ctrl+L, F4 | edit path |
| Ctrl+F | filter |
| F2, Shift+F2, F5 | rename (several: all follow, numbered), rename window, refresh |
| Del / Shift+Del | trash / delete permanently |
| Ctrl+Shift+Del | shred (overwrite 3x, then delete; files, folders, multi-select) |
| Ctrl+C / X / V | copy / cut / paste |
| Ctrl+Shift+N | new folder |
| Ctrl+Shift+C | copy path |
| Ctrl+H | hidden files |
| Ctrl+1/2/3 | Details / List / Icons |
| Ctrl+Z | undo |
| Ctrl+scroll | zoom |
| Enter, Ctrl+Enter, Alt+Enter | open, open in new tab, properties |

## Building and installing

    scripts\build-dev.bat        :: debug build
    scripts\make-release.bat     :: release build, then assembles the release\ folder

`release\install.bat` copies Yile to `%ProgramFiles%\Yile`, adds a Start Menu shortcut and an "Open in Yile" entry
to the folder/drive right-click menu, and offers to make Yile the default file manager. That last step
(`make-default.bat`) points the "open" action of folders and drives at Yile, so programs that open a folder
(browsers' "show in folder", "Open containing folder"...) use it. It backs up what it replaces and
`restore-default.bat` / `uninstall.bat` put it back. Win+E and the taskbar still launch Explorer; Windows doesn't
allow replacing those cleanly.

Yile also accepts a path on the command line (`yile.exe D:\Photos`, or a file path to open its folder with the file selected).

Settings, session, bookmarks and `crash.log` (if it ever panics) live in `%APPDATA%\Yama\Yile\config`.
Network paths (`\\server\share`, mapped network drives) are refused on purpose.

**Templates**: files in `Templates` next to yile.exe, or in `%APPDATA%\Yama\Yile\config\Templates`, appear under New.
**Trash**: Delete moves items into `<drive>\.yuva\trash` (the system drive uses a folder in your local app data);
undo and Restore bring them back to their exact original place. Turn it off in Settings to use the Recycle Bin.

## Not done yet

Folder tree panel, search across folders, installer/file association.
