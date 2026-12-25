use crate::{
    archive,
    cmd::{Cmd, DragState, DropTarget},
    files::{
        naming::{name_taken, same_entry, unique_path, validate_name},
        ops::{OpKind, OpRequest, OpResult},
        scan::{ScanEvent, Scanner, Wake},
        watch::DirWatcher,
    },
    model::{GroupBy, SortKey},
    nav::drive_key,
    progress::Progress,
    props::PropsWin,
    trash, urldrop,
    model::{ViewMode, ViewSettings},
    places::{self, Place},
    platform::{self, DragOutcome, DriveInfo},
    session::{Session, WindowState},
    settings::{Settings, Startup},
    sidebar_cfg::{SectionKind, SidebarCfg},
    thumbs::Thumbs,
    ui::{
        self,
        dialogs::{self, Confirm, CrumbMenu, DropMenu, Prompt, PromptKind, Toast},
        sidebar::SideDrag,
    },
    workspace::{
        pane::{clean_path_text, nearest_existing, Step},
        Workspace,
    },
};
use eframe::egui::{self, Context, Event, Key, Modifiers, PointerButton, Rect};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        mpsc::{channel, Receiver, Sender},
        Arc,
    },
    time::{Duration, Instant},
};

enum Undo {
    Rename { from: PathBuf, to: PathBuf },
    /// A batch rename (from -> to), undone together.
    Renamed(Vec<(PathBuf, PathBuf)>),
    Created(Vec<PathBuf>),
    /// What the copy made, and what Replace sent to Yile's trash on the way: (where it was, where it is in the trash).
    Copied(Vec<PathBuf>, Vec<(PathBuf, PathBuf)>),
    /// (where it is now, where it came from), what Replace sent to the trash, and originals of identical files that
    /// went to the trash (stored paths: they come back to where they were).
    Moved(Vec<(PathBuf, PathBuf)>, Vec<(PathBuf, PathBuf)>, Vec<PathBuf>),
    Trashed(Vec<PathBuf>),
    /// Stored paths inside Yile's trash.
    YileTrashed(Vec<PathBuf>),
}

/// What Ctrl+Y does again after an undo (only what can be done again safely; a copy or a new item that Undo sent
/// to the Recycle Bin is not redone).
enum Redo {
    Rename { from: PathBuf, to: PathBuf },
    Renamed(Vec<(PathBuf, PathBuf)>),
    /// (where it was before the move, where the move put it)
    Moved(Vec<(PathBuf, PathBuf)>),
    Trashed(Vec<PathBuf>),
}

/// Of what Replace sent to the trash, (where it was, stored), the stored copies whose old place is one of `paths` or
/// inside one of them.
fn covered(restore: &[(PathBuf, PathBuf)], paths: &[PathBuf]) -> Vec<PathBuf> {
    restore.iter().filter(|(was, stored)| stored.exists() && paths.iter().any(|p| was.starts_with(p))).map(|(_, stored)| stored.clone()).collect()
}

fn view_key(dir: &std::path::Path) -> String {
    dir.to_string_lossy().to_lowercase()
}

fn media_heavy(l: &crate::model::Listing) -> bool {
    use crate::ui::fileicon::{kind_of, Kind};
    let (mut files, mut media, mut dirs) = (0usize, 0usize, 0usize);
    for e in l.raw.iter() {
        if e.is_dir {
            dirs += 1;
        } else {
            files += 1;
            if matches!(kind_of(&e.ext, false), Kind::Image | Kind::Video) {
                media += 1;
            }
        }
    }
    // Icons view only when pictures/videos outnumber the folders and make up most of the files.
    media >= 1 && media > dirs && media * 2 >= files
}

pub fn user_templates_dir() -> PathBuf {
    crate::config::config_dir().join("Templates")
}

static DRIVES_CHANGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Watches the drive-letter mask (free to ask for, no drive is touched) once a second and wakes the UI the moment a
/// drive comes or goes. (Linux: the kernel's lists of partitions and mounts instead of a mask.)
fn spawn_drive_watch(wake: Wake) {
    let _ = std::thread::Builder::new().name("yile-drives".into()).spawn(move || {
        let mut last = platform::drive_mask();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let m = platform::drive_mask();
            if m != last {
                last = m;
                DRIVES_CHANGED.store(true, std::sync::atomic::Ordering::Relaxed);
                wake();
            }
        }
    });
}

/// Reads the template folders on its own thread: once at start, then again only when either folder's modified time
/// changes (checked every 2 s), waking the UI with the new list.
fn spawn_templates_watch(wake: Wake) -> std::sync::mpsc::Receiver<Vec<(String, PathBuf)>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new().name("yile-templates".into()).spawn(move || {
        let stamp = || [templates_dir(), user_templates_dir()].map(|d| std::fs::metadata(d).and_then(|m| m.modified()).ok());
        let mut last = None;
        loop {
            let now = stamp();
            if last.as_ref() != Some(&now) {
                last = Some(now);
                let mut v: Vec<(String, PathBuf)> = Vec::new();
                for dir in [templates_dir(), user_templates_dir()] {
                    if let Ok(rd) = std::fs::read_dir(dir) {
                        for e in rd.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')) {
                            let name = e.file_name().to_string_lossy().into_owned();
                            if !v.iter().any(|(n, _)| *n == name) {
                                v.push((name, e.path()));
                            }
                        }
                    }
                }
                v.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
                if tx.send(v).is_err() {
                    return;
                }
                wake();
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
    rx
}

pub fn templates_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join("Templates"))).unwrap_or_else(|| PathBuf::from("Templates"))
}

/// A split view being closed (F3 / the split button): drawn for a moment while it slides away.
pub struct SplitClosing {
    pub pane: crate::workspace::pane::Pane,
    /// It was the left pane.
    pub left: bool,
    /// The divider's place when it was closed.
    pub ratio: f32,
    /// When it was closed (egui time, seconds).
    pub started: f64,
    /// The tab it belongs to.
    pub tab: usize,
}

pub struct YileApp {
    pub settings: Settings,
    pub ws: Workspace,
    pub places: Vec<Place>,
    pub sidebar: SidebarCfg,
    pub side_drag: Option<SideDrag>,
    pub sidebar_changed: bool,
    /// sidebar.json as last read or written here (modified time, checked about once a second): another Yile window
    /// saving it (a new bookmark, say) shows up here too.
    sidebar_stamp: Option<std::time::SystemTime>,
    sidebar_checked: Instant,
    pub thumbs: Thumbs,
    pub templates: Vec<(String, PathBuf)>,
    templates_rx: std::sync::mpsc::Receiver<Vec<(String, PathBuf)>>,
    prompt: Option<Prompt>,
    drop_menu: Option<DropMenu>,
    settings_dirty: bool,
    /// Another window's settings were taken over: put them into effect.
    settings_pulled: bool,
    /// settings.json, folder_views.json and tile_shapes.json are shared with other Yile windows: saves merge.
    settings_sync: crate::config::Synced,
    views_sync: crate::config::Synced,
    tiles_sync: crate::config::Synced,
    /// When this window last looked whether another one saved them.
    synced_checked: Instant,
    ext_installed: bool,
    #[cfg(target_os = "linux")]
    wl_started: bool,
    undo: Vec<(String, Undo)>,
    /// "New folder" / "New file" just made and being named: Esc takes it away again.
    fresh_item: Option<PathBuf>,
    redo: Vec<(String, Redo)>,
    /// Sources of operations started by Redo: when they finish, they go back on the undo stack without clearing the
    /// rest of the redo stack (a new action of your own clears it).
    redo_sources: Vec<Vec<PathBuf>>,
    view_mem: HashMap<String, ViewSettings>,
    /// Minimal Icons view: each folder's tile shape (width / height), decided from its thumbnails.
    tile_mem: HashMap<String, f32>,
    view_mem_dirty: bool,
    view_track: HashMap<u64, (PathBuf, ViewSettings)>,
    auto_prev: HashMap<u64, ViewMode>,
    auto_checked: HashMap<u64, PathBuf>,
    pub drives: Vec<DriveInfo>,
    pub trash_dirs: Vec<PathBuf>,
    /// Running shreds, shown together as one indicator.
    pub shreds: Vec<Arc<Progress>>,
    /// Operations to start when another one has finished: (that one's sources, what to start). Undo of a Replace:
    /// the old file comes back from the trash once the new one is out of its way.
    followups: Vec<(Vec<PathBuf>, OpRequest)>,
    /// When the background jobs of other Yiles were last looked at.
    bg_checked: Instant,
    /// Copies and moves by Yile's own engine (experimental): the jobs button and window.
    pub jobs: crate::jobs::Jobs,
    props: Option<PropsWin>,
    folder_icon: Option<crate::ui::foldericon_dlg::FolderIconDlg>,
    batch_rename: Option<crate::ui::rename_dlg::BatchRename>,
    note_tx: Sender<(String, bool, bool)>,
    note_rx: Receiver<(String, bool, bool)>,
    ephemeral: bool,
    pub cut: HashSet<PathBuf>,
    pub clip_has_files: bool,
    pub drag: Option<DragState>,
    pub toasts: Vec<Toast>,
    /// "Minimal" jobs: the last finished copy / move, shown in the bottom bar instead of a notification (text, when).
    pub status_note: Option<(String, f64)>,
    /// The last item told to a following Yuva (see follow_selection).
    follow_sent: Option<PathBuf>,
    pub confirm: Option<Confirm>,
    /// Closing while copies run: the "still running" question is showing.
    quit_ask: bool,
    /// The window was allowed to close (the question was answered).
    quit_ok: bool,
    pub path_edit: Option<String>,
    pub path_focus: bool,
    pub filter_focus: bool,
    pub crumb_menu: Option<CrumbMenu>,
    /// The drag just left the window: one frame without the in-window label, then Windows takes over the drag.
    drag_out_armed: bool,
    pub show_settings: bool,
    pub settings_panel: ui::settings_panel::SettingsPanel,
    /// The window between the toolbar and the bottom bar (the Settings panel slides in there).
    pub between_bars: Rect,
    pub ops_running: usize,
    /// Files taken out of an archive, and what was to be done with them.
    taken_tx: std::sync::mpsc::Sender<Cmd>,
    taken_rx: std::sync::mpsc::Receiver<Cmd>,
    /// The size of selected folders, for the bottom bar.
    pub sel_size: crate::selsize::SelSize,
    pub pane_rects: Vec<Rect>,
    pub sidebar_width: f32,
    /// Split view: the left pane's share of the width.
    pub split_ratio: f32,
    /// Split view being closed: the pane that goes slides out while the other one widens.
    pub split_closing: Option<SplitClosing>,
    /// Split view being opened: (when, which tab). The new pane slides in from the right.
    pub split_opening: Option<(f64, usize)>,
    scanner: Scanner,
    scan_rx: Receiver<ScanEvent>,
    watcher: DirWatcher,
    op_tx: Sender<OpResult>,
    op_rx: Receiver<OpResult>,
    /// Jobs that aren't file operations (downloads) report here when they end.
    job_tx: Sender<(u64, crate::jobs::JobEnd)>,
    job_rx: Receiver<(u64, crate::jobs::JobEnd)>,
    drives_tx: Sender<(Vec<DriveInfo>, Vec<PathBuf>)>,
    drives_rx: Receiver<(Vec<DriveInfo>, Vec<PathBuf>)>,
    drives_at: Instant,
    drives_busy: bool,
    wake: Wake,
    hwnd: isize,
    /// `--tile ...`: where this window goes on its first frame (tile-aware spawning).
    pending_tile: Option<crate::tile::Place>,
    now: f64,
    window: Option<WindowState>,
    saved_session: String,
    last_session_check: Instant,
    last_title: String,
    last_settings: Settings,
}

fn take_key(ctx: &Context, key: Key) -> Option<Modifiers> {
    ctx.input_mut(|i| {
        let m = i.modifiers;
        i.consume_key(m, key).then_some(m)
    })
}

impl YileApp {
    pub fn new(cc: &eframe::CreationContext<'_>, settings: Settings, session: Option<Session>, start_arg: Option<PathBuf>) -> Self {
        ui::util::set_ellipsis(settings.ellipsis);
        ui::menus::set_new_default(&settings.new_file_template);
        ui::menus::set_own_trash(settings.use_yile_trash);
        places::set_home(&settings.home_path);
        crate::specialfolders::refresh(settings.special_folder_icons);
        ui::fileicon::set_tint(settings.tint_folder_icons);
        platform::install_fonts(&cc.egui_ctx);
        ui::tint::set(settings.accent, settings.archive_color);
        ui::theme::apply(&cc.egui_ctx, settings.theme);
        let ctx = cc.egui_ctx.clone();
        let wake: Wake = Arc::new(move || ctx.request_repaint());
        crate::loose::set_wake(wake.clone());
        crate::foldericons::set_wake(wake.clone());
        crate::animated::set_wake(wake.clone());
        crate::instance::serve(wake.clone());
        crate::archfs::set_wake(wake.clone());
        crate::sevenzip::clean_up_opened();
        let (scanner, scan_rx) = Scanner::new(wake.clone());
        let (op_tx, op_rx) = channel();
        let (job_tx, job_rx) = channel();
        let (drives_tx, drives_rx) = channel();
        let (note_tx, note_rx) = channel();
        let (taken_tx, taken_rx) = channel();
        let watcher = DirWatcher::new(wake.clone());
        archive::configure(&settings.sevenzip_path);
        let arg_target = start_arg.as_ref().map(|a| {
            let p = crate::workspace::pane::clean_path_text(&a.to_string_lossy());
            if p.is_file() {
                (p.parent().map(|d| d.to_path_buf()).unwrap_or_default(), p.file_name().map(|n| n.to_string_lossy().into_owned()))
            } else {
                (nearest_existing(&p), None)
            }
        });
        let mut ws = match (&session, settings.startup, &arg_target) {
            (_, _, Some(_)) => Workspace::empty(),
            (Some(s), Startup::Restore, None) => Workspace::from_session(s, &scanner),
            _ => Workspace::empty(),
        };
        if let Some((dir, select)) = arg_target {
            ws.open_tab(dir, settings.default_view.clone(), &scanner, true);
            ws.pane_mut().pending_select = select;
        }
        if ws.tabs.is_empty() {
            let start = match settings.startup {
                Startup::Folder if PathBuf::from(&settings.start_path).is_dir() => PathBuf::from(&settings.start_path),
                _ => places::home_dir(),
            };
            ws.open_tab(start, settings.default_view.clone(), &scanner, true);
        }
        let places_list = places::load_places();
        let sidebar = SidebarCfg::load(&places_list, &places::load_bookmarks());
        platform::set_jump_list(if settings.jump_list { sidebar.jump_list_items(&settings.jump_list_section) } else { Vec::new() });
        let thumbs = Thumbs::new(wake.clone());
        thumbs.set_on_drive(settings.thumb_cache_on_drive);
        let sidebar_width = session.as_ref().map(|s| s.sidebar_width).filter(|w| *w > 100.0).unwrap_or(220.0);
        let split_ratio = session.as_ref().map(|s| s.split_ratio).filter(|r| (0.1..=0.9).contains(r)).unwrap_or(0.5);
        let settings_sync = crate::config::Synced::new("settings.json", &settings);
        let (view_mem, views_sync) = crate::config::Synced::load("folder_views.json");
        let (tile_mem, tiles_sync) = crate::config::Synced::load("tile_shapes.json");
        Self {
            settings_sync,
            views_sync,
            tiles_sync,
            synced_checked: Instant::now(),
            last_settings: settings.clone(),
            settings,
            ws,
            places: places_list,
            sidebar,
            side_drag: None,
            sidebar_changed: false,
            sidebar_stamp: sidebar_file_stamp(),
            sidebar_checked: Instant::now(),
            thumbs,
            templates: Vec::new(),
            templates_rx: {
                spawn_drive_watch(wake.clone());
                spawn_templates_watch(wake.clone())
            },
            prompt: None,
            drop_menu: None,
            settings_dirty: false,
            settings_pulled: false,
            ext_installed: false,
            #[cfg(target_os = "linux")]
            wl_started: false,
            undo: Vec::new(),
            fresh_item: None,
            redo: Vec::new(),
            redo_sources: Vec::new(),
            view_mem,
            tile_mem,
            view_mem_dirty: false,
            view_track: HashMap::new(),
            auto_prev: HashMap::new(),
            auto_checked: HashMap::new(),
            drives: Vec::new(),
            trash_dirs: Vec::new(),
            shreds: Vec::new(),
            jobs: crate::jobs::Jobs::default(),
            followups: Vec::new(),
            bg_checked: Instant::now(),
            props: None,
            folder_icon: None,
            batch_rename: None,
            note_tx,
            note_rx,
            ephemeral: start_arg.is_some(),
            cut: HashSet::new(),
            clip_has_files: false,
            drag: None,
            toasts: Vec::new(),
            status_note: None,
            follow_sent: None,
            confirm: None,
            quit_ask: false,
            quit_ok: false,
            path_edit: None,
            path_focus: false,
            filter_focus: false,
            crumb_menu: None,
            drag_out_armed: false,
            show_settings: false,
            settings_panel: Default::default(),
            between_bars: Rect::NOTHING,
            ops_running: 0,
            taken_tx,
            taken_rx,
            sel_size: Default::default(),
            pane_rects: Vec::new(),
            sidebar_width,
            split_ratio,
            split_closing: None,
            split_opening: None,
            scanner,
            scan_rx,
            watcher,
            op_tx,
            job_tx,
            job_rx,
            op_rx,
            drives_tx,
            drives_rx,
            drives_at: Instant::now() - Duration::from_secs(60),
            drives_busy: false,
            wake,
            hwnd: 0,
            pending_tile: crate::tile::from_args(),
            now: 0.0,
            window: session.and_then(|s| s.window),
            saved_session: String::new(),
            last_session_check: Instant::now(),
            last_title: String::new(),
        }
    }

    // ---- small helpers ----------------------------------------------------------------------------------------

