# Yile's own copy engine: plan

> **Fresh chat starting here?** Read this whole file first, then `app.rs::spawn_op`, `progress.rs` and
> `urldrop.rs`. Decisions from 2026-12-18 are in "Decided with Yama" right below; they win over anything
> older further down.

## Decided with Yama (2026-12-18, at Yile 0.7.77)

- **Jobs button** goes in the toolbar **between the filter (magnifier / filter box) and the view-mode button**.
  Reason: the filter box expands, so the button sits to its right and never moves. Hidden when idle; progress
  ring while running; check mark briefly after.
- **Jobs window** (Nautilus-style popover from that button) shows **running jobs plus the last 5 finished ones of
  this session** (not persisted).
- **Conflicts are handled inside the jobs window**, not a separate modal: the job pauses at "Waiting for you:
  N conflicts", each conflict shows both files side by side (thumbnail, size, date) with Keep both / Replace /
  Skip and "do the same for the rest". The button pulses in a different colour while a job waits.
  **Setting "Automatically show for conflicts": on by default** (opens the window by itself).
- **Only the Yile window that started a job shows it** (and pops open for its conflicts). Every Yile window is
  its own process, so this falls out naturally. Known limit: the per-drive queue is per process, so two Yile
  windows copying to the same HDD don't wait for each other (a later cross-process lock could fix that).
- **Shred** becomes a job in the window (progress, cancel), replacing its current progress display.
- **URL-drop downloads** (a link/media dropped from a browser: `urldrop::download` via curl.exe, today only
  "Downloading…" / "Downloaded" toasts) become jobs in the window too. **Not** Reynard/Niffler downloads (maybe
  some day).
