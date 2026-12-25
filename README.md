# Yile

**Born from sheer frustration.**

A fast, local-only file manager for Windows, written in Rust with [egui](https://github.com/emilk/egui).

<img src="docs/screenshot.png" width="500" alt="Yile">

Explorer chokes on big folders. File Pilot forgets where you were, Explorer++ can't group, Files is a Windows 11
clone, and the rest feel like they're having an identity crisis. Several earlier attempts at writing my own ended in
"yeah, this ain't happening". This one didn't: Yile has replaced Explorer for me.

What it is:

- **Fast.** It lists big folders without freezing, loads thumbnails in the background, and stays lighter than Explorer.
- **Local-only.** No network drives, no network connections, no cloud anything. Your disks, nothing else.
- **Built around how I actually move files:** two panes, tabs, a sidebar I can arrange myself, and drag and drop that
  behaves.

## Features

**Browsing**
- Details, List and Icons views (Ctrl+1 / 2 / 3), with Ctrl+scroll zoom synced across every folder.
- Grouping by name, type, media type (animated GIF / PNG / WebP get their own group), size or date, and sorting
  with folders first.
- Each folder remembers its own view, and folders that are mostly pictures or videos open in Icons view.
- Thumbnails for pictures, videos (with ffmpeg) and the icons of programs and shortcuts (`.lnk`; `.desktop` on Linux). They're cached in a hidden `.ycore` folder
  on each drive (shared with Yuva, my image viewer), or in Yile's own folder for the
  system drive.
- Folders that have files directly inside them (not only subfolders) get a small sheet-of-paper mark.
- Custom folder icons, kept inside the folder or in the drive's `.ycore` folder. Nothing touches `desktop.ini`.
- Tabs that can be reordered, dragged out into a new window, or reopened after closing (Ctrl+Shift+T), plus a split
  view with two panes (F3); drag the line between them to resize (double-click: back to halves).
- Breadcrumbs with a menu on each arrow (right-click or middle-click a folder there to open it in a new tab or
  window), and a path bar you can type into (Ctrl+L).
- A filter box that can also search every subfolder (Ctrl+F). Search results show which folder each file was found in,
  and can open in a view of their own.
- A bottom bar that says how many folders and files there are and how big, and what the selected folders hold (counted
  in the background; only on SSDs unless you say otherwise in Settings > Folders).
- A Home folder of your own choosing (mine isn't the Windows user folder).
- The window comes back at its last size and place on screen, or centered if you prefer.
- Settings slide in beside your files, so you see what each one does. Ctrl+F finds one by name, and resting the pointer on
  one explains it.

**Files**
- Copy, move, rename and delete go through Windows' own file operations: the same progress window, conflict prompts
  and long-path handling as Explorer.
- Experimental (Settings > File operations): Yile's own copy engine. Same-drive moves are instant renames, files arrive
  as `name.ycopy-part` and only get their real name when complete, copies to one drive take turns, and a jobs button
  (Nautilus style) shows progress, speed and time left with Pause and Cancel. Names that already exist are asked
  about in the jobs window, both files side by side (Keep both / Replace / Skip); identical files are skipped by
  themselves and Replace sends the old one to Yile's trash. Shredding and dropped-link downloads show there too.
- Undo and redo (Ctrl+Z, Ctrl+Y) for moves, copies, renames, new items and deletes.
- Archives open like folders (zip, 7z, rar, tar.gz…, with [7-Zip](https://www.7-zip.org) installed): look around, search, and copy
  or drag things out. Extract and compress run in the background with progress, and a folder is only made when an
  archive needs one. Read-only: Yile doesn't change what's in them, and a coloured frame says you're in one.
- Accent colour and archive colour of your choice, from a few ready ones or as a hex code.
- Typing `{` or `[` in a name puts the closing one there too.
- Batch rename (Shift+F2), with find and replace (regular expressions too) and a preview.
- Yile's own trash per drive (optional, the Recycle Bin otherwise), restorable and listed together in one view.
- Shred: overwrite and delete, folders included (Ctrl+Shift+Delete).
- Folder icons: your own pictures, an icon library (an `Icons` folder next to `yile.exe`, with a set of Yile's own in `Icons\Yile`;
  subfolders become submenus; Yile's own icons take on the folder's colour, and an `Art.red.png` next to `Art.png` is used instead when the folder is red), symbols on the usual
  folders (Home, Documents, Downloads…), and icons in the folder's color.
- New files from templates (a `Templates` folder next to `yile.exe`), Open with, Set as
  wallpaper (every monitor or one, with fit options), and Properties (Yile's own or Windows').

**Drag and drop**
- Same drive moves, another drive copies, Shift forces a move and Ctrl a copy. Right-clicking while dragging flips
  it, or you can have it ask every time.
- Drags in from Explorer, 7-Zip, browsers (a dragged picture, or a link, which gets downloaded) and out into any app.
- Drop files onto a program or script (.exe, .bat, .cmd, .ps1, .sh, .lua, .py) to start it with those files, like
  Explorer does.
- The view scrolls when you hold a drag near its edge, but not when a drag from another window merely passes over it.

**Sidebar**
- Sections you can rename, reorder, collapse and remove. Drives are always there.
- Bookmarks for folders and files, with nested groups and separators.
- A Trash entry.

**Windows**
- `make-default.bat` makes Yile open the folders and drives that other programs open (`restore-default.bat` gives
  them back to Explorer). Both only touch your own account (HKCU), no admin prompt. Explorer's own Win+E and
  taskbar stay Explorer.
- Shortcuts (`.lnk`) to folders open right there in Yile, like any folder; shortcuts to programs still start them.
- "Open in Yile" in the right-click menu of folders, folder backgrounds and drives.
- `yile --tab <path>` opens the path in a new tab of the Yile that's already running and brings it to the front. If
  the path is a file, Yile opens its folder with the file selected. This is how Reynard, Niffler and Yarn show their
  downloads.

## Keyboard

| Keys | |
|---|---|
| Ctrl+T, Ctrl+W, Ctrl+Shift+T | New tab, close tab, reopen closed tab |
| Ctrl+Tab, Alt+1…9 | Next tab, go to tab |
| F3, F6 | Split view, switch pane |
| Ctrl+1 / 2 / 3 | Details / List / Icons |
| Ctrl+L, F4, Alt+D | Type a path |
| Ctrl+F | Filter (and search) |
| Alt+Left / Right / Up, Backspace | Back / forward / up |
| Enter, Ctrl+Enter, Alt+Enter | Open, open in a new tab, Properties |
| F2, Shift+F2 | Rename, batch rename |
| Ctrl+Shift+N | New folder |
| Ctrl+N | New file (Text Document.txt, or the template picked in Settings > Files) |
| Shift+N | This folder in a new window (not while typing a name to jump to a file) |
| Ctrl+C / X / V, Ctrl+Shift+C | Copy / cut / paste, copy path |
| Ctrl+Z, Ctrl+Y | Undo, redo |
| Delete, Shift+Delete, Ctrl+Shift+Delete | Trash, delete, shred |
| Ctrl+H | Show hidden files |
| Ctrl+R, F5 | Refresh |
| Shift+F10 | Windows' own right-click menu |

## Yarn: Firefox downloads, a thread away

<img src="yarn/extension/icons/yarn-finished-dark.svg" width="48" align="right" alt="">

Yarn is Yile's Firefox add-on. It lives in [`yarn/`](yarn/README.md) and is built and installed together with Yile.

It's a toolbar button with your last 10 downloads, a bit denser than Firefox's own panel:

- Click a download to open it, or use its folder button to show it in Yile, selected and scrolled to.
- While it's still downloading, a click opens it, or shows it in Yile, once it's done.
- Pictures, videos and programs get their real thumbnails and icons.
- Clear, Show all downloads, and a toolbar icon that's orange while downloading, green when done and red when
  something failed.
- Optionally, downloads from [Reynard](https://github.com/YamaKoira/Reynard) ([yt-dlp](https://github.com/yt-dlp/yt-dlp)) and
  [Niffler](https://github.com/YamaKoira/Niffler) ([gallery-dl](https://github.com/mikf/gallery-dl)) too, mixed in by time.

Firefox's own download panel and Save As window are untouched; Yarn sits beside them. See
[yarn/README.md](yarn/README.md) for the details and for the test copy (`yarn-dev.bat`) that needs no signing.

**Signed Yarn:** a Mozilla-signed `.xpi` that any Firefox installs for good is attached to each release on the
[Releases page](https://github.com/YamaKoira/Yile/releases). Open it in Firefox (or drag it onto a Firefox window)
and confirm.

## Building

You need [Rust](https://rustup.rs) (stable, with the MSVC toolchain on Windows).

- `build-dev.bat`: a quick development build in `target\debug`.
- `make-release.bat`: an optimized build in a ready-to-install `release\` folder, with `yile.exe`, `yarn-host.exe`,
  the install scripts, this README and the Yarn add-on as a zip.

### Linux

> **Largely untested for now.** Yile is made and used on Windows. The Linux side builds, passes its tests and has been
> tried in a virtual Plasma session, but nobody uses it every day yet. Expect rough edges, and keep backups of what you
> move around with it.

Yile runs on Linux too (made for Arch and KDE Plasma on Wayland). You need Rust and a C linker
(`sudo pacman -S rust base-devel`). Then:

```sh
bash build.sh               # target/release/yile and yarn-host
bash scripts/install.sh     # for your user; asks whether Yile should open folders
```

`install.sh` puts the programs in `~/.local/share/yile/app`, links `~/.local/bin/yile`, adds a menu entry, registers
Yarn's helper with Firefox, and (if you say yes) makes Yile the default for folders in `~/.config/mimeapps.list`
(`make-default.sh` / `restore-default.sh` switch that later). `uninstall.sh` takes it all away again, leaving your
settings.

On Linux:

- Drag and drop and the clipboard work with other apps on Wayland (`src/wl_dnd.rs`; `vendor/egui-winit` is eframe's
  window layer with one small change that makes it possible). Copy / cut in Yile, paste in Dolphin, and back.
- A right-click while dragging switches between move and copy, like on Windows, as long as the mouse is still inside
  Yile; it stays a copy when you then leave the window. Outside, Wayland only lets Ctrl and Shift through. Dolphin always
  asks with its own menu.
- Files on a place without a trash of its own (`/tmp`, a drive whose top folder only root can write to) are copied to the
  trash in `~/.local/share/yile`, which can take a moment for big ones.
- Drives come from lsblk: `/` is "Root", other drives show by name with their free space; drives that aren't mounted
  are listed under "Not mounted" and mount with a click (udisksctl). A drop onto another drive copies, like on Windows.
- The archive entries use Ark. "Open with" lists the apps from your .desktop files, and "Always open with" sets the
  default (`~/.config/mimeapps.list`).
- Plasma: "Start centered", tiling and coming to the front when Yarn, Reynard or Niffler open a folder use small KWin
  scripts. "Set as wallpaper" uses Plasma's own scripting.

## Installing

Run `release\install.bat`. It installs for your own account only, so there's no admin prompt. It:

1. Closes Yile if it's running (politely first, so your tabs are saved).
2. Copies Yile to `%LOCALAPPDATA%\Programs\Yile` and adds it to the Start menu, Win+R (`yile`) and the right-click menus.
3. Registers `yarn-host.exe` with Firefox for Yarn.
4. Offers to make Yile the default file manager.

`uninstall.bat` removes all of that again, and can also delete your settings. Settings, tabs and bookmarks are kept
in `%APPDATA%\Yama\Yile`.

Optional extras, used when they're there:

- **ffmpeg**, for video thumbnails: next to `yile.exe` (install.bat copies an `ffmpeg.exe` that sits beside it) or on
  your PATH.
- **7-Zip**, for the archive menu entries (Ark on Linux).
- **Yuva**, my image viewer, for "Play in Yuva" on sound files.

## License

MIT.