    /// Opens a folder color rules file (all drives, or the drive `drive` is on), made with a guide if new: in your
    /// text editor (Settings) when one is set, otherwise whatever opens .txt files.
    fn open_color_rules(&mut self, drive: Option<&std::path::Path>) {
        match crate::colorrules::ensure_file(drive) {
            Ok(p) => {
                let r = if self.settings.text_in_editor {
                    crate::edit::open(&self.settings.text_editor, std::slice::from_ref(&p))
                } else {
                    platform::open_path(&p)
                };
                self.check(r);
            }
            Err(e) => self.toast(format!("Couldn't make the folder color rules file: {e}"), true),
        }
    }

    /// Yuva's "Follow Yile": the last item you selected in this window (the cursor, when it's selected) goes to any
    /// Yuva that follows. Only while this window has focus, so another Yile's file operations don't take over.
    fn follow_selection(&mut self, ctx: &Context) {
        if !ctx.input(|i| i.focused) {
            // Coming back to this window counts as selecting here again (another Yile may have changed it meanwhile).
            self.follow_sent = None;
            return;
        }
        let pane = self.ws.pane();
        let Some(cur) = pane.cursor.as_ref().filter(|c| pane.selected.contains(*c)) else {
            return;
        };
        let Some(entry) = pane.listing.by_id.get(cur).and_then(|&i| pane.listing.raw.get(i)) else {
            return;
        };
        if self.follow_sent.as_deref() == Some(entry.path.as_path()) {
            return;
        }
        self.follow_sent = Some(entry.path.clone());
        // Folders aren't sent at all (making one selects it, and Yuva has nothing to show for it).
        if !entry.is_dir && !crate::archfs::is_inside(&entry.path) {
            crate::yuva_follow::selected(&entry.path);
        }
    }

    /// A finished file operation: a notification, or with "minimal" jobs a note in the bottom bar (one at a time,
    /// the newest replaces the last instead of stacking up).
    fn op_note(&mut self, text: impl Into<String>) {
        if self.settings.copy_engine && self.settings.jobs_in_status_bar {
            self.status_note = Some((text.into(), self.now));
        } else {
            self.toast(text, false);
        }
    }

    fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toasts.push(Toast { text: text.into(), error, until: self.now + if error { 8.0 } else { 3.5 } });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    fn check<T>(&mut self, r: Result<T, String>) {
        if let Err(e) = r {
            self.toast(e, true);
        }
    }

    fn nav(&mut self, path: PathBuf) {
        let r = self.ws.pane_mut().go(path, &self.scanner, true);
        self.check(r);
    }

    /// The taskbar Jump List: the chosen sidebar section's bookmarks, or an empty list when turned off.
    fn update_jump_list(&self) {
        let items = if self.settings.jump_list { self.sidebar.jump_list_items(&self.settings.jump_list_section) } else { Vec::new() };
        platform::set_jump_list(items);
    }

    fn spawn_op(&mut self, mut req: OpRequest) {
        self.ops_running += 1;
        // Out of an archive: always a copy (they're read-only here). 7-Zip does the work.
        let unpack = req.kind.is_archive_op() || (matches!(req.kind, OpKind::Copy | OpKind::Move) && req.sources.iter().any(|s| crate::archfs::is_inside(s)));
        if unpack && req.kind == OpKind::Move {
            req.kind = OpKind::Copy;
        }
        // Experimental: Yile's own copy engine for copies and moves.
        let engine = !unpack && self.settings.copy_engine && matches!(req.kind, OpKind::Copy | OpKind::Move) && req.dest.is_some();
        // With the engine on, shredding is a job in the jobs window too (otherwise: the status bar, as before).
        let shred_job = req.kind == OpKind::Shred && self.settings.copy_engine;
        let progress = if req.kind == OpKind::Shred {
            let p = Arc::new(Progress::new("Shredding"));
            if shred_job {
                p.set_phase(crate::progress::phase::RUNNING);
            } else {
                self.shreds.push(p.clone());
            }
            Some(p)
        } else if unpack {
            Some(Arc::new(Progress::new("Extracting")))
        } else if engine {
            Some(Arc::new(Progress::new(if req.kind == OpKind::Move { "Moving" } else { "Copying" })))
        } else {
            None
        };
        let ask: Arc<crate::jobs::Ask> = Arc::default();
        let job = match (&progress, engine || shred_job || unpack) {
            (Some(p), true) => {
                let kind = match req.kind {
                    OpKind::CompressZip | OpKind::Compress7z => crate::jobs::JobKind::Compress,
                    _ if unpack => crate::jobs::JobKind::Extract,
                    OpKind::Move => crate::jobs::JobKind::Move,
                    OpKind::Shred => crate::jobs::JobKind::Shred,
                    _ => crate::jobs::JobKind::Copy,
                };
                Some(self.jobs.add(kind, p.clone(), ask.clone(), &req.sources, req.dest.clone()))
            }
            _ => None,
        };
        let opts = crate::files::engine::Options { replace_to_trash: self.settings.replace_to_trash, staged: false };
        let (tx, wake, hwnd) = (self.op_tx.clone(), self.wake.clone(), self.hwnd);
        let _ = std::thread::Builder::new().name("yile-op".into()).spawn(move || {
            // Thumbnails let go of what this moves, copies or deletes first (and keep away from what arrives), so
            // nothing is "in use" by Yile itself while it runs.
            let mut hands: Vec<PathBuf> = req.sources.clone();
            if let Some(d) = &req.dest {
                hands.extend(req.sources.iter().filter_map(|s| s.file_name()).map(|n| d.join(n)));
            }
            let hands_off = std::cell::RefCell::new(Some(crate::thumbs::let_go(hands.clone())));
            let names = |d: &std::path::Path| -> HashSet<std::ffi::OsString> { std::fs::read_dir(d).map(|rd| rd.flatten().map(|e| e.file_name()).collect()).unwrap_or_default() };
            let mut cancelled = false;
            let mut moved = None;
            let mut errors = Vec::new();
            let mut note = None;
            let mut replaced = Vec::new();
            let mut trashed_originals = Vec::new();
            let (error, created) = if req.kind.is_yile_trash_op() {
                let (done, error) = crate::files::ops::run_trash_op(&req, progress.as_deref());
                (error, done)
            } else if let (true, Some(p)) = (engine || unpack, progress.as_deref()) {
                // Names that already exist are asked about in the jobs window (the worker waits for the answers).
                let run = if unpack { crate::sevenzip::run_op } else { crate::files::engine::run };
                let out = run(&req, p, opts, &mut |c| {
                    // While you decide, the window shows thumbnails of both files: thumbnails may touch them now.
                    hands_off.borrow_mut().take();
                    let answers = ask.ask(c, p, &*wake);
                    *hands_off.borrow_mut() = Some(crate::thumbs::let_go(hands.clone()));
                    answers
                });
                cancelled = out.cancelled;
                let created: Vec<PathBuf> = out.arrived.iter().map(|(_, to)| to.clone()).collect();
                if req.kind == OpKind::Move {
                    // Drive-managed folder icons follow (renames already did; cross-drive moves do it here).
                    for (from, to) in &out.arrived {
                        if to.is_dir() {
                            crate::foldericons::follow_move(from, to);
                        }
                    }
                    moved = Some(out.arrived.clone());
                }
                let text = out.error_text(req.kind);
                note = out.note();
                replaced = out.replaced;
                trashed_originals = out.trashed_originals;
                errors = out.errors;
                (text, created)
            } else {
                // What's new in the destination afterwards: for Ctrl+Z (copies) and for selecting what a paste brought.
                let before = match (&req.dest, req.kind) {
                    (Some(d), OpKind::Copy | OpKind::Move) => Some(names(d)),
                    _ => None,
                };
                let error = platform::run_file_op(&req, hwnd).err();
                if req.kind == OpKind::Move {
                    // Drive-managed folder icons follow folders Yile moved (even if only some of them made it).
                    if let Some(d) = &req.dest {
                        for src in &req.sources {
                            if let Some(name) = src.file_name() {
                                let to = d.join(name);
                                if !src.exists() && to.is_dir() {
                                    crate::foldericons::follow_move(src, &to);
                                }
                            }
                        }
                    }
                }
                let created = match (&req.dest, before) {
                    (Some(d), Some(b)) => names(d).difference(&b).map(|n| d.join(n)).collect(),
                    _ => Vec::new(),
                };
                (error, created)
            };
            if let Some(p) = &progress {
                p.finished.store(true, std::sync::atomic::Ordering::Relaxed);
                if req.kind == OpKind::Shred && p.cancelled() {
                    cancelled = true;
                }
                p.set_phase(crate::progress::phase::DONE);
            }
            // Folders this changed: their loose-files marks (the sidebar's too) are checked again now.
            let mut touched: HashSet<std::path::PathBuf> = req.sources.iter().filter_map(|p| p.parent().map(|d| d.to_path_buf())).collect();
            touched.extend(req.dest.clone());
            for dir in &touched {
                crate::loose::recheck(dir);
            }
            let _ = tx.send(OpResult { request: req, error, created, cancelled, moved, job, errors, note, replaced, trashed_originals });
            wake();
        });
    }

    /// Session, settings, sidebar and folder views to disk (closing, or going on in the background).
    fn save_all(&mut self) {
        self.save_session(true);
        // Only what this window changed is written (merged into the files as they are now): an older, unchanged
        // copy here mustn't undo another window's newer settings.
        if self.settings_sync.differs(&self.settings) {
            self.save_settings();
        }
        if self.sidebar_changed {
            self.sidebar.save();
        }
        if self.views_sync.differs(&self.view_mem) {
            self.save_views();
        }
    }

    /// Writes this window's setting changes, keeping other windows' changes; takes theirs over too.
    fn save_settings(&mut self) {
        if let Some(merged) = self.settings_sync.save(&self.settings) {
            self.settings = merged;
            self.settings_pulled = true;
        }
    }

    fn save_views(&mut self) {
        if let Some(merged) = self.views_sync.save(&self.view_mem) {
            self.view_mem = merged;
        }
    }

    /// Settings, folder views and tile shapes another Yile window saved: taken over here (about once a second).
    /// Settings wait while this window's own Settings panel is open, so they never change under your hands.
    fn pull_shared(&mut self, ctx: &Context, now: Instant) {
        if now.duration_since(self.synced_checked) < Duration::from_secs(1) {
            return;
        }
        self.synced_checked = now;
        if !self.show_settings {
            if let Some(s) = self.settings_sync.pull(&self.settings) {
                self.settings = s;
                self.settings_pulled = true;
            }
        }
        if let Some(v) = self.views_sync.pull(&self.view_mem) {
            self.view_mem = v;
        }
        if let Some(t) = self.tiles_sync.pull(&self.tile_mem) {
            self.tile_mem = t;
        }
        if std::mem::take(&mut self.settings_pulled) {
            self.apply_settings(ctx);
        }
    }

    /// Puts the current settings into effect (theme, fonts, paths...): after a change in the Settings panel, or when another
    /// window changed them.
    fn apply_settings(&mut self, ctx: &Context) {
        ui::tint::set(self.settings.accent, self.settings.archive_color);
        ui::theme::apply(ctx, self.settings.theme);
        ui::util::set_ellipsis(self.settings.ellipsis);
        ui::menus::set_new_default(&self.settings.new_file_template);
        ui::menus::set_own_trash(self.settings.use_yile_trash);
        archive::configure(&self.settings.sevenzip_path);
        self.thumbs.set_on_drive(self.settings.thumb_cache_on_drive);
        places::set_home(&self.settings.home_path);
        crate::specialfolders::refresh(self.settings.special_folder_icons);
        ui::fileicon::set_tint(self.settings.tint_folder_icons);
        let home = places::home_dir();
        if let Some(p) = self.places.iter_mut().find(|p| p.kind == places::PlaceKind::Home) {
            p.path = home.clone();
        }
        if self.sidebar.set_home(&home) {
            self.sidebar_changed = true;
        }
    }