- **No flicker for quick jobs**: a job is registered at once, but the button only appears if the job is still
  running after ~1.5 s (one timestamp check per frame; no size probing). Applies to every kind of job: a quick
  copy, shred or small download never flashes the button. Download progress: total from Content-Length if curl
  reports one, otherwise bytes-so-far without a percentage (polling the growing part file's size is the cheap way).

### Release order (replaces "Order" below)

1. 0.8.0 Engine core behind the Experimental toggle (plan phase, rename-moves, part-file copy, cancel, errors).
2. 0.8.1 Jobs button + window, per-drive queue, pause, 1.5 s show delay, last 5 of the session.
3. 0.8.2 Conflicts in the window + "Automatically show for conflicts" + Replace-to-trash.
4. 0.8.3 Shred and URL-drop downloads as jobs.
5. Out of Experimental after real use; then Versions.

Status: **0.8.0 done** (engine core: `src/files/engine.rs`; conflicts are kept side by side until 0.8.2).
**0.8.1 done**: `src/jobs.rs` (job list, 1.5 s show delay, last 5, speed), `src/ui/jobs_view.rs` (button + window),
per-drive queue `engine::DriveTurn` (taken *before* planning, so a queued job sees what the one before it left).
A name that turns up after planning (another program / Yile window) is kept beside it ("name (2)"), never overwritten.
`YILE_SLOW_COPY=<ms per chunk>` slows copies in debug builds, for looking at the window.
**0.8.2 done**: conflicts in the jobs window (`jobs::Ask`: the worker waits, the window answers one at a time with
"do the same for the other N"), both files side by side (thumbnail, size, date, "newer"), identical files (same size,
time within 2 s, same bytes) skipped without asking, Replace → Yile's trash (setting), "Automatically show the jobs
window when names already exist" (on, once per job). Closing Yile cancels running copies so no part file stays.
**0.8.3 done**: with the engine on, Shred (`JobKind::Shred`, no pause) and URL-drop downloads (`JobKind::Download`,
`urldrop::download_with` polls the growing file: bytes so far + speed, no percentage; Cancel kills curl) are jobs.
Engine off: both behave exactly as before (status bar / toasts).
**0.8.4** (Yama's first test round): moving onto an identical file removes the original; Ctrl+Z after Replace brings
the replaced file back from the trash (`followups` in app.rs: the restore starts once the undo op is done); planning
lists each existing destination folder once instead of one look per file (`walk_with`), shows "N so far" while
looking, and compares candidate-identical files in their own phase (`phase::COMPARING`, both files read at once);
"Always show the jobs button" setting; the window closes again after conflicts if it opened by itself; closing
Yile during jobs asks: Finish in background (window hides, process quits when done, `--tab` hand-offs open a new
window meanwhile) / Cancel and quit / Don't quit; button slides in/out, window drops down, check mark draws itself;
long names in the jobs window are cut by the end/middle setting and never run under the buttons; middle cut keeps
the 5 characters before the extension everywhere.
**0.8.5**: moving onto an identical file sends the original to Yile's trash (Ctrl+Z restores it: `Undo::Moved`'s third
field); jobs finished in the background are shown in every other Yile window (`src/jobs_bg.rs`: the windowless Yile
writes `<config>/jobs/<pid>.json`, others read it once a second, Pause/Cancel go back through `<pid>.cmd`); folder
icon for Open folder, brush for Clear finished.
**0.8.6**: "Destination is the same as origin." when a move (drop or cut + paste) would go back where it came
from; the folder a drop went into lights up green for a moment (`src/ui/landed.rs`, folder rows and sidebar entries),
and a copy into a subfolder keeps your selection; only one row can be the drop target per frame (`ui::claim_drop`,
rows sharing an edge both lit up); Page Up / Page Down go to the top / bottom.
**0.8.7**: "Minimal" jobs (Settings → Experimental): the jobs live in the bottom bar left of the free space
(`jobs_view::bar_readout`: "Copying 3 items to Pictures · 42%" with a thin progress line, pulsing when names already
exist, ✔ when done), clicking opens the jobs window upwards; finished copies / moves become one note there
(`app.status_note`, newest replaces the last, fades after 5 s) instead of stacked notifications; errors still pop up.
**0.8.25** (file-safety pass): Replace copies the new file completely first and only then swaps it in (`swap_in`); if
anything fails, the old one is still there. A folder is never replaced by something inside it. One name is given out
once (`Part`, `LANDING`), and Windows' upper / lower case counts as the same name. Free space is checked before the
copy starts; folders keep their dates and attributes; links are copied as links. Ctrl+Z only touches what really
arrived (`landed`).
**0.8.27**: the jobs window has one line per job (a running one with a thin progress line under it; the details are in
the tooltip, problems unfold with a click) and keeps the last 15 finished ones, or 5 to 50 (`Settings::jobs_keep`).
Settings is a panel now (`src/ui/settings_panel.rs`); the copy engine's part of it is under File operations.

## Later (when the list is empty)

- **Same-disk copies between partitions** (Yama rarely uses partitions): detect two volumes on one physical disk
  (Windows IOCTL_STORAGE_GET_DEVICE_NUMBER, Linux /sys/dev/block parent) and copy in big chunks (64–256 MiB read,
  then write) so the head doesn't jump back and forth; needs its own copy path on Windows (attributes, times, ADS).

Next: real use, then out of Experimental, then Versions.
Planned before that (Dec 2026). Lives behind **Settings > File operations > Copy with: Yile** (off by default).
Off = exactly today's behaviour (Windows' IFileOperation on Windows, `files::ops::run_portable` elsewhere).

## Where it plugs in (as of 0.7.66, when you start, bump to 0.8.0)

- `app.rs::spawn_op(OpRequest)` starts every file op on a `yile-op` thread. It already:
  - makes thumbnails let go of sources/destinations (`thumbs::let_go`)
  - snapshots the destination's names before/after (→ `created`, used for Ctrl+Z and selecting pasted items)
  - follows drive-managed folder icons on Move (`foldericons::follow_move`)
  - sends `OpResult` back on `op_tx`; the results loop records undo and reveals arrivals
- Copy/Move currently go to `platform::run_file_op` (Windows: IFileOperation; Linux: `run_portable` → `copy_item`).
- `progress.rs::Progress` (label, done, total, cancel, finished atomics) is already used for Shred: reuse it per job.