    /// "Still running, quit?" when the window is closed during file operations.
    fn quit_dialog(&mut self, ctx: &Context) {
        let running: Vec<&crate::jobs::Job> = self.jobs.local_running().collect();
        if running.is_empty() {
            // They finished while the question was up: just close.
            self.quit_ask = false;
            self.quit_ok = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let waiting = running.iter().any(|j| j.progress.phase() == crate::progress::phase::CONFLICTS);
        let n = running.len();
        let mut choice = None;
        egui::Modal::new(egui::Id::new("yile_quit_ask")).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.heading(if n == 1 { "A file operation is still running" } else { "File operations are still running" });
            ui.add_space(4.0);
            for j in &running {
                let (a, b, c) = j.title_parts();
                ui.label(format!("• {a}{b}{c}"));
            }
            ui.add_space(4.0);
            ui.label(egui::RichText::new("Finish in background: this window closes, Yile carries on without it and quits by itself when it's done.").weak().small());
            if waiting {
                ui.label(egui::RichText::new("One is waiting for you: in the background, names that already exist are kept side by side (Keep both), nothing is overwritten.").weak().small());
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Finish in background").clicked() {
                    choice = Some(0);
                }
                if ui.button(if n == 1 { "Cancel it and quit" } else { "Cancel them and quit" }).on_hover_text("What's already done stays").clicked() {
                    choice = Some(1);
                }
                if ui.button("Don't quit").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    choice = Some(2);
                }
            });
        });
        match choice {
            Some(0) => self.go_background(ctx),
            Some(1) => {
                // on_exit cancels them and waits a moment for the part files to be cleaned up.
                self.quit_ask = false;
                self.quit_ok = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Some(_) => self.quit_ask = false,
            None => {}
        }
    }

    /// Hides the window and lets the running jobs finish; the process quits by itself afterwards.
    fn go_background(&mut self, ctx: &Context) {
        self.quit_ask = false;
        self.save_all();
        crate::jobs::set_background();
        crate::instance::go_background();
        // The jobs and their results go to the reporter: other Yile windows show them (jobs_bg).
        let seeds: Vec<crate::jobs_bg::Seed> = self
            .jobs
            .local_running()
            .map(|j| crate::jobs_bg::Seed { id: j.id, kind: j.kind, what: j.what.clone(), dest: j.dest.clone(), progress: j.progress.clone() })
            .collect();
        let (_, no_ops) = channel();
        let ops = std::mem::replace(&mut self.op_rx, no_ops);
        let (_, no_jobs) = channel();
        let others = std::mem::replace(&mut self.job_rx, no_jobs);
        // Wayland can't hide a window: there it closes for good, and main() waits for the jobs instead of quitting.
        if cfg!(windows) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        } else {
            self.quit_ok = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        let _ = std::thread::Builder::new().name("yile-background".into()).spawn(move || crate::jobs_bg::run_background(seeds, ops, others));
    }

    fn snapshot(&self) -> Session {
        Session { tabs: self.ws.snapshot(), active_tab: self.ws.active, window: self.window, sidebar_width: self.sidebar_width, split_ratio: self.split_ratio }
    }

    fn save_session(&mut self, force: bool) {
        if self.ephemeral {
            return;
        }
        let json = self.snapshot().to_json();
        if force || json != self.saved_session {
            Session::save_json(&json);
            self.saved_session = json;
        }
    }

    // ---- per-frame plumbing -----------------------------------------------------------------------------------

    fn poll(&mut self, ctx: &Context) {
        let now = Instant::now();
        self.pull_shared(ctx, now);
        // Another Yile window changed the sidebar (a bookmark added, a group renamed...): show it here as well.
        if now.duration_since(self.sidebar_checked) > Duration::from_secs(1) && !self.sidebar_changed && self.side_drag.is_none() {
            self.sidebar_checked = now;
            let stamp = sidebar_file_stamp();
            if stamp.is_some() && stamp != self.sidebar_stamp {
                // Only if it could be read: showing (and later saving) the default sidebar instead would wipe out yours.
                // Being written this very moment: the next look, a second from now, gets it.
                if let Some(cfg) = SidebarCfg::reload() {
                    self.sidebar_stamp = stamp;
                    self.sidebar = cfg;
                }
            }
        }
        // Animated pictures were found: listings grouped by media type sort them into their own group.
        if crate::animated::take_changed() {
            for tab in self.ws.tabs.iter_mut() {
                for p in tab.panes.iter_mut() {
                    if p.view.group == crate::model::view::GroupBy::MediaType {
                        p.dirty = true;
                    }
                }
            }
        }
        while let Ok(ev) = self.scan_rx.try_recv() {
            let id = match &ev {
                ScanEvent::Chunk { pane, .. } | ScanEvent::Done { pane, .. } => *pane,
            };
            let sc = self.scanner.clone();
            if let Some(p) = self.ws.find_pane(id) {
                p.handle_scan(ev, &sc);
            }
        }
        let mut changed: HashSet<PathBuf> = HashSet::new();
        while let Ok(p) = self.watcher.rx.try_recv() {
            changed.insert(p);
        }
        if !changed.is_empty() {
            let trash_changed = changed.iter().any(|d| trash::is_trash_dir(d));
            let everything = changed.contains(std::path::Path::new(""));
            for p in self.ws.tab_mut().panes.iter_mut() {
                if everything || changed.contains(&p.dir) || (trash_changed && trash::is_all(&p.dir)) {
                    p.mark_changed(now);
                }
            }
        }
        while let Ok((text, is_err, done)) = self.note_rx.try_recv() {
            if done {
                self.ops_running = self.ops_running.saturating_sub(1);
            }
            self.sel_size.forget();
            self.toast(text, is_err);
            for p in self.ws.tab_mut().panes.iter_mut() {
                p.mark_changed(now);
            }
        }
        while let Ok(r) = self.op_rx.try_recv() {
            self.ops_running = self.ops_running.saturating_sub(1);
            self.sel_size.forget();
            if let Some(i) = self.followups.iter().position(|(key, _)| *key == r.request.sources) {
                let (_, next) = self.followups.remove(i);
                if r.error.is_none() && !r.cancelled {
                    self.spawn_op(next);
                }
            }
            if r.request.kind == OpKind::Shred {
                self.shreds.retain(|p| !p.finished.load(std::sync::atomic::Ordering::Relaxed));
            }
            // Files that were staged out of 7-Zip / a browser drop: the staging folder is empty once moved.
            if let Some(stage) = r.request.sources.first().and_then(|p| p.parent()).filter(|d| is_staging(d)) {
                let _ = std::fs::remove_dir_all(stage);
            }
            // Copies and moves you started (not Ctrl+Z putting things back), even if they stopped partway.
            if r.request.record && (matches!(r.request.kind, OpKind::Copy | OpKind::Move) || r.request.kind.is_archive_op()) {
                if let Some(dest) = r.request.dest.clone() {
                    // A copy leaves the originals where they were: the folder they came from keeps them selected.
                    let source_dir = r.request.sources.first().and_then(|p| p.parent()).filter(|_| r.request.kind == OpKind::Copy).map(std::path::Path::to_path_buf);
                    self.reveal_pasted(&dest, &r.created, source_dir.as_deref());
                }
            }
            if r.error.is_none() && r.request.kind == OpKind::Merge {
                self.ws.pane_mut().pending_select = r.request.dest.as_ref().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned());
            }
            // The copy engine carries on past errors: what did arrive can still be undone.
            let partly = r.moved.as_ref().is_some_and(|m| !m.is_empty()) || !r.trashed_originals.is_empty() || ((matches!(r.request.kind, OpKind::Copy | OpKind::YileTrash) || r.request.kind.is_archive_op()) && !r.created.is_empty());
            if (r.error.is_some() || r.cancelled) && partly {
                self.record_undo(&r);
            }
            // A job in the jobs window: it shows how it ended there. Toasts only for ones the button never showed
            // (quick ones), and for errors.
            let mut shown_in_jobs = false;
            if let Some(id) = r.job {
                shown_in_jobs = self.jobs.finish(id, crate::jobs_bg::end_of(&r));
            }
            if r.cancelled {
                if !shown_in_jobs {
                    let verb = match r.request.kind {
                        OpKind::Move => "Move",
                        OpKind::Shred => "Shredding",
                        OpKind::Extract | OpKind::ExtractToFolder => "Extracting",
                        OpKind::CompressZip | OpKind::Compress7z => "Compressing",
                        _ => "Copy",
                    };
                    self.op_note(format!("{verb} cancelled. What was already done stays."));
                }
                for p in self.ws.tab_mut().panes.iter_mut() {
                    p.mark_changed(now);
                }
                continue;
            }
            match r.error {
                Some(e) => self.toast(e, true),
                None => {
                    self.record_undo(&r);
                    let n = r.request.sources.len();
                    let msg = match r.request.kind {
                        OpKind::Copy => format!("Copied {n} item(s)"),
                        OpKind::Move => format!("Moved {n} item(s)"),
                        OpKind::Trash => format!("Moved {n} item(s) to the Recycle Bin"),
                        OpKind::Delete => format!("Deleted {n} item(s)"),
                        OpKind::Restore | OpKind::TrashRestore => format!("Restored {n} item(s)"),
                        OpKind::YileTrash => format!("Moved {n} item(s) to the trash"),
                        OpKind::TrashPurge => format!("Deleted {n} item(s)"),
                        OpKind::Shred => format!("Shredded {n} item(s)"),
                        OpKind::Merge => "Folders merged".to_owned(),
                        OpKind::Extract | OpKind::ExtractToFolder => format!("Extracted {n} archive(s)"),
                        OpKind::CompressZip | OpKind::Compress7z => format!("Compressed {n} item(s) to {}", r.created.first().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()),
                    };
                    if !shown_in_jobs {
                        let msg = match &r.note {
                            Some(note) => format!("{msg}  ·  {note}"),
                            None => msg,
                        };
                        self.op_note(msg);
                    }
                }
            }
            for p in self.ws.tab_mut().panes.iter_mut() {
                p.mark_changed(now);
            }
        }
        while let Ok(cmd) = self.taken_rx.try_recv() {
            self.exec(ctx, cmd);
        }
        while let Ok((id, end)) = self.job_rx.try_recv() {
            let failed = !end.errors.is_empty();
            let text = end.text.clone();
            let cancelled = end.cancelled;
            // Toast only when the button never showed it (a quick one), or when it failed.
            if (!self.jobs.finish(id, end) || failed) && !cancelled {
                if failed {
                    self.toast(text, true);
                } else if !text.is_empty() {
                    self.op_note(text);
                }
            }
            for p in self.ws.tab_mut().panes.iter_mut() {
                p.mark_changed(now);
            }
        }
        // Jobs that closed Yile windows finish in the background: listed here too (once a second, one small folder).
        if self.settings.copy_engine && now.duration_since(self.bg_checked) >= Duration::from_secs(1) {
            self.bg_checked = now;
            self.jobs.sync_remote(crate::jobs_bg::read_others());
        }
        // "Automatically show for conflicts": a job that waits for you opens the window (once per job).
        if self.jobs.take_new_attention() && self.settings.jobs_auto_show {
            self.jobs.open_for_conflicts();
        }
        while let Ok((d, t)) = self.drives_rx.try_recv() {
            self.drives = d;
            trash::set_known(&t);
            self.trash_dirs = t;
            self.drives_busy = false;
        }
        // Windows: the Open with window (on its own thread) couldn't be shown.
        if let Some(e) = platform::take_background_error() {
            self.toast(e, true);
        }
        // Linux: a drive was mounted (open it) or unmounted; either way the list changed.
        if let Some(result) = platform::take_mount_result() {
            self.drives_at = now.checked_sub(Duration::from_secs(60)).unwrap_or(self.drives_at);
            match result {
                Ok(path) if !path.as_os_str().is_empty() => self.nav(path),
                Ok(_) => {}
                Err(e) => self.toast(e, true),
            }
        }
        // Drives plugged in or removed: Windows says so through a bit mask that's free to ask for (no disk is touched), so
        // check it every second and refresh at once; the full refresh (free space, labels) otherwise runs only now and
        // then, so sleeping drives are left alone.
        if DRIVES_CHANGED.swap(false, std::sync::atomic::Ordering::Relaxed) {
            self.drives_at = now.checked_sub(Duration::from_secs(600)).unwrap_or(self.drives_at);
        }
        if !self.drives_busy && now.duration_since(self.drives_at) > platform::DRIVES_REFRESH {
            self.drives_busy = true;
            self.drives_at = now;
            let (tx, wake) = (self.drives_tx.clone(), self.wake.clone());
            let _ = std::thread::spawn(move || {
                let drives = platform::list_drives();
                let roots: Vec<PathBuf> = drives.iter().map(|d| d.path.clone()).collect();
                let _ = tx.send((drives, trash::existing_trash_dirs(&roots)));
                wake();
            });
        }
        self.thumbs.poll(ctx);
        crate::colorrules::set_on_screen(&self.ws.tab().panes.iter().map(|p| p.dir.as_path()).collect::<Vec<_>>());
        crate::foldericons::poll(ctx);
        // Templates are read by a background thread (only when one of the folders changed), never here.
        while let Ok(v) = self.templates_rx.try_recv() {
            self.templates = v;
        }
        self.sync_views();
        crate::workspace::pane::SEARCH_SUBFOLDERS_DEFAULT.store(self.settings.search_subfolders, std::sync::atomic::Ordering::Relaxed);
        let sc = self.scanner.clone();
        let mut timer = !self.shreds.is_empty() || self.jobs.any_running();
        for p in self.ws.tab_mut().panes.iter_mut() {
            p.tick(&sc, now);
            timer |= p.needs_timer();
        }
        if timer {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        ctx.request_repaint_after(Duration::from_secs(6));
        let mut wanted: HashSet<PathBuf> = self.ws.tab().panes.iter().map(|p| p.dir.clone()).collect();
        // The combined trash has no folder of its own: watch every drive's trash for it.
        // (Inside an archive there's nothing to watch.)
        wanted.retain(|d| !crate::archfs::is_place(d));
        if wanted.remove(&trash::all_path()) {
            wanted.extend(trash::all_dirs());
        }
        self.watcher.sync(&wanted);
        self.clip_has_files = platform::clipboard_has_files();
    }

    fn track_window(&mut self, ctx: &Context) {
        let (outer, inner, maximized, minimized) = ctx.input(|i| {
            let v = i.viewport();
            (v.outer_rect, v.inner_rect, v.maximized.unwrap_or(false), v.minimized.unwrap_or(false))
        });
        if minimized {
            return;
        }
        if let (Some(o), Some(i)) = (outer, inner) {
            if maximized {
                if let Some(w) = self.window.as_mut() {
                    w.maximized = true;
                } else {
                    self.window = Some(WindowState { x: o.min.x, y: o.min.y, w: i.width(), h: i.height(), maximized: true });
                }
            } else if o.min.x > -10000.0 && o.min.y > -10000.0 {
                self.window = Some(WindowState { x: o.min.x, y: o.min.y, w: i.width(), h: i.height(), maximized: false });
            }
        }
        let title = format!("{} — Yile", self.ws.tab().title());
        if title != self.last_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.last_title = title;
        }
    }

    // ---- keyboard ---------------------------------------------------------------------------------------------

    fn keys(&mut self, ctx: &Context, cmds: &mut Vec<Cmd>) {
        // Esc closes an open menu first (and does nothing else). Yile's own Esc handling used to take the key, so the
        // menu stayed open, the selection was cleared instead, and the next right-click only closed the menu.
        if egui::Popup::is_any_open(ctx) && take_key(ctx, Key::Escape).is_some() {
            egui::Popup::close_all(ctx);
            return;
        }
        if self.ws.pane().rename.is_some() && ctx.input(|i| i.key_pressed(Key::Escape)) {
            let r = self.ws.pane_mut().rename.take();
            self.discard_fresh_item(r.map(|r| r.original));
            return;
        }
        if self.show_settings && self.confirm.is_none() && !self.jobs.open {
            ui::settings_panel::keys(ctx, &mut self.show_settings, &mut self.settings_panel);
            return;
        }
        if self.confirm.is_some() || ctx.egui_wants_keyboard_input() {
            return;
        }
        // Settings is open: Delete, Ctrl+V and the like must not reach the files behind it.
        if self.show_settings {
            return;
        }
        let now = Instant::now();
        let (copy_ev, cut_ev, paste_ev) = ctx.input(|i| {
            (
                i.events.iter().any(|e| matches!(e, Event::Copy)),
                i.events.iter().any(|e| matches!(e, Event::Cut)),
                i.events.iter().any(|e| matches!(e, Event::Paste(_))),
            )
        });
        let mut copy = copy_ev;
        let mut cut = cut_ev;
        let mut paste = paste_ev || platform::paste_key_edge();
        let active_tab = self.ws.active;

        if let Some(m) = take_key(ctx, Key::C) {
            if m.command && m.shift {
                cmds.push(Cmd::CopyPath(self.ws.pane().selected_paths()));
            } else if m.command {
                copy = true;
            }
        }
        // Ctrl+Z undoes; Ctrl+Y, or Ctrl+Shift+Z as in many programs, redoes.
        match take_key(ctx, Key::Z) {
            Some(m) if m.command && !m.shift => cmds.push(Cmd::Undo),
            Some(m) if m.command && m.shift => cmds.push(Cmd::Redo),
            _ => {}
        }
        if take_key(ctx, Key::Y).is_some_and(|m| m.command) {
            cmds.push(Cmd::Redo);
        }
        if take_key(ctx, Key::X).is_some_and(|m| m.command) {
            cut = true;
        }
        if take_key(ctx, Key::V).is_some_and(|m| m.command) {
            paste = true;
        }
        if cut {
            cmds.push(Cmd::Cut);
        } else if copy {
            cmds.push(Cmd::Copy);
        }
        if paste {
            cmds.push(Cmd::Paste);
        }
        if let Some(m) = take_key(ctx, Key::T) {
            if m.command && m.shift {
                cmds.push(Cmd::ReopenTab);
            } else if m.command {
                cmds.push(Cmd::NewTab);
            }
        }
        if let Some(m) = take_key(ctx, Key::W) {
            if m.command {
                cmds.push(Cmd::CloseTab(active_tab));
            }
        }
        if let Some(m) = take_key(ctx, Key::Tab) {
            if m.command {
                cmds.push(if m.shift { Cmd::PrevTab } else { Cmd::NextTab });
            }
        }
        for (i, key) in [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9].into_iter().enumerate() {
            if let Some(m) = take_key(ctx, key) {
                if m.alt && i < self.ws.tabs.len() {
                    cmds.push(Cmd::SelectTab(i));
                } else if m.command && i < 3 {
                    cmds.push(Cmd::SetView(crate::model::ViewMode::ALL[i]));
                }
            }
        }
        if take_key(ctx, Key::L).is_some_and(|m| m.command) || take_key(ctx, Key::F4).is_some() || take_key(ctx, Key::D).is_some_and(|m| m.alt) {
            cmds.push(Cmd::FocusPath);
        }
        if take_key(ctx, Key::F).is_some_and(|m| m.command) {
            cmds.push(Cmd::FocusFilter);
        }
        if take_key(ctx, Key::H).is_some_and(|m| m.command) {
            cmds.push(Cmd::ToggleHidden);
        }
        if take_key(ctx, Key::A).is_some_and(|m| m.command) {
            cmds.push(Cmd::SelectAll);
        }
        // Shift+N: the folder on screen in a new window (an "oh wait" look that leaves this one alone). Not while a
        // name is being typed for jump-to-file, so a capital N in the middle of one still jumps.
        let mut new_window_key = false;
        if let Some(m) = take_key(ctx, Key::N) {
            if m.command {
                cmds.push(if m.shift { Cmd::NewFolder } else { self.default_new_file() });
            } else if m.shift && !m.alt && !self.ws.pane().typing_ahead(now) {
                new_window_key = true;
                cmds.push(Cmd::OpenInNewWindow(self.ws.pane().dir.clone()));
            }
        }
        if take_key(ctx, Key::R).is_some_and(|m| m.command) || take_key(ctx, Key::F5).is_some() {
            cmds.push(Cmd::Refresh);
        }
        if let Some(m) = take_key(ctx, Key::F2) {
            cmds.push(if m.shift { Cmd::BatchRename } else { Cmd::Rename });
        }
        if take_key(ctx, Key::F3).is_some() {
            cmds.push(Cmd::ToggleSplit);
        }
        if take_key(ctx, Key::F6).is_some() {
            cmds.push(Cmd::SwitchPane);
        }
        if let Some(m) = take_key(ctx, Key::F10) {
            if m.shift {
                cmds.push(Cmd::NativeMenu(self.ws.pane().selected_paths()));
            }
        }
        if let Some(m) = take_key(ctx, Key::Delete) {
            cmds.push(if m.shift && m.command { Cmd::Shred } else if m.shift { Cmd::Delete } else { Cmd::Trash });
        }
        if let Some(m) = take_key(ctx, Key::Backspace) {
            if !m.command && !m.alt {
                cmds.push(Cmd::Up);
            }
        }
        if let Some(m) = take_key(ctx, Key::Enter) {
            if m.alt {
                cmds.push(Cmd::Properties(self.ws.pane().selected_paths()));
            } else {
                cmds.push(Cmd::OpenSelection { new_tab: m.command });
            }
        }
        if take_key(ctx, Key::Escape).is_some() {
            if self.drag.take().is_some() {
            } else if self.crumb_menu.take().is_some() {
            } else if !self.ws.pane().filter.is_empty() {
                cmds.push(Cmd::ClearFilter);
            } else {
                cmds.push(Cmd::SelectNone);
            }
        }

        let icons = self.ws.pane().view.mode == crate::model::ViewMode::Icons;
        let list = self.ws.pane().view.mode == crate::model::ViewMode::List;
        let nav_keys = [
            (Key::ArrowUp, Step::Up),
            (Key::ArrowDown, Step::Down),
            (Key::ArrowLeft, Step::Prev),
            (Key::ArrowRight, Step::Next),
            (Key::Home, Step::Home),
            (Key::End, Step::End),
            // Page Up / Page Down go all the way to the top / bottom, like Home / End.
            (Key::PageUp, Step::Home),
            (Key::PageDown, Step::End),
        ];
        for (key, step) in nav_keys {
            if let Some(m) = take_key(ctx, key) {
                if m.alt {
                    match key {
                        Key::ArrowLeft => cmds.push(Cmd::Back),
                        Key::ArrowRight => cmds.push(Cmd::Forward),
                        Key::ArrowUp => cmds.push(Cmd::Up),
                        _ => {}
                    }
                } else if matches!(step, Step::Prev | Step::Next) && !icons && !list {
                    // Left/Right only move in the icon grid.
                } else {
                    self.ws.pane_mut().step_cursor(step, m.shift, m.command);
                }
            }
        }
        if let Some(m) = take_key(ctx, Key::Space) {
            if m.command {
                if let Some(c) = self.ws.pane().cursor.clone() {
                    self.ws.pane_mut().toggle(&c);
                }
            }
        }
        let typed: String = ctx.input(|i| {
            if i.modifiers.command || i.modifiers.alt {
                return String::new();
            }
            i.events.iter().filter_map(|e| if let Event::Text(t) = e { Some(t.as_str()) } else { None }).collect()
        });
        if !new_window_key && !typed.is_empty() && typed.chars().all(|c| !c.is_control()) && self.ws.pane().rename.is_none() {
            self.ws.pane_mut().type_ahead(&typed, now);
        }
    }

    // ---- drag and drop ----------------------------------------------------------------------------------------

    fn process_drag(&mut self, ctx: &Context, cmds: &mut Vec<Cmd>) {
        let mods = ctx.input(|i| i.modifiers);
        // An internal drag can't survive Yile losing focus: another window took the mouse (and its release).
        if self.drag.as_ref().is_some_and(|d| d.ext_pos.is_none()) && ctx.input(|i| i.viewport().focused == Some(false)) {
            self.drag = None;
        }
        if let Some(d) = &self.drag {
            if d.ext_pos.is_some() {
                // Files coming from another app: the OS drives this drag, we only show where it would land.
                let (ctrl, shift) = d.ext_keys;
                let default_copy = match &d.hover {
                    Some(DropTarget::Folder(dest)) => d.paths.is_empty() || self.cross_drive_copies(&d.from_dir, dest),
                    _ => false,
                };
                // Holding Shift/Ctrl changes the action, and the label says what will really happen. A link is
                // downloaded unless Ctrl is held (then it's saved as a shortcut), whatever the folder.
                let copy = if d.url { ctrl } else if ctrl { true } else if shift { false } else { default_copy };
                match &d.hover {
                    Some(DropTarget::Folder(_)) => platform::ext_drag_set_effect(default_copy),
                    // Started with the files, never moved: the source app must not delete them afterwards.
                    Some(DropTarget::Launch(_)) => platform::ext_drag_set_launch(true),
                    _ => platform::ext_drag_set_launch(false),
                }
                dialogs::drag_ghost(ctx, d, copy);
                ctx.request_repaint();
                return;
            }
        }
        if let Some(d) = &self.drag {
            let inside = ctx.input(|i| i.pointer.latest_pos().is_some_and(|p| i.content_rect().contains(p)));
            if !inside && self.settings.native_drag_out && !crate::archfs::is_place(&d.from_dir) && ctx.input(|i| i.pointer.primary_down()) {
                // Windows' drag loop blocks this thread, so whatever was on screen stays frozen until the drop.
                // Draw one frame without the label first, so it isn't left stuck at the window's edge.
                if !self.drag_out_armed {
                    self.drag_out_armed = true;
                    ctx.request_repaint();
                    return;
                }
                self.drag_out_armed = false;
                let label = dialogs::drag_items_label(d);
                let flipped = d.flipped;
                let accent = ui::theme::accent(ctx.global_style().visuals.dark_mode);
                let paths = d.paths.clone();
                self.drag = None;
                platform::set_drag_toggle(self.settings.drag_toggle.mode());
                // Where the drag started (on the file, inside the window), in client pixels.
                let (inside_pos, ppp) = ctx.input(|i| (i.pointer.press_origin().unwrap_or(i.content_rect().center()), i.pixels_per_point()));
                let outcome = platform::native_drag(self.hwnd, &paths, &label, [accent.r(), accent.g(), accent.b()], flipped);
                // Windows' drag loop ate the button release: tell egui, or the next drag needs a click first.
                platform::release_stuck_left_button(self.hwnd, (inside_pos.x * ppp) as i32, (inside_pos.y * ppp) as i32);
                ctx.request_repaint();
                match outcome {
                    Ok(DragOutcome::Cancelled) => {}
                    Ok(_) => {
                        let now = Instant::now();
                        for p in self.ws.tab_mut().panes.iter_mut() {
                            p.mark_changed(now);
                        }
                    }
                    Err(e) => self.toast(e, true),
                }
                return;
            }
            self.drag_out_armed = false;
            let from_dir = d.from_dir.clone();
            let copy = match &d.hover {
                Some(DropTarget::Folder(dest)) => self.drop_is_copy(&from_dir, dest, mods) != d.flipped,
                _ => false,
            };
            dialogs::drag_ghost(ctx, d, copy);
            ctx.request_repaint();
        }
        let released = ctx.input(|i| i.pointer.any_released() || !i.pointer.primary_down());
        if released {
            if let Some(d) = self.drag.take() {
                match d.hover {
                    Some(DropTarget::Folder(dest)) => {
                        if self.settings.ask_on_drop {
                            let pos = ctx.input(|i| i.pointer.latest_pos()).unwrap_or_default();
                            self.drop_menu = Some(DropMenu { paths: d.paths, dest, pos, opened: ctx.cumulative_pass_nr() });
                        } else {
                            let copy = self.drop_is_copy(&d.from_dir, &dest, mods) != d.flipped;
                            cmds.push(Cmd::DropOn { paths: d.paths, dest, copy });
                        }
                    }
                    Some(DropTarget::Section(si)) => {
                        for p in d.paths {
                            cmds.push(Cmd::SideAddFolder(si, p));
                        }
                    }
                    Some(DropTarget::Trash) => cmds.push(Cmd::TrashPaths(d.paths)),
                    Some(DropTarget::Launch(target)) => cmds.push(Cmd::LaunchWith { target, args: paths_as_args(&d.paths) }),
                    None => {}
                }
            }
        }
    }

    /// Explorer's rule: Ctrl copies, Shift moves, otherwise move within a drive and copy across drives (or always
    /// move, if set).
    fn drop_is_copy(&self, from: &std::path::Path, dest: &std::path::Path, m: Modifiers) -> bool {
        if m.command {
            true
        } else if m.shift {
            // (Out of an archive it's always a copy.)
            crate::archfs::is_place(from)
        } else {
            self.cross_drive_copies(from, dest)
        }
    }

    /// A plain drop copies: to another drive, unless Settings says always move.
    fn cross_drive_copies(&self, from: &std::path::Path, dest: &std::path::Path) -> bool {
        crate::archfs::is_place(from) || self.settings.drop_default == crate::settings::DropDefault::Windows && drive_key(from) != drive_key(dest)
    }

    /// Files dragged in from other applications (Explorer, 7-Zip, a browser...): hover feedback and the drop itself.
    fn external_events(&mut self, ctx: &Context, cmds: &mut Vec<Cmd>) {
        use crate::platform::ExtEvent;
        let ppp = ctx.pixels_per_point().max(0.5);
        let parent_of = |paths: &[PathBuf]| paths.first().and_then(|p| p.parent()).map(|p| p.to_path_buf()).unwrap_or_default();
        for ev in platform::ext_drag_take() {
            // Files coming in from another program: Settings makes way, so you see where they'd land.
            if !matches!(ev, ExtEvent::Left) {
                self.show_settings = false;
            }
            match ev {
                ExtEvent::Hover(info) => {
                    let pos = egui::pos2(info.client_px.0 / ppp, info.client_px.1 / ppp);
                    let from_dir = parent_of(&info.paths);
                    match self.drag.as_mut() {
                        Some(d) if d.ext_pos.is_some() => {
                            d.ext_pos = Some(pos);
                            d.ext_keys = (info.ctrl, info.shift);
                            d.url = info.is_url;
                            if !info.paths.is_empty() {
                                d.paths = info.paths;
                                d.from_dir = from_dir;
                            }
                        }
                        // No drag yet, or a leftover internal one: an internal drag can be stuck "in progress" when another
                        // program took the mouse release (double-clicking an archive opens 7-Zip on top of Yile). Its
                        // pointer is frozen where the mouse last was inside Yile, so an outside drag must replace it, or
                        // the drop would land in that pane instead of where it is aimed.
                        _ => {
                            self.drag = Some(DragState { paths: info.paths, from_dir, ext_pos: Some(pos), ext_keys: (info.ctrl, info.shift), url: info.is_url, hover: None, flipped: false });
                        }
                    }
                }
                ExtEvent::Left => {
                    if self.drag.as_ref().is_some_and(|d| d.ext_pos.is_some()) {
                        self.drag = None;
                    }
                }
                ExtEvent::Dropped(info) => {
                    let pos = egui::pos2(info.client_px.0 / ppp, info.client_px.1 / ppp);
                    // Only a target worked out from this outside drag's own position counts.
                    let hover = self.drag.take().filter(|d| d.ext_pos.is_some()).and_then(|d| d.hover);
                    let from_dir = parent_of(&info.paths);
                    match hover {
                        Some(DropTarget::Section(si)) if !info.staged => {
                            for p in info.paths {
                                cmds.push(Cmd::SideAddFolder(si, p));
                            }
                        }
                        Some(DropTarget::Trash) if !info.staged => cmds.push(Cmd::TrashPaths(info.paths)),
                        // Files from 7-Zip or a browser were staged into a temporary folder: the program gets those.
                        Some(DropTarget::Launch(target)) => cmds.push(Cmd::LaunchWith { target, args: paths_as_args(&info.paths) }),
                        other => {
                            let dest = match other {
                                Some(DropTarget::Folder(d)) => d,
                                _ => {
                                    let idx = self.pane_rects.iter().position(|r| r.contains(pos)).unwrap_or(self.ws.tab().active);
                                    self.ws.tab().panes.get(idx).map(|p| p.dir.clone()).unwrap_or_else(|| self.ws.pane().dir.clone())
                                }
                            };
                            // Staged files are already our own copies: moving them out of staging is the copy.
                            let copy = if info.staged { false } else if info.ctrl { true } else if info.shift { false } else { self.cross_drive_copies(&from_dir, &dest) };
                            if self.settings.ask_on_drop {
                                self.drop_menu = Some(DropMenu { paths: info.paths, dest, pos, opened: ctx.cumulative_pass_nr() });
                            } else {
                                cmds.push(Cmd::DropOn { paths: info.paths, dest, copy });
                            }
                        }
                    }
                }
                ExtEvent::DroppedUrl(info, url) => {
                    let pos = egui::pos2(info.client_px.0 / ppp, info.client_px.1 / ppp);
                    let hover = self.drag.take().filter(|d| d.ext_pos.is_some()).and_then(|d| d.hover);
                    // A link dropped onto a program (yt-dlp.exe, a .bat...) is handed to it as is.
                    if let Some(DropTarget::Launch(target)) = hover {
                        cmds.push(Cmd::LaunchWith { target, args: vec![url] });
                        continue;
                    }
                    let dest = match hover {
                        Some(DropTarget::Folder(d)) => d,
                        _ => {
                            let idx = self.pane_rects.iter().position(|r| r.contains(pos)).unwrap_or(self.ws.tab().active);
                            self.ws.tab().panes.get(idx).map(|p| p.dir.clone()).unwrap_or_else(|| self.ws.pane().dir.clone())
                        }
                    };
                    self.handle_url_drop(url, dest, info.ctrl, info.referer.clone());
                }
            }
        }
    }

    /// A link dropped from a browser: download it (curl.exe), or with Ctrl keep it as an internet shortcut.
    fn handle_url_drop(&mut self, url: String, dest: PathBuf, keep_link: bool, page: Option<String>) {
        if keep_link {
            match urldrop::make_shortcut(&url, &dest) {
                Ok(p) => {
                    self.toast(format!("Saved link as {}", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), false);
                    let now = Instant::now();
                    for p in self.ws.tab_mut().panes.iter_mut() {
                        p.mark_changed(now);
                    }
                }
                Err(e) => self.toast(e, true),
            }
            return;
        }
        if !self.settings.allow_url_drops {
            self.toast("Downloading dropped links is turned off in Settings.", true);
            return;
        }
        if self.settings.copy_engine {
            // A job in the jobs window (the button only shows if it takes longer than a moment).
            let p = Arc::new(Progress::new("Downloading"));
            let name = urldrop::file_name_from_url(&url);
            let id = self.jobs.add(crate::jobs::JobKind::Download, p.clone(), Arc::default(), &[PathBuf::from(name)], Some(dest.clone()));
            let (tx, wake) = (self.job_tx.clone(), self.wake.clone());
            let _ = std::thread::Builder::new().name("yile-download".into()).spawn(move || {
                let r = urldrop::download_with(&url, &dest, page.as_deref(), Some(&p));
                p.set_phase(crate::progress::phase::DONE);
                let end = match r {
                    Ok(path) => crate::jobs::JobEnd { text: format!("Downloaded {}", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), cancelled: false, errors: vec![] },
                    Err(_) if p.cancelled() => crate::jobs::JobEnd { text: "Cancelled.".into(), cancelled: true, errors: vec![] },
                    Err(e) => crate::jobs::JobEnd { text: format!("Download failed: {e}"), cancelled: false, errors: vec![(PathBuf::from(&url), e)] },
                };
                let _ = tx.send((id, end));
                wake();
            });
            return;
        }
        self.ops_running += 1;
        self.toast("Downloading…", false);
        let (tx, wake) = (self.note_tx.clone(), self.wake.clone());
        let _ = std::thread::Builder::new().name("yile-download".into()).spawn(move || {
            let msg = match urldrop::download(&url, &dest, page.as_deref()) {
                Ok(p) => (format!("Downloaded {}", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), false, true),
                Err(e) => (format!("Download failed: {e}"), true, true),
            };
            let _ = tx.send(msg);
            wake();
        });
    }

    fn new_window(&mut self, dir: &std::path::Path) {
        self.new_window_at(dir, None);
    }

    /// Start another Yile window on `dir`, optionally with its top-left corner at a screen point.
    fn new_window_at(&mut self, dir: &std::path::Path, pos: Option<[f32; 2]>) {
        let r = std::env::current_exe().and_then(|exe| {
            let mut command = std::process::Command::new(exe);
            command.arg(dir);
            if let Some([x, y]) = pos {
                command.arg("--pos").arg(format!("{},{}", x.round(), y.round()));
            } else if self.settings.tile_spawn {
                // Snapped to one half of the screen: the new window takes the other half (maximised: maximised).
                if let Some(place) = crate::tile::spawn_place(self.hwnd, true) {
                    command.args(crate::tile::to_args(place));
                }
            }
            command.spawn()
        });
        if let Err(e) = r {
            self.toast(format!("Couldn't open a new window: {e}"), true);
        }
    }

    fn external_drops(&mut self, ctx: &Context, cmds: &mut Vec<Cmd>) {
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        let ptr = ctx.input(|i| i.pointer.latest_pos());
        let idx = ptr.and_then(|p| self.pane_rects.iter().position(|r| r.contains(p))).unwrap_or(self.ws.tab().active);
        let dest = self.ws.tab().panes.get(idx).map(|p| p.dir.clone());
        if hovering {
            self.show_settings = false;
            if let Some(d) = &dest {
                if let Some(r) = self.pane_rects.get(idx) {
                    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("yile_drop_overlay")));
                    p.rect_stroke(r.shrink(3.0), 8.0, egui::Stroke::new(2.0_f32, ui::theme::accent(true)), eframe::egui::StrokeKind::Middle);
                    p.text(r.center_bottom() - egui::vec2(0.0, 30.0), egui::Align2::CENTER_CENTER, format!("Drop to copy into {}", d.display()), egui::FontId::proportional(15.0), egui::Color32::WHITE);
                }
            }
        }
        if let Some(dest) = dest {
            if !dropped.is_empty() {
                cmds.push(Cmd::DropOn { paths: dropped, dest, copy: true });
            }
        }
    }

    // ---- command execution ------------------------------------------------------------------------------------

    fn exec(&mut self, ctx: &Context, cmd: Cmd) {
        let now = Instant::now();
        let Some(cmd) = self.in_archive(cmd) else { return };
        match cmd {
            Cmd::OpenArchive(p) => self.nav(p),
            Cmd::Extract { archives, folder } => {
                let kind = if folder { OpKind::ExtractToFolder } else { OpKind::Extract };
                self.archive_op(kind, archives);
            }
            Cmd::Compress { paths, zip } => self.archive_op(if zip { OpKind::CompressZip } else { OpKind::Compress7z }, paths),
            Cmd::Mount(device) => {
                platform::mount_drive(&device, self.wake.clone());
                self.toast(format!("Mounting {device}…"), false);
            }
            Cmd::SafelyRemove(root) => {
                // Step out of the drive first (and give the folder watcher a moment to let go), or it's busy.
                for p in self.ws.tab_mut().panes.iter_mut() {
                    if p.dir.starts_with(&root) {
                        let _ = p.go(crate::places::home_dir(), &self.scanner, true);
                    }
                }
                let wanted: HashSet<PathBuf> = self.ws.tab().panes.iter().map(|p| p.dir.clone()).collect();
                self.watcher.sync(&wanted);
                platform::eject_drive(&root);
                self.drives_at = Instant::now().checked_sub(Duration::from_secs(600)).unwrap_or(self.drives_at);
            }
            Cmd::ColorRules(drive) => self.open_color_rules(drive.as_deref()),
            Cmd::Unmount(device) => {
                // Step out of the drive first, or it's busy.
                if let Some(drive) = self.drives.iter().find(|d| d.device == device).map(|d| d.path.clone()) {
                    for p in self.ws.tab_mut().panes.iter_mut().filter(|p| p.dir.starts_with(&drive)) {
                        let _ = p.go(crate::places::home_dir(), &self.scanner, true);
                    }
                    let wanted: HashSet<PathBuf> = self.ws.tab().panes.iter().map(|p| p.dir.clone()).collect();
                    self.watcher.sync(&wanted);
                }
                platform::unmount_drive(&device, self.wake.clone());
            }
            Cmd::Open(p) => {
                if p.is_dir() {
                    self.nav(p);
                } else if let Some(dir) = platform::shortcut_folder(&p) {
                    // A shortcut to a folder: go there, like any folder.
                    self.nav(dir);
                } else if self.opens_as_folder(&p) {
                    self.nav(p);
                } else if self.settings.text_in_editor && crate::edit::is_plain_text(&p) {
                    let r = crate::edit::open(&self.settings.text_editor, std::slice::from_ref(&p));
                    self.check(r);
                } else {
                    let r = platform::open_path(&p);
                    self.check(r);
                }
            }
            Cmd::OpenInNewTab(p) => {
                let p = platform::shortcut_folder(&p).unwrap_or(p);
                let view = self.ws.pane().view.clone();
                self.ws.open_tab(p, view, &self.scanner, false);
            }
            Cmd::OpenInOtherPane(p) => {
                if self.ws.tab().panes.len() < 2 {
                    self.exec(ctx, Cmd::ToggleSplit);
                }
                let tab = self.ws.tab_mut();
                let other = 1 - tab.active.min(1);
                if other < tab.panes.len() {
                    let r = tab.panes[other].go(p, &self.scanner, true);
                    self.check(r);
                }
            }
            Cmd::SetWallpaper(picture, monitor) => {
                let tx = self.note_tx.clone();
                let wake = self.wake.clone();
                let name = picture.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                std::thread::spawn(move || {
                    let note = match crate::wallpaper::set(&picture, monitor.as_deref()) {
                        Ok(()) => (format!("Wallpaper set: {name}"), false),
                        Err(e) => (e, true),
                    };
                    let _ = tx.send((note.0, note.1, false));
                    wake();
                });
            }
            Cmd::SetWallpaperFit(fit) => {
                let r = crate::wallpaper::set_fit(fit);
                self.check(r);
            }
            Cmd::OpenWith(p) => {
                let r = platform::open_with(&p);
                self.check(r);
            }
            Cmd::OpenSelection { new_tab } => {
                let items: Vec<(PathBuf, bool)> = self.ws.pane().selected_entries().iter().map(|e| (e.path.clone(), e.is_dir)).collect();
                let dirs: Vec<&(PathBuf, bool)> = items.iter().filter(|i| i.1).collect();
                if items.len() == 1 && dirs.len() == 1 && !new_tab {
                    self.nav(items[0].0.clone());
                } else {
                    if items.len() > 15 {
                        self.toast("That's a lot of items to open at once. Select fewer.", true);
                        return;
                    }
                    let alone = items.len() == 1;
                    for (p, is_dir) in items {
                        if is_dir {
                            self.exec(ctx, Cmd::OpenInNewTab(p));
                        } else if crate::archfs::is_inside(&p) || (alone && self.opens_as_folder(&p)) {
                            self.exec(ctx, Cmd::Open(p));
                        } else {
                            let r = platform::open_path(&p);
                            self.check(r);
                        }
                    }
                }
            }
            Cmd::Navigate(p) => self.nav(p),
            Cmd::NavigateText(s) => {
                let p = clean_path_text(&s);
                if p.is_file() && !self.opens_as_folder(&p) {
                    if let Some(parent) = p.parent().map(|x| x.to_path_buf()) {
                        self.nav(parent);
                        self.ws.pane_mut().pending_select = p.file_name().map(|n| n.to_string_lossy().into_owned());
                    }
                } else {
                    self.nav(p);
                }
            }
            Cmd::Back => {
                let r = self.ws.pane_mut().go_back(&self.scanner);
                self.check(r);
            }
            Cmd::Forward => {
                let r = self.ws.pane_mut().go_forward(&self.scanner);
                self.check(r);
            }
            Cmd::Up if trash::is_all(&self.ws.pane().dir) => {}
            Cmd::Up => {
                let r = self.ws.pane_mut().go_up(&self.scanner);
                self.check(r);
            }
            Cmd::Refresh => self.ws.pane_mut().reload(&self.scanner, true),
            Cmd::Home => self.nav(places::home_dir()),
            Cmd::NewTab => {
                let (dir, view) = (self.ws.pane().dir.clone(), self.ws.pane().view.clone());
                self.ws.open_tab(dir, view, &self.scanner, true);
            }
            Cmd::MoveTab(from, to) => self.ws.move_tab(from, to),
            Cmd::DuplicateTab(i) => {
                if let Some(t) = self.ws.tabs.get(i) {
                    let (dir, view) = (t.pane().dir.clone(), t.pane().view.clone());
                    self.ws.open_tab(dir, view, &self.scanner, true);
                }
            }
            Cmd::CloseTab(i) => {
                if i >= self.ws.tabs.len() {
                    return;
                }
                if self.ws.tabs.len() == 1 {
                    self.save_session(true);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    return;
                }
                let t = self.ws.tabs.remove(i);
                self.ws.closed.push((t.pane().dir.clone(), t.pane().view.clone()));
                if self.ws.closed.len() > 20 {
                    self.ws.closed.remove(0);
                }
                if i < self.ws.active {
                    self.ws.active -= 1;
                }
                self.ws.active = self.ws.active.min(self.ws.tabs.len() - 1);
                self.refresh_active_tab(now);
            }
            Cmd::CloseOtherTabs(i) => {
                if i < self.ws.tabs.len() {
                    let keep = self.ws.tabs.remove(i);
                    for t in self.ws.tabs.drain(..) {
                        self.ws.closed.push((t.pane().dir.clone(), t.pane().view.clone()));
                    }
                    self.ws.tabs.push(keep);
                    self.ws.active = 0;
                }
            }
            Cmd::ReopenTab => {
                if let Some((dir, view)) = self.ws.closed.pop() {
                    self.ws.open_tab(nearest_existing(&dir), view, &self.scanner, true);
                }
            }
            Cmd::NextTab => {
                self.ws.active = (self.ws.active + 1) % self.ws.tabs.len();
                self.refresh_active_tab(now);
            }
            Cmd::PrevTab => {
                self.ws.active = (self.ws.active + self.ws.tabs.len() - 1) % self.ws.tabs.len();
                self.refresh_active_tab(now);
            }
            Cmd::SelectTab(i) => {
                if i < self.ws.tabs.len() {
                    self.ws.active = i;
                    self.refresh_active_tab(now);
                }
            }
            Cmd::ToggleSplit => {
                let id = self.ws.next_id();
                let sc = self.scanner.clone();
                let tab = self.ws.tab_mut();
                if tab.panes.len() == 1 {
                    self.split_closing = None;
                    let tab = self.ws.tab_mut();
                    let (dir, view) = (tab.panes[0].dir.clone(), tab.panes[0].view.clone());
                    let mut p = crate::workspace::pane::Pane::new(id, dir, view);
                    p.load(&sc);
                    tab.panes.push(p);
                    tab.active = 1;
                    self.split_opening = Some((self.now, self.ws.active));
                } else {
                    let keep = tab.active.min(tab.panes.len() - 1);
                    let p = tab.panes.remove(keep);
                    // With two panes, the one left over is the one that closes: keep it for the animation.
                    let gone = (tab.panes.len() == 1).then(|| tab.panes.remove(0));
                    tab.panes.clear();
                    tab.panes.push(p);
                    tab.active = 0;
                    let tab_index = self.ws.active;
                    self.split_opening = None;
                    self.split_closing = gone.map(|pane| SplitClosing { pane, left: keep == 1, ratio: self.split_ratio, started: self.now, tab: tab_index });
                }
            }
            Cmd::FocusPane(i) => {
                let tab = self.ws.tab_mut();
                if i < tab.panes.len() {
                    tab.active = i;
                }
            }
            Cmd::SwitchPane => {
                let tab = self.ws.tab_mut();
                if tab.panes.len() == 2 {
                    tab.active = 1 - tab.active.min(1);
                }
            }
            Cmd::Cut | Cmd::Copy => {
                let is_cut = matches!(cmd_kind(&cmd), 1);
                let paths = self.ws.pane().selected_paths();
                if paths.is_empty() {
                    return;
                }
                match platform::clipboard_set(&paths, is_cut) {
                    Ok(()) => {
                        self.cut = if is_cut { paths.iter().cloned().collect() } else { HashSet::new() };
                        let n = paths.len();
                        self.toast(format!("{} {n} item(s)", if is_cut { "Cut" } else { "Copied" }), false);
                    }
                    Err(e) => self.toast(e, true),
                }
            }
            Cmd::Paste => {
                let dest = self.ws.pane().dir.clone();
                self.paste_into(dest);
            }
            Cmd::PasteInto(dest) => self.paste_into(dest),
            Cmd::CopyToOther | Cmd::MoveToOther => {
                let copy = matches!(cmd_kind(&cmd), 2);
                let tab = self.ws.tab();
                if tab.panes.len() < 2 {
                    self.toast("Split the view first (F3).", true);
                    return;
                }
                let dest = tab.panes[1 - tab.active.min(1)].dir.clone();
                let paths = tab.pane().selected_paths();
                self.exec(ctx, Cmd::DropOn { paths, dest, copy });
            }
            // Any trash folder, not just the combined one: dropped in like into a normal folder, nobody would know where
            // things came from.
            Cmd::DropOn { paths, dest, copy: _ } if trash::is_trash_dir(&dest) => {
                let new: Vec<PathBuf> = paths.into_iter().filter(|p| !p.parent().is_some_and(trash::is_trash_dir)).collect();
                self.exec(ctx, Cmd::TrashPaths(new));
            }
            Cmd::DropOn { paths, dest, copy } => {
                let paths: Vec<PathBuf> = paths.into_iter().filter(|p| std::fs::symlink_metadata(p).is_ok() || crate::archfs::is_inside(p)).collect();
                if paths.is_empty() {
                    return;
                }
                if paths.iter().all(|p| dest.starts_with(p)) {
                    self.toast(if copy { "A folder can't be copied into itself." } else { "A folder can't be moved into itself." }, true);
                    return;
                }
                if !copy && paths.iter().all(|p| p.parent() == Some(dest.as_path()) || dest.starts_with(p)) {
                    self.toast("Destination is the same as origin.", true);
                    return;
                }
                let paths: Vec<PathBuf> = paths.into_iter().filter(|p| !dest.starts_with(p) && (copy || p.parent() != Some(dest.as_path()))).collect();
                crate::ui::landed::mark(ctx, &dest);
                self.spawn_op(OpRequest { kind: if copy { OpKind::Copy } else { OpKind::Move }, sources: paths, dest: Some(dest), record: true });
            }
            Cmd::LaunchWith { target, args } => {
                if args.is_empty() {
                    return;
                }
                if let Err(e) = platform::launch_with(&target, &args) {
                    self.toast(e, true);
                }
            }
            Cmd::RunOp(req) => self.spawn_op(req),
            Cmd::Trash | Cmd::Delete => {
                let paths = self.ws.pane().selected_paths();
                let permanent = matches!(cmd, Cmd::Delete);
                self.delete_paths(paths, permanent);
            }
            Cmd::Shred => {
                let paths = self.ws.pane().selected_paths();
                if paths.is_empty() {
                    return;
                }
                let names: Vec<String> = paths.iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
                self.confirm = Some(Confirm {
                    title: "Shred permanently?".into(),
                    text: format!("{} item(s), including everything inside any folders, will be overwritten three times and deleted. This can't be undone, and it can take a while for big files. (On SSDs or synced folders the drive may keep copies an overwrite can't reach.)", paths.len()),
                    names,
                    yes: "Shred".into(),
                    danger: true,
                    req: OpRequest { kind: OpKind::Shred, sources: paths, dest: None, record: false },
                });
            }
            Cmd::TrashPaths(paths) => self.delete_paths(paths, false),
            Cmd::OpenTrash => {
                // Every drive's trash in one list.
                self.nav(trash::all_path());
            }
            Cmd::TrashRestore => {
                let paths = self.ws.pane().selected_paths();
                if !paths.is_empty() {
                    self.spawn_op(OpRequest { kind: OpKind::TrashRestore, sources: paths, dest: None, record: false });
                }
            }
            // What's listed is what gets deleted, so only ever when the trash is what's on screen.
            Cmd::EmptyTrash if !trash::is_trash_dir(&self.ws.pane().dir) => self.toast("Open the trash first.", true),
            Cmd::EmptyTrash => {
                let pane = self.ws.pane();
                let sources: Vec<PathBuf> = pane.listing.raw.iter().map(|e| e.path.clone()).filter(|p| p.parent().is_some_and(trash::is_trash_dir)).collect();
                if sources.is_empty() {
                    self.toast("The trash is already empty.", false);
                } else {
                    self.confirm = Some(Confirm {
                        title: "Empty the trash?".into(),
                        text: format!("{} item(s) will be deleted for good. This can't be undone.", sources.len()),
                        names: sources.iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).collect(),
                        yes: "Empty trash".into(),
                        danger: true,
                        req: OpRequest { kind: OpKind::TrashPurge, sources, dest: None, record: false },
                    });
                }
            }
            Cmd::SideAddTrash(si) => {
                self.sidebar.add_trash(si);
                self.sidebar_changed = true;
            }
            Cmd::BatchRename => {
                // In the order they're shown (that's the numbering order).
                let items: Vec<crate::files::batch::Item> = self
                    .ws
                    .pane()
                    .selected_in_order()
                    .into_iter()
                    .map(|e| crate::files::batch::Item { path: e.path.clone(), name: e.name.clone(), is_dir: e.is_dir })
                    .collect();
                if items.is_empty() {
                    self.toast("Select what to rename first.", true);
                } else {
                    self.batch_rename = Some(crate::ui::rename_dlg::BatchRename::new(items, true));
                }
            }
            Cmd::Rename => {
                if !self.ws.pane_mut().begin_rename() {
                    self.toast("Select what to rename first.", true);
                }
            }
            Cmd::CancelRename => {
                let r = self.ws.pane_mut().rename.take();
                self.discard_fresh_item(r.map(|r| r.original));
            }
            Cmd::CommitRename(text) => self.commit_rename(text),
            Cmd::NewFolder => self.create_item(true),
            Cmd::NewFile => self.create_item(false),
            Cmd::SelectAll => self.ws.pane_mut().select_all(),
            Cmd::InvertSelection => self.ws.pane_mut().invert_selection(),
            Cmd::SelectNone => self.ws.pane_mut().clear_selection(),
            Cmd::CopyPath(paths) => {
                let paths = if paths.is_empty() { vec![self.ws.pane().dir.clone()] } else { paths };
                ctx.copy_text(paths.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>().join("\n"));
                self.toast("Path copied", false);
            }
            Cmd::CopyName(paths) => {
                ctx.copy_text(paths.iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).collect::<Vec<_>>().join("\n"));
            }
            Cmd::Properties(paths) => {
                let paths = if paths.is_empty() { vec![self.ws.pane().dir.clone()] } else { paths };
                self.props = Some(PropsWin::open(paths));
            }
            Cmd::NativeProperties(paths) => {
                let paths = if paths.is_empty() { vec![self.ws.pane().dir.clone()] } else { paths };
                let r = platform::show_properties(self.hwnd, &paths);
                self.check(r);
            }
            Cmd::OpenInNewWindow(p) => self.new_window(&p),
            Cmd::DetachTabAt(i, pos) => {
                if self.ws.tabs.len() > 1 {
                    if let Some(dir) = self.ws.tabs.get(i).map(|t| t.pane().dir.clone()) {
                        self.new_window_at(&dir, Some(pos));
                        self.exec(ctx, Cmd::CloseTab(i));
                    }
                }
            }
            Cmd::DetachTab(i) => {
                if self.ws.tabs.len() > 1 {
                    if let Some(dir) = self.ws.tabs.get(i).map(|t| t.pane().dir.clone()) {
                        self.new_window(&dir);
                        self.exec(ctx, Cmd::CloseTab(i));
                    }
                } else {
                    self.toast("This is the only tab; open another one first.", false);
                }
            }
            Cmd::NativeMenu(paths) => {
                let paths = if paths.is_empty() { vec![self.ws.pane().dir.clone()] } else { paths };
                let extended = ctx.input(|i| i.modifiers.shift);
                let r = platform::native_menu(self.hwnd, &paths, extended);
                self.check(r);
                self.ws.pane_mut().reload(&self.scanner, true);
            }
            Cmd::TerminalHere(p) => {
                let r = platform::terminal_here(&p);
                self.check(r);
            }
            Cmd::AddBookmark(p) => {
                if let Some(si) = self.sidebar.bookmark_target() {
                    self.sidebar.add_folder(si, &p);
                    self.sidebar_changed = true;
                }
            }
            Cmd::SideAddFolder(si, p) => {
                self.sidebar.add_folder(si, &p);
                self.sidebar_changed = true;
            }
            Cmd::SideNewGroup => self.prompt = Some(Prompt { title: "New sidebar group".into(), text: String::new(), kind: PromptKind::NewGroup, fresh: true }),
            Cmd::SideColor(si, ii, color) => {
                if let Some(sec) = self.sidebar.sections.get_mut(si) {
                    match ii {
                        None => sec.color = color,
                        Some(ii) => {
                            if let Some(item) = sec.items.get_mut(ii) {
                                item.color = color;
                            }
                        }
                    }
                    self.sidebar_changed = true;
                }
            }
            Cmd::SideRenameSection(si) => {
                if let Some(sec) = self.sidebar.sections.get(si) {
                    self.prompt = Some(Prompt { title: "Rename group".into(), text: sec.title.clone(), kind: PromptKind::RenameSection(si), fresh: true });
                }
            }
            Cmd::SideRenameItem(si, ii) => {
                if let Some(item) = self.sidebar.sections.get(si).and_then(|s| s.items.get(ii)) {
                    self.prompt = Some(Prompt { title: "Rename".into(), text: item.name.clone(), kind: PromptKind::RenameItem(si, ii), fresh: true });
                }
            }
            Cmd::SideRemoveItem(si, ii) => {
                self.sidebar.remove_item(si, ii);
                self.sidebar_changed = true;
            }
            Cmd::SideIndent(si, ii, d) => {
                self.sidebar.shift_indent(si, ii, d);
                self.sidebar_changed = true;
            }
            Cmd::SideNewSubGroup(si, at, indent) => self.prompt = Some(Prompt { title: "New sub-group".into(), text: String::new(), kind: PromptKind::NewSubGroup(si, at, indent), fresh: true }),
            Cmd::SideRemoveSection(si) => {
                if self.sidebar.sections.get(si).is_some_and(|s| s.kind == SectionKind::Normal) {
                    self.sidebar.sections.remove(si);
                    self.sidebar_changed = true;
                }
            }
            Cmd::SideAddSeparator(si, at, indent) => {
                self.sidebar.insert_separator(si, at, indent);
                self.sidebar_changed = true;
            }
            Cmd::OpenWithApp(p, app) => {
                let r = platform::open_with_app(&p, &app);
                self.check(r);
            }
            Cmd::SetDefaultApp(p, app) => match platform::set_default_app(&p, &app) {
                Ok(()) => self.toast(format!("These files open in {} from now on", app.name), false),
                Err(e) => self.toast(e, true),
            },
            Cmd::Edit(paths) => {
                let r = crate::edit::open(&self.settings.text_editor, &paths);
                self.check(r);
            }
            Cmd::Yuva(paths, queue) => {
                let r = crate::yuva::send(&self.settings.yuva_path, &paths, queue);
                self.check(r);
            }
            Cmd::SevenZip(action, paths) => match archive::available() {
                Some(z) => {
                    let r = archive::run(&z, action, &paths);
                    self.check(r);
                }
                None => self.toast("7-Zip wasn't found. Set its folder in Settings.", true),
            },
            Cmd::OpenTemplatesFolder => {
                let dir = user_templates_dir();
                match std::fs::create_dir_all(&dir) {
                    Ok(()) => self.exec(ctx, Cmd::OpenInNewTab(dir)),
                    Err(e) => self.toast(format!("Couldn't create the Templates folder: {e}"), true),
                }
            }
            Cmd::NewFromTemplate(src) => {
                let dir = self.ws.pane().dir.clone();
                match crate::files::ops::copy_item(&src, &dir) {
                    Ok(target) => {
                        let name = target.file_name().map(|n| n.to_string_lossy().into_owned());
                        self.undo_push("New from template", Undo::Created(vec![target]));
                        let p = self.ws.pane_mut();
                        p.pending_select = name;
                        p.pending_rename = true;
                        p.reload(&self.scanner, true);
                    }
                    Err(e) => self.toast(format!("Couldn't create it: {e}"), true),
                }
            }
            Cmd::Undo => self.undo(),
            Cmd::Redo => self.redo(),
            Cmd::ZoomIcons(f) => {
                self.settings.icon_size = (self.settings.icon_size * f).clamp(32.0, 256.0);
                self.settings_dirty = true;
            }
            Cmd::ZoomRows(f) => {
                self.settings.row_size = (self.settings.row_size * f).clamp(14.0, 32.0);
                self.settings_dirty = true;
            }
            Cmd::SetDefaultView => {
                let v = self.ws.pane().view.clone();
                let d = &mut self.settings.default_view;
                (d.mode, d.sort, d.ascending, d.group, d.folders_first) = (v.mode, v.sort, v.ascending, v.group, v.folders_first);
                self.settings_dirty = true;
                self.toast("This view is now the default for new folders", false);
            }
            Cmd::DropChoice { paths, dest, copy } => self.exec(ctx, Cmd::DropOn { paths, dest, copy }),
            Cmd::SetView(m) => {
                self.ws.pane_mut().view.mode = m;
            }
            Cmd::SetSort(k) => {
                let p = self.ws.pane_mut();
                if p.view.sort == k {
                    p.view.ascending = !p.view.ascending;
                } else {
                    p.view.sort = k;
                    p.view.ascending = !matches!(k, SortKey::Modified | SortKey::Size);
                }
                p.dirty = true;
            }
            Cmd::ToggleSortDir => {
                let p = self.ws.pane_mut();
                p.view.ascending = !p.view.ascending;
                p.dirty = true;
            }
            Cmd::SetGroup(g) => {
                let p = self.ws.pane_mut();
                p.view.group = g;
                p.collapsed.clear();
                p.dirty = true;
            }
            Cmd::CollapseGroups(collapse) => {
                let p = self.ws.pane_mut();
                p.collapsed = if collapse && p.view.group != GroupBy::None { p.listing.groups.iter().map(|g| g.label.clone()).collect() } else { HashSet::new() };
                p.dirty = true;
            }
            Cmd::ToggleHidden => {
                let p = self.ws.pane_mut();
                p.view.show_hidden = !p.view.show_hidden;
                p.dirty = true;
                p.search_changed(Instant::now(), 0);
            }
            Cmd::ToggleFoldersFirst => {
                let p = self.ws.pane_mut();
                p.view.folders_first = !p.view.folders_first;
                p.dirty = true;
            }
            Cmd::FocusPath => {
                self.path_edit = Some(self.ws.pane().dir.to_string_lossy().into_owned());
                self.path_focus = true;
            }
            Cmd::FocusFilter => self.filter_focus = true,
            Cmd::ClearFilter => {
                let p = self.ws.pane_mut();
                p.filter.clear();
                p.dirty = true;
                p.search_changed(Instant::now(), 0);
            }
            Cmd::ToggleRecursive => {
                let p = self.ws.pane_mut();
                p.recursive = !p.recursive;
                p.search_changed(Instant::now(), 0);
            }
            Cmd::StopSearch => self.ws.pane_mut().stop_search(),
            Cmd::FolderIcon(dirs) => {
                if !dirs.is_empty() {
                    self.folder_icon = Some(crate::ui::foldericon_dlg::FolderIconDlg::new(dirs, self.settings.folder_icon_storage));
                }
            }
            Cmd::FolderIconSet(dirs, picture) => {
                use crate::foldericons::Change;
                let storage = self.settings.folder_icon_storage;
                let change = match &picture {
                    Some(src) => match crate::foldericons::prepare_picture(src) {
                        Ok(bytes) => Change::Set(Arc::new(bytes)),
                        Err(e) => {
                            self.toast(format!("Couldn't use that picture: {e}"), true);
                            return;
                        }
                    },
                    None => Change::Clear,
                };
                let loose = if picture.is_some() { Change::Keep } else { Change::Clear };
                let lib = picture.as_deref().and_then(crate::iconlib::relative);
                let failed: Vec<String> = dirs
                    .iter()
                    .filter_map(|d| {
                        crate::foldericons::apply(d, &change, &loose, storage)
                            .and_then(|_| lib.as_deref().map_or(Ok(()), |l| crate::foldericons::set_lib(d, l, storage)))
                            .err()
                    })
                    .collect();
                dirs.iter().for_each(|d| crate::foldericons::forget(d));
                if let Some(e) = failed.first() {
                    self.toast(e.clone(), true);
                }
                ctx.request_repaint();
            }
            Cmd::OpenIconsFolder => {
                let dir = crate::iconlib::user_dir();
                match std::fs::create_dir_all(&dir) {
                    Ok(()) => self.exec(ctx, Cmd::OpenInNewTab(dir)),
                    Err(e) => self.toast(format!("Couldn't create the Icons folder: {e}"), true),
                }
            }
            Cmd::FolderColor(dirs, color) => {
                let storage = self.settings.folder_icon_storage;
                let failed: Vec<String> = dirs.iter().filter_map(|d| crate::foldericons::set_color(d, color.as_deref(), storage).err()).collect();
                if let Some(e) = failed.first() {
                    self.toast(e.clone(), true);
                }
                ctx.request_repaint();
            }
            Cmd::OpenLinkLocation(link) => match platform::shortcut_target(&link) {
                Some(target) if target.exists() => self.exec(ctx, Cmd::OpenLocation(target)),
                Some(target) => self.toast(format!("What the shortcut points to isn't there any more ({}).", target.display()), true),
                None => self.toast("This shortcut doesn't point to a file or folder.", true),
            },
            Cmd::OpenLocation(path) => {
                if let Some(parent) = path.parent().map(|x| x.to_path_buf()) {
                    self.nav(parent);
                    self.ws.pane_mut().pending_select = path.file_name().map(|n| n.to_string_lossy().into_owned());
                }
            }
            Cmd::OpenSettings => self.show_settings = !self.show_settings,
            Cmd::ToggleJobs => self.jobs.toggle(),
        }
    }

    /// Delete / move to trash, following the "Yile's own trash" setting and where we are.
    fn delete_paths(&mut self, paths: Vec<PathBuf>, permanent: bool) {
        if paths.is_empty() {
            return;
        }
        let in_trash = paths.first().and_then(|p| p.parent()).is_some_and(trash::is_trash_dir);
        let kind = if in_trash {
            OpKind::TrashPurge
        } else if permanent {
            OpKind::Delete
        } else if self.settings.use_yile_trash || cfg!(not(windows)) {
            // (Linux: Yile only has its own.)
            OpKind::YileTrash
        } else {
            OpKind::Trash
        };
        let danger = matches!(kind, OpKind::TrashPurge | OpKind::Delete);
        let req = OpRequest { kind, sources: paths.clone(), dest: None, record: !in_trash };
        if danger || self.settings.confirm_trash {
            let names: Vec<String> = paths.iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
            let place = if kind == OpKind::YileTrash { "the trash" } else { "the Recycle Bin" };
            self.confirm = Some(Confirm {
                title: if danger { "Delete permanently?".into() } else { format!("Move to {place}?") },
                text: if danger { format!("{} item(s) will be deleted for good. This can't be undone.", paths.len()) } else { format!("Move {} item(s) to {place}?", paths.len()) },
                names,
                yes: if danger { "Delete".into() } else { "Move to trash".into() },
                danger,
                req,
            });
        } else {
            self.spawn_op(req);
        }
    }

    /// A new action of your own: it can be undone, and what was undone before can't be redone any more.
    fn undo_push(&mut self, label: &str, u: Undo) {
        self.redo.clear();
        self.undo_push_keep_redo(label, u);
    }

    fn undo_push_keep_redo(&mut self, label: &str, u: Undo) {
        self.undo.push((label.to_owned(), u));
        if self.undo.len() > 50 {
            self.undo.remove(0);
        }
    }

    fn record_undo(&mut self, r: &OpResult) {
        let req = &r.request;
        if !req.record {
            return;
        }
        // Started by Redo: back on the undo stack, the rest of the redo stack stays.
        if let Some(i) = self.redo_sources.iter().position(|s| *s == req.sources) {
            self.redo_sources.remove(i);
            let saved = std::mem::take(&mut self.redo);
            self.record_undo_inner(r);
            self.redo = saved;
            return;
        }
        self.record_undo_inner(r);
    }

    fn record_undo_inner(&mut self, r: &OpResult) {
        let req = &r.request;
        // Dropped from 7-Zip or a browser: they came out of a temporary folder that's gone now, so there's nothing to
        // move them back to. For Ctrl+Z they're simply new.
        if req.kind == OpKind::Move && !r.created.is_empty() && req.sources.first().and_then(|p| p.parent()).is_some_and(is_staging) {
            self.undo_push(&format!("Copy of {} item(s)", r.created.len()), Undo::Copied(r.created.clone(), r.replaced.clone()));
            return;
        }
        match (req.kind, &req.dest) {
            (OpKind::Copy, _) if !r.created.is_empty() => self.undo_push(&format!("Copy of {} item(s)", r.created.len()), Undo::Copied(r.created.clone(), r.replaced.clone())),
            (OpKind::Move, Some(_)) if r.moved.is_some() => {
                let pairs: Vec<(PathBuf, PathBuf)> = r.moved.iter().flatten().map(|(from, to)| (to.clone(), from.clone())).filter(|(now, _)| now.exists()).collect();
                // Identical ones count too: their originals went to the trash, and Ctrl+Z is what brings them back.
                let n = pairs.len() + r.trashed_originals.len();
                if n > 0 {
                    self.undo_push(&format!("Move of {n} item(s)"), Undo::Moved(pairs, r.replaced.clone(), r.trashed_originals.clone()));
                }
            }
            (OpKind::Move, Some(d)) => {
                // Windows' own move doesn't say what went where. Only what's gone from its old place and new in the
                // destination is sure to be it: something that was there already (skipped, merged, kept beside the new
                // one) must not be "moved back".
                let pairs: Vec<(PathBuf, PathBuf)> = req
                    .sources
                    .iter()
                    .filter(|s| s.parent() != Some(d.as_path()))
                    .filter_map(|s| s.file_name().map(|n| (d.join(n), s.clone())))
                    .filter(|(now, from)| r.created.contains(now) && !from.exists())
                    .collect();
                if !pairs.is_empty() {
                    self.undo_push(&format!("Move of {} item(s)", pairs.len()), Undo::Moved(pairs, Vec::new(), Vec::new()));
                }
            }
            (OpKind::YileTrash, _) if !r.created.is_empty() => self.undo_push(&format!("Trashing {} item(s)", r.created.len()), Undo::YileTrashed(r.created.clone())),
            (k, _) if k.is_archive_op() && !r.created.is_empty() => {
                let what = if matches!(k, OpKind::Extract | OpKind::ExtractToFolder) { "Extracting" } else { "Compressing" };
                self.undo_push(&format!("{what} {} item(s)", req.sources.len()), Undo::Copied(r.created.clone(), r.replaced.clone()));
            }
            (OpKind::Trash, _) => self.undo_push(&format!("Recycle of {} item(s)", req.sources.len()), Undo::Trashed(req.sources.clone())),
            _ => {}
        }
    }

    fn undo(&mut self) {
        let Some((label, u)) = self.undo.pop() else {
            self.toast("Nothing to undo.", false);
            return;
        };
        let op = |kind, sources: Vec<PathBuf>, dest| OpRequest { kind, sources, dest, record: false };
        // Copies and new items that are undone go where deleting would put them (Linux has no Recycle Bin at all).
        let bin = if self.settings.use_yile_trash || cfg!(not(windows)) { OpKind::YileTrash } else { OpKind::Trash };
        match u {
            Undo::Rename { from, to } => {
                if !to.exists() {
                    self.toast("Can't undo the rename: the file has changed since.", true);
                } else if name_taken(&to, &from) {
                    self.toast("Can't undo the rename: the old name is taken now.", true);
                } else if let Err(e) = {
                    let _hands_off = crate::thumbs::let_go(vec![to.clone()]);
                    std::fs::rename(&to, &from)
                } {
                    self.toast(format!("Can't undo the rename: {e}"), true);
                } else {
                    if from.is_dir() {
                        crate::foldericons::follow_move(&to, &from);
                    }
                    self.toast(format!("Undid: {label}"), false);
                    self.redo.push((label, Redo::Rename { from, to }));
                    let now = Instant::now();
                    for p in self.ws.tab_mut().panes.iter_mut() {
                        p.mark_changed(now);
                    }
                    return;
                }
            }
            Undo::Renamed(pairs) => {
                let back: Vec<(PathBuf, PathBuf)> = pairs.iter().rev().filter(|(_, to)| to.exists()).map(|(from, to)| (to.clone(), from.clone())).collect();
                let blocked = back.iter().any(|(_, from)| from.exists() && !back.iter().any(|(t, _)| same_entry(t, from)));
                if back.is_empty() {
                    self.toast("Can't undo the rename: the files have changed since.", true);
                } else if blocked {
                    self.toast("Can't undo the rename: an old name is taken now.", true);
                } else {
                    let (done, errors) = crate::files::batch::run(&back);
                    for (from, to) in &done {
                        if to.is_dir() {
                            crate::foldericons::follow_move(from, to);
                        }
                    }
                    if let Some(e) = errors.first() {
                        self.toast(format!("Can't undo the rename: {e}"), true);
                    } else {
                        self.toast(format!("Undid: {label}"), false);
                        self.redo.push((label, Redo::Renamed(pairs)));
                    }
                    let now = Instant::now();
                    for p in self.ws.tab_mut().panes.iter_mut() {
                        p.mark_changed(now);
                    }
                    return;
                }
            }
            Undo::Created(paths) => {
                let existing: Vec<PathBuf> = paths.into_iter().filter(|p| p.exists()).collect();
                if existing.is_empty() {
                    self.toast("Nothing left to undo.", false);
                } else {
                    self.spawn_op(op(bin, existing, None));
                    self.toast(format!("Undid: {label}"), false);
                }
            }
            Undo::Copied(paths, restore) => {
                // The copies go, then what Replace put in the trash comes back to where it was.
                let existing: Vec<PathBuf> = paths.into_iter().filter(|p| p.exists()).collect();
                if existing.is_empty() {
                    self.toast("Nothing left to undo.", false);
                } else {
                    let back = covered(&restore, &existing);
                    let req = op(bin, existing, None);
                    if !back.is_empty() {
                        self.followups.push((req.sources.clone(), op(OpKind::TrashRestore, back, None)));
                    }
                    self.spawn_op(req);
                    self.toast(format!("Undid: {label}"), false);
                }
            }
            Undo::Moved(pairs, restore, originals) => {
                let originals: Vec<PathBuf> = originals.into_iter().filter(|p| p.exists()).collect();
                let had_originals = !originals.is_empty();
                if had_originals {
                    self.spawn_op(op(OpKind::TrashRestore, originals, None));
                    if pairs.is_empty() {
                        self.toast(format!("Undid: {label}"), false);
                    }
                }
                let mut by_dir: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
                let forward: Vec<(PathBuf, PathBuf)> = pairs.iter().filter(|(now, _)| now.exists()).map(|(now, orig)| (orig.clone(), now.clone())).collect();
                if !forward.is_empty() {
                    self.redo.push((label.clone(), Redo::Moved(forward)));
                }
                for (now, orig) in pairs {
                    if now.exists() {
                        if let Some(parent) = orig.parent() {
                            by_dir.entry(parent.to_path_buf()).or_default().push(now);
                        }
                    }
                }
                if by_dir.is_empty() && !had_originals {
                    self.toast("Nothing left to undo.", false);
                }
                for (dir, srcs) in by_dir {
                    // What Replace sent to the trash comes back once the moved item has left its place.
                    let back = covered(&restore, &srcs);
                    let req = op(OpKind::Move, srcs, Some(dir));
                    if !back.is_empty() {
                        self.followups.push((req.sources.clone(), op(OpKind::TrashRestore, back, None)));
                    }
                    self.spawn_op(req);
                    self.toast(format!("Undid: {label}"), false);
                }
            }
            Undo::YileTrashed(stored) => {
                self.spawn_op(op(OpKind::TrashRestore, stored.into_iter().filter(|p| p.exists()).collect(), None));
                self.toast(format!("Undid: {label}"), false);
            }
            Undo::Trashed(paths) => {
                self.redo.push((label.clone(), Redo::Trashed(paths.clone())));
                self.spawn_op(op(OpKind::Restore, paths, None));
                self.toast(format!("Undid: {label}"), false);
            }
        }
    }

    /// Paths sent by `yile --tab` (Reynard, Niffler): each opens in a new tab, a file selected in its folder, and
    /// the window comes to the front.
    fn take_handed_over(&mut self, ctx: &Context) {
        let paths = crate::instance::incoming();
        if paths.is_empty() {
            return;
        }
        self.show_settings = false;
        for raw in paths {
            let p = crate::workspace::pane::clean_path_text(&raw.to_string_lossy());
            let (dir, select) = if p.is_file() {
                (p.parent().map(|d| d.to_path_buf()).unwrap_or_default(), p.file_name().map(|n| n.to_string_lossy().into_owned()))
            } else {
                (nearest_existing(&p), None)
            };
            self.ws.open_tab(dir, self.settings.default_view.clone(), &self.scanner, true);
            self.ws.pane_mut().pending_select = select;
        }
        // Windows: already brought to the front when the path arrived (platform::raise_window); egui's Focus would
        // add a fake Alt press, which Firefox would get.
        #[cfg(not(windows))]
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            platform::raise_window();
        }
        #[cfg(windows)]
        let _ = ctx;
    }

    /// Ctrl+Y: does the last undone action again.
    fn redo(&mut self) {
        let Some((label, r)) = self.redo.pop() else {
            self.toast("Nothing to redo.", false);
            return;
        };
        let now = Instant::now();
        match r {
            Redo::Rename { from, to } => {
                if !from.exists() {
                    self.toast("Can't redo the rename: the file has changed since.", true);
                } else if name_taken(&from, &to) {
                    self.toast("Can't redo the rename: the name is taken now.", true);
                } else if let Err(e) = {
                    let _hands_off = crate::thumbs::let_go(vec![from.clone()]);
                    std::fs::rename(&from, &to)
                } {
                    self.toast(format!("Can't redo the rename: {e}"), true);
                } else {
                    if to.is_dir() {
                        crate::foldericons::follow_move(&from, &to);
                    }
                    self.undo_push_keep_redo(&label, Undo::Rename { from, to });
                    self.toast(format!("Redid: {label}"), false);
                }
            }
            Redo::Renamed(pairs) => {
                let todo: Vec<(PathBuf, PathBuf)> = pairs.into_iter().filter(|(from, _)| from.exists()).collect();
                let blocked = todo.iter().any(|(_, to)| to.exists() && !todo.iter().any(|(f, _)| same_entry(f, to)));
                if todo.is_empty() {
                    self.toast("Can't redo the rename: the files have changed since.", true);
                } else if blocked {
                    self.toast("Can't redo the rename: a name is taken now.", true);
                } else {
                    let (done, errors) = crate::files::batch::run(&todo);
                    for (from, to) in &done {
                        if to.is_dir() {
                            crate::foldericons::follow_move(from, to);
                        }
                    }
                    if let Some(e) = errors.first() {
                        self.toast(format!("Can't redo the rename: {e}"), true);
                    } else {
                        self.toast(format!("Redid: {label}"), false);
                    }
                    if !done.is_empty() {
                        self.undo_push_keep_redo(&label, Undo::Renamed(done));
                    }
                }
            }
            Redo::Moved(pairs) => {
                let mut by_dir: HashMap<PathBuf, Vec<PathBuf>> = HashMap::new();
                for (orig, moved_to) in pairs {
                    if orig.exists() {
                        if let Some(parent) = moved_to.parent() {
                            by_dir.entry(parent.to_path_buf()).or_default().push(orig);
                        }
                    }
                }
                if by_dir.is_empty() {
                    self.toast("Nothing left to redo.", false);
                }
                for (dir, srcs) in by_dir {
                    self.redo_sources.push(srcs.clone());
                    self.spawn_op(OpRequest { kind: OpKind::Move, sources: srcs, dest: Some(dir), record: true });
                    self.toast(format!("Redid: {label}"), false);
                }
            }
            Redo::Trashed(paths) => {
                let existing: Vec<PathBuf> = paths.into_iter().filter(|p| p.exists()).collect();
                if existing.is_empty() {
                    self.toast("Nothing left to redo.", false);
                } else {
                    self.redo_sources.push(existing.clone());
                    self.spawn_op(OpRequest { kind: OpKind::Trash, sources: existing, dest: None, record: true });
                    self.toast(format!("Redid: {label}"), false);
                }
            }
        }
        for p in self.ws.tab_mut().panes.iter_mut() {
            p.mark_changed(now);
        }
    }

    /// Per-folder view memory and "media folders open in Icons view".
    fn sync_views(&mut self) {
        let remember = self.settings.remember_views;
        let auto = self.settings.auto_media_icons;
        let default_view = self.settings.default_view.clone();
        for tab in self.ws.tabs.iter_mut() {
            for pane in tab.panes.iter_mut() {
                // The open folder's own listing answers "does it have loose files?" for the sidebar, right away.
                if pane.loose_fed != pane.listing.gen && !crate::archfs::is_place(&pane.dir) && !pane.loading && pane.search.is_none() && pane.error.is_none() {
                    pane.loose_fed = pane.listing.gen;
                    let loose = pane.listing.raw.iter().any(|e| crate::loose::counts(&e.name, e.is_dir, e.hidden));
                    crate::loose::learn(&pane.dir, loose);
                }
                let key = view_key(&pane.dir);
                let id = pane.id;
                let hidden = pane.view.show_hidden;
                // Tile shapes are kept apart from the view: deciding one mustn't make Yile remember the whole view.
                if let Some(a) = pane.tile_decided.take() {
                    self.tile_mem.insert(key.clone(), a);
                    if let Some(t) = self.tiles_sync.save(&self.tile_mem) {
                        self.tile_mem = t;
                    }
                }
                let known_dir = self.view_track.get(&id).is_some_and(|(d, _)| *d == pane.dir);
                if !known_dir {
                    pane.reset_tile_shape();
                    if let Some(&a) = self.tile_mem.get(&key) {
                        pane.tile_aspect = a;
                    }
                }
                match self.view_track.get(&id).cloned() {
                    None => {
                        if remember {
                            if let Some(m) = self.view_mem.get(&key) {
                                pane.view = m.clone();
                                pane.view.show_hidden = hidden;
                                pane.dirty = true;
                            }
                        }
                        self.view_track.insert(id, (pane.dir.clone(), pane.view.clone()));
                    }
                    Some((dir, _)) if dir != pane.dir => {
                        self.auto_checked.remove(&id);
                        if let Some(prev) = self.auto_prev.remove(&id) {
                            pane.view.mode = prev;
                        }
                        if remember {
                            pane.view = self.view_mem.get(&key).cloned().unwrap_or_else(|| default_view.clone());
                            pane.view.show_hidden = hidden;
                        }
                        pane.dirty = true;
                        self.view_track.insert(id, (pane.dir.clone(), pane.view.clone()));
                    }
                    Some((dir, last)) if last != pane.view => {
                        if remember {
                            self.view_mem.insert(view_key(&dir), pane.view.clone());
                            self.view_mem_dirty = true;
                        }
                        self.auto_prev.remove(&id);
                        self.view_track.insert(id, (dir, pane.view.clone()));
                    }
                    _ => {}
                }
                if auto && !crate::archfs::is_place(&pane.dir) && !pane.loading && !pane.listing.raw.is_empty() && self.auto_checked.get(&id) != Some(&pane.dir) {
                    self.auto_checked.insert(id, pane.dir.clone());
                    let remembered = remember && self.view_mem.contains_key(&key);
                    if !remembered && pane.view.mode != ViewMode::Icons && media_heavy(&pane.listing) {
                        self.auto_prev.insert(id, pane.view.mode);
                        pane.view.mode = ViewMode::Icons;
                        self.view_track.insert(id, (pane.dir.clone(), pane.view.clone()));
                    }
                }
            }
        }
    }

    fn refresh_active_tab(&mut self, now: Instant) {
        for p in self.ws.tab_mut().panes.iter_mut() {
            p.mark_changed(now);
        }
    }

    fn paste_into(&mut self, dest: PathBuf) {
        if trash::is_trash_dir(&dest) {
            self.toast("The trash only takes what you delete. Paste somewhere else.", true);
            return;
        }
        let Some(clip) = platform::clipboard_get() else {
            self.toast("There's nothing to paste.", true);
            return;
        };
        let sources: Vec<PathBuf> = clip.paths.into_iter().filter(|p| p.exists() || crate::archfs::is_inside(p)).collect();
        if sources.is_empty() {
            self.toast("The copied items no longer exist.", true);
            return;
        }
        let kind = if clip.cut { OpKind::Move } else { OpKind::Copy };
        // Cut and pasted back where it came from: nothing would happen, say so (and keep the cut for a real paste).
        if clip.cut && sources.iter().all(|p| p.parent() == Some(dest.as_path())) {
            self.toast("Destination is the same as origin.", true);
            return;
        }
        if clip.cut {
            platform::clipboard_clear();
            self.cut.clear();
        }
        self.spawn_op(OpRequest { kind, sources, dest: Some(dest), record: true });
    }

    /// A copy or move finished (paste, drag and drop, a drop from another app, "to the other pane"): a pane showing
    /// where it went selects everything that arrived and goes to the last of it; a pane showing the folder above (it
    /// went into a subfolder) selects that subfolder. Only panes that already show it: nothing navigates anywhere.
    /// Selects what a copy or move brought into a folder, in every pane showing it (or the folder itself, in a pane
    /// showing its parent). `keep`: the folder a copy came from; a pane there keeps its selection, unless the copy
    /// landed in that same folder.
    fn reveal_pasted(&mut self, dest: &std::path::Path, created: &[PathBuf], keep: Option<&std::path::Path>) {
        let names: Vec<String> = created.iter().filter(|p| p.parent() == Some(dest)).filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).collect();
        let folder = dest.file_name().map(|n| n.to_string_lossy().into_owned());
        for pane in self.ws.tab_mut().panes.iter_mut() {
            // A copy dropped onto a subfolder of the folder it came from keeps your selection: the subfolder shows where
            // the files went with its own "landed" highlight instead (ui::landed).
            if pane.search.is_some() || (keep == Some(pane.dir.as_path()) && pane.dir != dest) {
                continue;
            }
            let want = if pane.dir == dest && !names.is_empty() {
                names.clone()
            } else if dest.parent() == Some(pane.dir.as_path()) && folder.is_some() {
                vec![folder.clone().unwrap()]
            } else {
                continue;
            };
            pane.pending_select_many = want;
            pane.reload(&self.scanner, true);
        }
    }

    /// Ctrl+N: the template picked in Settings, or an empty text document when none is picked (or it's gone).
    fn default_new_file(&self) -> Cmd {
        let want = &self.settings.new_file_template;
        match self.templates.iter().find(|(n, _)| !want.is_empty() && n == want) {
            Some((_, p)) => Cmd::NewFromTemplate(p.clone()),
            None => Cmd::NewFile,
        }
    }

    /// A double-click on this file goes into it, like into a folder.
    fn opens_as_folder(&self, p: &std::path::Path) -> bool {
        self.settings.open_archives && crate::archfs::opens_by_default(p) && archive::cli().is_some() && p.is_file()
    }

    /// Unpacks or packs next to where things are (search results can come from several folders).
    fn archive_op(&mut self, kind: OpKind, paths: Vec<PathBuf>) {
        if kind == OpKind::CompressZip || kind == OpKind::Compress7z {
            if let Some(dest) = paths.first().and_then(|p| p.parent()).map(std::path::Path::to_path_buf) {
                self.spawn_op(OpRequest { kind, sources: paths, dest: Some(dest), record: true });
            }
            return;
        }
        let mut by_folder: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
        for p in paths {
            let Some(dir) = p.parent().map(std::path::Path::to_path_buf) else { continue };
            match by_folder.iter_mut().find(|(d, _)| *d == dir) {
                Some((_, v)) => v.push(p),
                None => by_folder.push((dir, vec![p])),
            }
        }
        for (dest, sources) in by_folder {
            self.spawn_op(OpRequest { kind, sources, dest: Some(dest), record: true });
        }
    }

    /// What a command means inside an archive. Files in there are taken out first for programs that open them, and
    /// whatever would change the archive isn't done. None: dealt with.
    fn in_archive(&mut self, cmd: Cmd) -> Option<Cmd> {
        use crate::archfs::{is_inside, is_place};
        let here = is_place(&self.ws.pane().dir);
        let inside = |v: &[PathBuf]| v.iter().any(|p| is_inside(p));
        let blocked = match &cmd {
            Cmd::Open(p) if is_inside(p) && !is_dir_in_archive(p) => {
                self.take_out(vec![p.clone()], |mut v| v.pop().map(Cmd::Open));
                return None;
            }
            Cmd::OpenWith(p) if is_inside(p) => {
                self.take_out(vec![p.clone()], |mut v| v.pop().map(Cmd::OpenWith));
                return None;
            }
            Cmd::OpenWithApp(p, app) if is_inside(p) => {
                let app = app.clone();
                self.take_out(vec![p.clone()], move |mut v| v.pop().map(|p| Cmd::OpenWithApp(p, app)));
                return None;
            }
            Cmd::Edit(v) if inside(v) => {
                self.take_out(v.clone(), |v| Some(Cmd::Edit(v)));
                return None;
            }
            Cmd::Yuva(v, queue) if inside(v) => {
                let queue = *queue;
                self.take_out(v.clone(), move |v| Some(Cmd::Yuva(v, queue)));
                return None;
            }
            // Let go where it came from: nothing meant by it.
            Cmd::DropOn { paths, dest, .. } if is_place(dest) && paths.iter().all(|p| p.parent() == Some(dest.as_path())) => return None,
            Cmd::Open(p) | Cmd::Navigate(p) if is_inside(p) => return Some(Cmd::Navigate(p.clone())),
            Cmd::DropOn { dest, .. } | Cmd::PasteInto(dest) => is_place(dest),
            Cmd::CopyToOther | Cmd::MoveToOther => false,
            Cmd::Cut | Cmd::Paste | Cmd::Trash | Cmd::Delete | Cmd::Shred | Cmd::Rename | Cmd::BatchRename | Cmd::NewFolder | Cmd::NewFile | Cmd::NewFromTemplate(_) => here,
            Cmd::TrashPaths(v) => inside(v),
            Cmd::LaunchWith { .. } | Cmd::Properties(_) | Cmd::NativeProperties(_) | Cmd::NativeMenu(_) | Cmd::TerminalHere(_) | Cmd::FolderIcon(_) | Cmd::FolderIconSet(..) | Cmd::FolderColor(..) | Cmd::SetWallpaper(..) | Cmd::OpenLinkLocation(_) if here => {
                self.toast("That doesn't work inside an archive. Copy it out first.", true);
                return None;
            }
            _ => false,
        };
        if blocked {
            let msg = if matches!(cmd, Cmd::Cut) { "Archives are read-only in Yile. Use Copy instead." } else { "Archives are read-only in Yile: copy out of them, not into them." };
            self.toast(msg, true);
            return None;
        }
        Some(cmd)
    }

    /// Unpacks files to a temporary folder (a job, so a big one shows its progress), then goes on with them.
    fn take_out(&mut self, paths: Vec<PathBuf>, then: impl FnOnce(Vec<PathBuf>) -> Option<Cmd> + Send + 'static) {
        let p = Arc::new(Progress::new("Extracting"));
        let id = self.jobs.add(crate::jobs::JobKind::Extract, p.clone(), Arc::default(), &paths, None);
        let (tx, out, wake) = (self.job_tx.clone(), self.taken_tx.clone(), self.wake.clone());
        let _ = std::thread::Builder::new().name("yile-take-out".into()).spawn(move || {
            let r = crate::sevenzip::take_out(&paths, &p);
            p.set_phase(crate::progress::phase::DONE);
            let end = match r {
                Ok((files, warning)) => {
                    if let Some(cmd) = then(files) {
                        let _ = out.send(cmd);
                    }
                    crate::jobs::JobEnd { text: warning.unwrap_or_default(), cancelled: false, errors: vec![] }
                }
                Err(_) if p.cancelled() => crate::jobs::JobEnd { text: "Cancelled.".into(), cancelled: true, errors: vec![] },
                Err(e) => crate::jobs::JobEnd { text: format!("Couldn't open it: {e}"), cancelled: false, errors: vec![(paths[0].clone(), e)] },
            };
            let _ = tx.send((id, end));
            wake();
        });
    }

    fn create_item(&mut self, folder: bool) {
        let dir = self.ws.pane().dir.clone();
        let target = unique_path(&dir, if folder { "New folder" } else { "Text Document.txt" }, folder);
        let made = if folder { std::fs::create_dir(&target) } else { std::fs::File::create(&target).map(|_| ()) };
        match made {
            Ok(()) => {
                let name = target.file_name().map(|n| n.to_string_lossy().into_owned());
                self.undo_push(if folder { "New folder" } else { "New file" }, Undo::Created(vec![target.clone()]));
                self.fresh_item = Some(target.clone());
                let p = self.ws.pane_mut();
                p.pending_select = name;
                p.pending_rename = true;
                p.reload(&self.scanner, true);
            }
            Err(e) => self.toast(format!("Couldn't create it: {e}"), true),
        }
    }

    fn apply_batch_rename(&mut self, pairs: Vec<(PathBuf, PathBuf)>) {
        if pairs.is_empty() {
            return;
        }
        let (done, errors) = crate::files::batch::run(&pairs);
        for (from, to) in &done {
            if to.is_dir() {
                crate::foldericons::follow_move(from, to);
            }
        }
        if let Some(e) = errors.first() {
            let more = if errors.len() > 1 { format!(" (and {} more)", errors.len() - 1) } else { String::new() };
            let what = if done.is_empty() { "Nothing was renamed" } else { "Some couldn't be renamed" };
            self.toast(format!("{what}: {e}{more}"), true);
        }
        if !done.is_empty() {
            let names: Vec<String> = done.iter().filter_map(|(_, to)| to.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
            self.undo_push(&format!("Rename of {} item(s)", done.len()), Undo::Renamed(done));
            let p = self.ws.pane_mut();
            p.pending_select_many = names;
        }
        let now = Instant::now();
        for p in self.ws.tab_mut().panes.iter_mut() {
            p.mark_changed(now);
        }
        self.ws.pane_mut().reload(&self.scanner, true);
    }

    /// Naming a new folder / file was cancelled (Esc): it was never wanted, so it goes (if it's still empty), and so
    /// does its undo step.
    fn discard_fresh_item(&mut self, cancelled: Option<String>) {
        let Some(path) = self.fresh_item.take() else { return };
        // Only when the name being cancelled is that new item's own (in the folder on screen).
        let same = cancelled.is_some_and(|n| path.file_name().is_some_and(|f| f.to_string_lossy() == n)) && path.parent() == Some(self.ws.pane().dir.as_path());
        if !same {
            return;
        }
        let empty = match std::fs::symlink_metadata(&path) {
            Ok(m) if m.is_dir() => std::fs::read_dir(&path).map(|mut d| d.next().is_none()).unwrap_or(false),
            Ok(m) => m.len() == 0,
            Err(_) => false,
        };
        if !empty {
            return;
        }
        let gone = if path.is_dir() { std::fs::remove_dir(&path) } else { std::fs::remove_file(&path) };
        if gone.is_ok() {
            if matches!(self.undo.last(), Some((_, Undo::Created(v))) if v.len() == 1 && v[0] == path) {
                self.undo.pop();
            }
            let p = self.ws.pane_mut();
            p.reload(&self.scanner, true);
        }
    }

    fn commit_rename(&mut self, text: String) {
        self.fresh_item = None;
        let Some(r) = self.ws.pane_mut().rename.take() else { return };
        let new = text.trim().to_owned();
        if new == r.original {
            return;
        }
        if let Err(e) = validate_name(&new) {
            self.toast(e, true);
            self.ws.pane_mut().rename = Some(crate::workspace::pane::Rename { id: r.id, original: r.original, text, fresh: true, group: r.group, brackets: 0 });
            return;
        }
        if !r.group.is_empty() {
            // Several selected: they all take the typed name, numbered in the order shown, each keeping its extension.
            let is_dir = r.group.iter().find(|i| i.name == r.original).is_some_and(|i| i.is_dir);
            let (_, ext) = crate::files::batch::split_name(&r.original, is_dir);
            let base = if !ext.is_empty() && new.len() > ext.len() && new[new.len() - ext.len()..].eq_ignore_ascii_case(ext) { &new[..new.len() - ext.len()] } else { new.as_str() };
            let exists = |p: &std::path::Path| std::fs::symlink_metadata(p).is_ok();
            let rows = crate::files::batch::plan(&r.group, Some(base), &Default::default(), &crate::files::batch::Finder::None, &exists);
            if let Some((it, row)) = r.group.iter().zip(&rows).find(|(_, row)| row.problem.is_some()) {
                let why = match &row.problem {
                    Some(crate::files::batch::Problem::Invalid(e)) => e.clone(),
                    _ => format!("\"{}\" is taken.", row.new_name),
                };
                self.toast(format!("Couldn't rename {}: {why}", it.name), true);
                return;
            }
            let pairs: Vec<(PathBuf, PathBuf)> = r
                .group
                .iter()
                .zip(&rows)
                .filter(|(it, row)| row.changes(it))
                .map(|(it, row)| (it.path.clone(), it.path.parent().map(|d| d.join(&row.new_name)).unwrap_or_else(|| PathBuf::from(&row.new_name))))
                .collect();
            self.apply_batch_rename(pairs);
            return;
        }
        // In search results the item can be in a subfolder; its id is then its path below the searched folder.
        let pane_dir = self.ws.pane().dir.clone();
        let from = self.ws.pane().listing.get(&r.id).map(|e| e.path.clone()).unwrap_or_else(|| pane_dir.join(&r.original));
        let dir = from.parent().map(|d| d.to_path_buf()).unwrap_or(pane_dir);
        let to = dir.join(&new);
        let new_id = match std::path::Path::new(&r.id).parent().filter(|p| !p.as_os_str().is_empty()) {
            Some(rel) => rel.join(&new).to_string_lossy().into_owned(),
            None => new.clone(),
        };
        let taken = name_taken(&from, &to);
        if taken && from.is_dir() && to.is_dir() {
            // Renaming a folder onto an existing one merges them.
            self.spawn_op(OpRequest { kind: OpKind::Merge, sources: vec![from], dest: Some(to), record: false });
            return;
        }
        let (to, new_id) = if taken && !to.is_dir() && !from.is_dir() {
            // A file onto an existing name: it gets " (1)", " (2)"... instead.
            let (stem, ext) = crate::files::batch::split_name(&new, false);
            let free = (1..).map(|n| format!("{stem} ({n}){ext}")).find(|n| std::fs::symlink_metadata(dir.join(n)).is_err()).unwrap_or_default();
            let id = match std::path::Path::new(&r.id).parent().filter(|p| !p.as_os_str().is_empty()) {
                Some(rel) => rel.join(&free).to_string_lossy().into_owned(),
                None => free.clone(),
            };
            (dir.join(&free), id)
        } else {
            (to, new_id)
        };
        if name_taken(&from, &to) {
            // Don't trap the user in the editor: leave it and point at the item that already has that name.
            self.toast(format!("\"{new}\" already exists here."), true);
            let p = self.ws.pane_mut();
            if p.listing.by_id.contains_key(&new_id) {
                p.select_only(&new_id);
                p.reveal = true;
            }
            return;
        }
        let renamed = {
            let _hands_off = crate::thumbs::let_go(vec![from.clone()]);
            std::fs::rename(&from, &to)
        };
        match renamed {
            Ok(()) => {
                if to.is_dir() {
                    crate::foldericons::follow_move(&from, &to);
                }
                self.undo_push("Rename", Undo::Rename { from: from.clone(), to: to.clone() });
                let p = self.ws.pane_mut();
                p.pending_select = Some(new_id);
                p.reload(&self.scanner, true);
            }
            Err(e) => self.toast(format!("Couldn't rename: {e}"), true),
        }
    }
}