**Seam:** in `spawn_op`, when the setting is on and `req.kind` is `Copy | Move`, call `files::engine::run(&req, &job)`
instead of `platform::run_file_op`. Everything around it (thumb hands-off, created-diff, undo, icons) stays as is.

## Engine (`src/files/engine.rs`, portable Rust; small Win32 helpers in platform)

1. **Plan phase** (fast, before any byte moves): walk sources → list of (src, dst, size, is_dir). Total bytes and
   file count go into `Progress.total`. Detect conflicts here (dst exists) → collision step (part 3).
2. **Same-volume Move** = `rename` per top-level item (instant; no bytes). Cross-volume Move = copy + verify size +
   delete source only after the copy of that item succeeded.
3. **Copy a file**: write to `name.ycopy-part` in the destination, then rename into place (an interrupted copy never
   leaves a half file under the real name). Keep modified time (and attributes on Windows).
   - Big files: large buffers (1–8 MiB). On Windows try `CopyFileExW` with a progress callback for files > ~64 MiB
     (fast path, handles sparse/ADS), fall back to the buffered loop. On Linux `std::fs::copy` already uses
     `copy_file_range` (reflink-capable filesystems clone instantly).
   - Small files: a few in parallel (2–4) **only when the destination is an SSD**; one stream on HDDs.
     (Sectioned writing of one big file was considered: helps little on SSD, hurts badly on HDD → not doing it.)
4. **Cancel**: checked between buffers; partial `.ycopy-part` is removed. Already-finished files stay (listed in result).
5. **Errors**: per-file, collected; the job continues with the rest and reports "3 files couldn't be copied" with a list.
6. **Long paths**: use `\\?\` prefixed paths on Windows inside the engine.
7. Never touches network paths (same rule as everywhere in Yile).

## Jobs (part 2)

- `Jobs` list in `YileApp`: each job = `Arc<Progress>` + description + start time + speed estimate.
- **Queue per physical drive**: a job waits while another job writes to the same drive (HDD seek-thrash is worse
  than running two in a row). Different drives run at the same time.
- **Toolbar button** (Nautilus-style): hidden when idle; shows a progress ring while jobs run; popover lists jobs with
  bar, speed, time left, Pause / Cancel; finished jobs stay ~1 min with "Open folder".
- Pause = an `AtomicBool` the copy loop waits on.

## Collisions (part 3)

- Found in the plan phase; one dialog before copying starts: both files side by side (thumbnail, size, date).
- Choices: **Keep both** (`name (2).ext`), **Replace**, **Skip**, + "do the same for the remaining N".
  No silent default.
- Identical files (same size + same content hash) → skipped automatically.
- **Replace never destroys**: the old file goes to Yile's trash (`.ycore\trash` on that drive) first, so a wrong
  Replace is undoable. On by default (setting to turn off).
- Folder into existing folder = merge; conflicts inside are asked about like files.

## Later

- **Versions**: Properties → Versions tab, fed by Replace-to-trash (free) and opt-in "keep versions" folders
  (copy on change while Yile runs; last N / N days; size cap; deduped). Not a backup (same drive) — say so in the UI.
- **Safely remove, part 2**: when Eject is refused, name the programs holding the drive (Restart Manager), with
  "Close them" (polite) / "Force quit" / "Cancel", then eject automatically.

## Order (small releases)

1. Engine core behind the toggle: plan phase, rename-moves, copy with part-file, progress via existing `Progress`, cancel.
2. Jobs button + popover, per-drive queue, pause.
3. Collision dialog + Replace-to-trash.
4. Promote out of Experimental once it has survived real use.

## Testing

- `cargo test` on Linux: unit tests for plan phase, rename-vs-copy decision, part-file cleanup on cancel, merge rules.
- Xvfb run for the jobs popover. Windows-only bits (CopyFileExW, `\\?\`) are checked against windows-0.58 sources in
  `~/.cargo/registry` and tested by Yama on Windows (feature gates: e.g. CreateFileW needs `Win32_Security`).