fn cmd_kind(c: &Cmd) -> u8 {
    match c {
        Cmd::Cut => 1,
        Cmd::CopyToOther => 2,
        _ => 0,
    }
}

impl eframe::App for YileApp {
    /// While a drag inside Yile is going on, a right-click switches Move <-> Copy. The click is taken out of the input
    /// so nothing under the pointer opens a context menu.
    fn raw_input_hook(&mut self, _ctx: &Context, raw: &mut egui::RawInput) {
        // Wayland: the button release the compositor kept from us after a window move or a drag out.
        #[cfg(target_os = "linux")]
        crate::wl_dnd::raw_input_hook(raw, false);
        let Some(d) = self.drag.as_mut().filter(|d| d.ext_pos.is_none()) else { return };
        if self.settings.drag_toggle == crate::settings::DragToggle::Off {
            return;
        }
        raw.events.retain(|e| match e {
            egui::Event::PointerButton { button: egui::PointerButton::Secondary, pressed, .. } => {
                if *pressed {
                    d.flipped = !d.flipped;
                }
                false
            }
            _ => true,
        });
    }

    fn ui(&mut self, root: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx_owned = root.ctx().clone();
        let ctx = &ctx_owned;
        #[cfg(target_os = "linux")]
        if !self.wl_started {
            self.wl_started = true;
            let wake = self.wake.clone();
            if let Err(e) = crate::wl_dnd::init(frame, move || wake()) {
                self.toast(format!("Drag-and-drop is unavailable: {e}"), true);
            }
            // Plasma: tile against / centre the new window (Wayland apps can't place themselves).
            let dropped_tab = std::env::args().any(|a| a == "--pos");
            let centered = self.settings.window_start == crate::settings::WindowStart::Centered;
            crate::tile::kwin_arrange("yile", true, self.settings.tile_spawn && !dropped_tab, (centered && !dropped_tab).then_some(0.8));
        }
        #[cfg(target_os = "linux")]
        platform::set_native_ppp(ctx.native_pixels_per_point().unwrap_or(1.0));
        // Closing while file operations run: ask first (finish in the background, cancel them, or stay).
        if ctx.input(|i| i.viewport().close_requested()) && self.jobs.local_running().next().is_some() && !self.quit_ok {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.quit_ask = true;
            self.show_settings = false;
        }
        if self.quit_ask {
            self.quit_dialog(ctx);
        }
        if self.hwnd == 0 {
            self.hwnd = platform::window_hwnd(frame);
            // Started with --tile (from another Yile), or, with tiling on, against the topmost other Yile window
            // whoever started this one (the taskbar, Explorer, another app). Not a tab dragged out (--pos).
            let place = self.pending_tile.take().or_else(|| {
                let dropped_tab = std::env::args().any(|a| a == "--pos");
                (self.hwnd != 0 && self.settings.tile_spawn && !dropped_tab).then(|| crate::tile::sibling_place(self.hwnd, true)).flatten()
            });
            if let Some(place) = place.filter(|_| self.hwnd != 0) {
                crate::tile::apply(self.hwnd, place);
            }
            // Started by another program with a path (Reynard, Niffler, Yarn, a folder link): open in front of it.
            if self.hwnd != 0 && self.ephemeral {
                platform::raise_window();
            }
        }
        self.now = ctx.input(|i| i.time);
        if !self.ext_installed && self.hwnd != 0 {
            self.ext_installed = true;
            platform::ext_drag_install(self.hwnd, self.wake.clone());
        }
        self.poll(ctx);
        self.take_handed_over(ctx);
        let mut cmds: Vec<Cmd> = Vec::new();
        let (mouse_back, mouse_fwd) = ctx.input(|i| (i.pointer.button_pressed(PointerButton::Extra1), i.pointer.button_pressed(PointerButton::Extra2)));
        if mouse_back {
            cmds.push(Cmd::Back);
        }
        if mouse_fwd {
            cmds.push(Cmd::Forward);
        }
        self.thumbs.begin_frame();
        self.keys(ctx, &mut cmds);
        ui::draw(self, root, &mut cmds);
        self.follow_selection(ctx);
        self.external_events(ctx, &mut cmds);
        self.process_drag(ctx, &mut cmds);
        self.external_drops(ctx, &mut cmds);
        if let Some(m) = &self.drop_menu {
            if let Some(choice) = dialogs::drop_menu(ctx, m) {
                if let Some(m) = self.drop_menu.take() {
                    if let Some(copy) = choice {
                        cmds.push(Cmd::DropOn { paths: m.paths, dest: m.dest, copy });
                    }
                }
            }
        }

        if self.show_settings || self.settings_panel.visible {
            let mut open = self.show_settings;
            let cur = self.ws.pane().dir.clone();
            let titles: Vec<String> = self.sidebar.sections.iter().filter(|s| s.kind == crate::sidebar_cfg::SectionKind::Normal).map(|s| s.title.clone()).collect();
            let drives: Vec<(String, PathBuf)> = self
                .drives
                .iter()
                .filter(|d| d.mounted && !d.path.as_os_str().is_empty())
                .map(|d| {
                    let p = d.path.to_string_lossy();
                    let label = if d.label.is_empty() || d.label == p { p.into_owned() } else { format!("{} ({})", d.label, p) };
                    (label, d.path.clone())
                })
                .collect();
            let around = ui::settings_panel::Around { current_dir: &cur, sections: &titles, templates: &self.templates, drives: &drives };
            let out = ui::settings_panel::show(ctx, &mut open, self.between_bars, &mut self.settings_panel, &mut self.settings, &around);
            if out.changed {
                self.apply_settings(ctx);
                self.save_settings();
            }
            if out.restore_sidebar {
                self.sidebar = SidebarCfg::defaults(&self.places, &[]);
                self.sidebar_changed = true;
            }
            if out.default_icons {
                self.folder_icon = Some(crate::ui::foldericon_dlg::FolderIconDlg::for_defaults());
            }
            if let Some(drive) = out.color_rules {
                self.open_color_rules(drive.as_deref());
            }
            if out.clean_icons {
                let roots: Vec<std::path::PathBuf> = self.drives.iter().map(|d| d.path.clone()).collect();
                let n = crate::foldericons::clean_up(&roots);
                self.toast(if n == 0 { "Folder icon index: nothing to clean up.".to_owned() } else { format!("Folder icon index: forgot {n} folder(s) that are gone.") }, false);
            }
            if out.forget_views {
                self.view_mem.clear();
                self.view_mem_dirty = true;
                self.tile_mem.clear();
                if let Some(t) = self.tiles_sync.save(&self.tile_mem) {
                    self.tile_mem = t;
                }
                for tab in self.ws.tabs.iter_mut() {
                    for pane in tab.panes.iter_mut() {
                        pane.reset_tile_shape();
                        pane.layout = Default::default();
                    }
                }
            }
            self.show_settings = open;
        }
        // An archive's password: asked for by whatever is reading it (a listing, a job), which waits meanwhile.
        if self.prompt.as_ref().is_some_and(|p| matches!(p.kind, PromptKind::ArchivePassword(id) if !crate::archfs::is_asking(id))) {
            self.prompt = None;
        }
        if self.prompt.is_none() {
            if let Some((id, archive, again)) = crate::archfs::question() {
                let name = archive.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let title = if again { format!("Wrong password. Try again: {name}") } else { format!("Password for {name}") };
                self.prompt = Some(Prompt { title, text: String::new(), kind: PromptKind::ArchivePassword(id), fresh: true });
            }
        }
        if let Some(p) = self.prompt.as_mut() {
            if let Some(ok) = dialogs::prompt(ctx, p) {
                if let PromptKind::ArchivePassword(id) = p.kind {
                    // (As typed: a space can be part of it.)
                    let word = std::mem::take(&mut p.text);
                    crate::archfs::answer(id, (ok && !word.is_empty()).then_some(word));
                    self.prompt = None;
                } else if let Some(p) = self.prompt.take() {
                    let text = p.text.trim().to_owned();
                    if ok && !text.is_empty() {
                        match p.kind {
                            PromptKind::NewGroup => self.sidebar.new_section(&text),
                            PromptKind::NewSubGroup(si, at, indent) => self.sidebar.insert_group(si, at, indent, &text),
                            PromptKind::RenameSection(i) => {
                                if let Some(sec) = self.sidebar.sections.get_mut(i) {
                                    sec.title = text;
                                }
                            }
                            PromptKind::RenameItem(i, j) => {
                                if let Some(item) = self.sidebar.sections.get_mut(i).and_then(|s| s.items.get_mut(j)) {
                                    item.name = text;
                                }
                            }
                            PromptKind::ArchivePassword(_) => {}
                        }
                        self.sidebar_changed = true;
                    }
                }
            }
        }
        let mut props_result: Option<(bool, bool, bool)> = None;
        if let Some(w) = self.props.as_mut() {
            let out = dialogs::properties_window(ctx, w, &self.drives);
            let mut apply_err = None;
            if out.apply {
                if let Err(e) = w.apply() {
                    apply_err = Some(e);
                }
            }
            if out.change_app {
                // Windows' own chooser (modal); afterwards show what it is now.
                if let Some(first) = w.paths.first().cloned() {
                    if let Err(e) = platform::change_default_app(&first) {
                        apply_err = Some(e);
                    }
                    w.refresh_opens_with();
                }
            }
            if let Some(e) = apply_err {
                self.toast(e, true);
            }
            props_result = Some((out.close, out.native, out.apply));
        }
        if let Some((close, native, applied)) = props_result {
            if native {
                if let Some(w) = &self.props {
                    let paths = w.paths.clone();
                    let r = platform::show_properties(self.hwnd, &paths);
                    self.check(r);
                }
            }
            if applied {
                let now = Instant::now();
                for p in self.ws.tab_mut().panes.iter_mut() {
                    p.mark_changed(now);
                }
            }
            if close {
                self.props = None;
            }
        }
        if let Some(d) = self.folder_icon.as_mut() {
            if let Some(outcome) = crate::ui::foldericon_dlg::show(ctx, d) {
                if let (crate::ui::foldericon_dlg::Outcome::Apply, Some(d)) = (outcome, self.folder_icon.as_ref()) {
                    use crate::foldericons::Slot;
                    let errors: Vec<String> = if d.is_defaults() {
                        crate::foldericons::set_defaults(d.change(Slot::Normal), d.change(Slot::Loose)).err().into_iter().collect()
                    } else {
                        d.dirs.iter().filter_map(|dir| crate::foldericons::apply(dir, d.change(Slot::Normal), d.change(Slot::Loose), d.storage).err()).collect()
                    };
                    if let Some(e) = errors.first() {
                        let more = if errors.len() > 1 { format!(" (and {} more)", errors.len() - 1) } else { String::new() };
                        self.toast(format!("{e}{more}"), true);
                    }
                }
                self.folder_icon = None;
            }
        }
        if let Some(d) = self.batch_rename.as_mut() {
            if let Some(outcome) = crate::ui::rename_dlg::show(ctx, d) {
                self.batch_rename = None;
                if let crate::ui::rename_dlg::Outcome::Apply(pairs) = outcome {
                    self.apply_batch_rename(pairs);
                }
            }
        }
        if let Some(c) = &self.confirm {
            if let Some(yes) = dialogs::confirm(ctx, c) {
                if let Some(c) = self.confirm.take() {
                    if yes {
                        self.spawn_op(c.req);
                    }
                }
            }
        }
        for c in cmds {
            self.exec(ctx, c);
        }
        if self.settings != self.last_settings {
            if (self.settings.jump_list, &self.settings.jump_list_section) != (self.last_settings.jump_list, &self.last_settings.jump_list_section) {
                self.update_jump_list();
            }
            self.last_settings = self.settings.clone();
        }

        if self.sidebar_changed {
            self.sidebar_changed = false;
            self.sidebar.save();
            self.sidebar_stamp = sidebar_file_stamp();
            self.update_jump_list();
        }
        self.track_window(ctx);
        if self.last_session_check.elapsed() > Duration::from_secs(3) {
            self.last_session_check = Instant::now();
            self.save_session(false);
            // Any change made here (zoom, default view...) is saved within a few seconds, merged with other windows'.
            if std::mem::take(&mut self.settings_dirty) || self.settings_sync.differs(&self.settings) {
                self.save_settings();
            }
            if std::mem::take(&mut self.view_mem_dirty) {
                self.save_views();
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // The jobs go on without the window (go_background): everything is saved, and nothing gets cancelled.
        if crate::instance::in_background() {
            return;
        }
        self.save_all();
        // Copies still running when the window closes: cancelled, so the file being copied doesn't stay behind as a
        // .ycopy-part (finished files stay). Waits a moment for them to clean up.
        let running: Vec<Arc<Progress>> = self.jobs.local_running().map(|j| j.progress.clone()).collect();
        for p in &running {
            p.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let until = Instant::now() + Duration::from_secs(3);
        // Trashing, restoring, merging... in progress get the same moment to finish.
        while Instant::now() < until && (self.ops_running > 0 || running.iter().any(|p| p.phase() != crate::progress::phase::DONE)) {
            while self.op_rx.try_recv().is_ok() {
                self.ops_running = self.ops_running.saturating_sub(1);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// (Only called for places in archives; what's in them is known by then.)
fn is_dir_in_archive(p: &std::path::Path) -> bool {
    crate::archfs::split(p).is_some_and(|(a, inner)| crate::archfs::index(&a, &|| true).is_ok_and(|i| i.children(&inner).is_some()))
}

/// A temporary folder files dropped from 7-Zip or a browser were put in (platform: `stage`, `virtual_files`).
fn is_staging(dir: &std::path::Path) -> bool {
    dir.file_name().is_some_and(|n| n.to_string_lossy().starts_with("yile-drop-")) && dir.parent().is_some_and(|p| p == std::env::temp_dir())
}

/// When sidebar.json was last written (by any Yile window).
fn sidebar_file_stamp() -> Option<std::time::SystemTime> {
    std::fs::metadata(crate::config::config_dir().join("sidebar.json")).and_then(|m| m.modified()).ok()
}

/// Dropped paths as command-line arguments.
fn paths_as_args(paths: &[PathBuf]) -> Vec<String> {
    paths.iter().map(|p| p.to_string_lossy().into_owned()).collect()
}
