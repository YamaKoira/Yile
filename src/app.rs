use crate::{
    cmd::{Cmd, DragState, DropTarget},
    files::{
        naming::{unique_path, validate_name},
        ops::{OpKind, OpRequest, OpResult},
        scan::{ScanEvent, Scanner, Wake},
        watch::DirWatcher,
    },
    model::{GroupBy, SortKey},
    nav::drive_key,
    places::{self, Bookmark, Place},
    platform::{self, DragOutcome, DriveInfo},
    session::{Session, WindowState},
    settings::Settings,
    ui::{
        self,
        dialogs::{self, Confirm, CrumbMenu, Toast},
    },
    workspace::{
        pane::{clean_path_text, nearest_existing, Step},
        Workspace,
    },
};
use eframe::egui::{self, Context, Event, Key, Modifiers, Rect};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{
        mpsc::{channel, Receiver, Sender},
        Arc,
    },
    time::{Duration, Instant},
};

pub struct YileApp {
    pub settings: Settings,
    pub ws: Workspace,
    pub places: Vec<Place>,
    pub bookmarks: Vec<Bookmark>,
    pub drives: Vec<DriveInfo>,
    pub cut: HashSet<PathBuf>,
    pub clip_has_files: bool,
    pub drag: Option<DragState>,
    pub toasts: Vec<Toast>,
    pub confirm: Option<Confirm>,
    pub path_edit: Option<String>,
    pub path_focus: bool,
    pub filter_focus: bool,
    pub crumb_menu: Option<CrumbMenu>,
    pub show_settings: bool,
    pub ops_running: usize,
    pub pane_rects: Vec<Rect>,
    pub sidebar_width: f32,
    scanner: Scanner,
    scan_rx: Receiver<ScanEvent>,
    watcher: DirWatcher,
    op_tx: Sender<OpResult>,
    op_rx: Receiver<OpResult>,
    drives_tx: Sender<Vec<DriveInfo>>,
    drives_rx: Receiver<Vec<DriveInfo>>,
    drives_at: Instant,
    drives_busy: bool,
    wake: Wake,
    hwnd: isize,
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
    pub fn new(cc: &eframe::CreationContext<'_>, settings: Settings, session: Option<Session>) -> Self {
        platform::install_fonts(&cc.egui_ctx);
        ui::theme::apply(&cc.egui_ctx, settings.theme);
        let ctx = cc.egui_ctx.clone();
        let wake: Wake = Arc::new(move || ctx.request_repaint());
        let (scanner, scan_rx) = Scanner::new(wake.clone());
        let (op_tx, op_rx) = channel();
        let (drives_tx, drives_rx) = channel();
        let watcher = DirWatcher::new(wake.clone());
        let mut ws = match &session {
            Some(s) => Workspace::from_session(s, &scanner),
            None => Workspace::empty(),
        };
        if ws.tabs.is_empty() {
            ws.open_tab(places::home_dir(), settings.default_view.clone(), &scanner, true);
        }
        let sidebar_width = session.as_ref().map(|s| s.sidebar_width).filter(|w| *w > 100.0).unwrap_or(220.0);
        Self {
            last_settings: settings.clone(),
            settings,
            ws,
            places: places::load_places(),
            bookmarks: places::load_bookmarks(),
            drives: Vec::new(),
            cut: HashSet::new(),
            clip_has_files: false,
            drag: None,
            toasts: Vec::new(),
            confirm: None,
            path_edit: None,
            path_focus: false,
            filter_focus: false,
            crumb_menu: None,
            show_settings: false,
            ops_running: 0,
            pane_rects: Vec::new(),
            sidebar_width,
            scanner,
            scan_rx,
            watcher,
            op_tx,
            op_rx,
            drives_tx,
            drives_rx,
            drives_at: Instant::now() - Duration::from_secs(60),
            drives_busy: false,
            wake,
            hwnd: 0,
            now: 0.0,
            window: session.and_then(|s| s.window),
            saved_session: String::new(),
            last_session_check: Instant::now(),
            last_title: String::new(),
        }
    }

    // ---- small helpers ----------------------------------------------------------------------------------------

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

    fn spawn_op(&mut self, req: OpRequest) {
        self.ops_running += 1;
        let (tx, wake, hwnd) = (self.op_tx.clone(), self.wake.clone(), self.hwnd);
        let _ = std::thread::Builder::new().name("yile-op".into()).spawn(move || {
            let error = platform::run_file_op(&req, hwnd).err();
            let _ = tx.send(OpResult { request: req, error });
            wake();
        });
    }

    fn snapshot(&self) -> Session {
        Session { tabs: self.ws.snapshot(), active_tab: self.ws.active, window: self.window, sidebar_width: self.sidebar_width }
    }

    fn save_session(&mut self, force: bool) {
        let json = self.snapshot().to_json();
        if force || json != self.saved_session {
            Session::save_json(&json);
            self.saved_session = json;
        }
    }

    // ---- per-frame plumbing -----------------------------------------------------------------------------------

    fn poll(&mut self, ctx: &Context) {
        let now = Instant::now();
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
            for p in self.ws.tab_mut().panes.iter_mut() {
                if changed.contains(&p.dir) {
                    p.mark_changed(now);
                }
            }
        }
        while let Ok(r) = self.op_rx.try_recv() {
            self.ops_running = self.ops_running.saturating_sub(1);
            match r.error {
                Some(e) => self.toast(e, true),
                None => {
                    let n = r.request.sources.len();
                    let msg = match r.request.kind {
                        OpKind::Copy => format!("Copied {n} item(s)"),
                        OpKind::Move => format!("Moved {n} item(s)"),
                        OpKind::Trash => format!("Moved {n} item(s) to the Recycle Bin"),
                        OpKind::Delete => format!("Deleted {n} item(s)"),
                    };
                    self.toast(msg, false);
                }
            }
            for p in self.ws.tab_mut().panes.iter_mut() {
                p.mark_changed(now);
            }
        }
        while let Ok(d) = self.drives_rx.try_recv() {
            self.drives = d;
            self.drives_busy = false;
        }
        if !self.drives_busy && now.duration_since(self.drives_at) > Duration::from_secs(6) {
            self.drives_busy = true;
            self.drives_at = now;
            let (tx, wake) = (self.drives_tx.clone(), self.wake.clone());
            let _ = std::thread::spawn(move || {
                let _ = tx.send(platform::list_drives());
                wake();
            });
        }
        let sc = self.scanner.clone();
        let mut timer = false;
        for p in self.ws.tab_mut().panes.iter_mut() {
            p.tick(&sc, now);
            timer |= p.needs_timer();
        }
        if timer {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        ctx.request_repaint_after(Duration::from_secs(6));
        let wanted: HashSet<PathBuf> = self.ws.tab().panes.iter().map(|p| p.dir.clone()).collect();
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
        if self.confirm.is_some() || ctx.wants_keyboard_input() {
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
        if take_key(ctx, Key::N).is_some_and(|m| m.command && m.shift) {
            cmds.push(Cmd::NewFolder);
        }
        if take_key(ctx, Key::R).is_some_and(|m| m.command) || take_key(ctx, Key::F5).is_some() {
            cmds.push(Cmd::Refresh);
        }
        if take_key(ctx, Key::F2).is_some() {
            cmds.push(Cmd::Rename);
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
            cmds.push(if m.shift { Cmd::Delete } else { Cmd::Trash });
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
        let nav_keys = [
            (Key::ArrowUp, Step::Up),
            (Key::ArrowDown, Step::Down),
            (Key::ArrowLeft, Step::Prev),
            (Key::ArrowRight, Step::Next),
            (Key::Home, Step::Home),
            (Key::End, Step::End),
            (Key::PageUp, Step::PageUp),
            (Key::PageDown, Step::PageDown),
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
                } else if matches!(step, Step::Prev | Step::Next) && !icons {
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
        if !typed.is_empty() && typed.chars().all(|c| !c.is_control()) && self.ws.pane().rename.is_none() {
            self.ws.pane_mut().type_ahead(&typed, now);
        }
    }

    // ---- drag and drop ----------------------------------------------------------------------------------------

    fn process_drag(&mut self, ctx: &Context, cmds: &mut Vec<Cmd>) {
        let mods = ctx.input(|i| i.modifiers);
        if let Some(d) = &self.drag {
            let inside = ctx.input(|i| i.pointer.latest_pos().is_some_and(|p| i.screen_rect().contains(p)));
            if !inside && self.settings.native_drag_out && ctx.input(|i| i.pointer.primary_down()) {
                let paths = d.paths.clone();
                self.drag = None;
                match platform::native_drag(self.hwnd, &paths) {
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
            let from_dir = d.from_dir.clone();
            let copy = match &d.hover {
                Some(DropTarget::Folder(dest)) => self.drop_is_copy(&from_dir, dest, mods),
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
                        let copy = self.drop_is_copy(&d.from_dir, &dest, mods);
                        cmds.push(Cmd::DropOn { paths: d.paths, dest, copy });
                    }
                    Some(DropTarget::Bookmarks) => {
                        for p in d.paths.into_iter().filter(|p| p.is_dir()) {
                            cmds.push(Cmd::AddBookmark(p));
                        }
                    }
                    None => {}
                }
            }
        }
    }

    /// Explorer's rule: Ctrl copies, Shift moves, otherwise move within a drive and copy across drives.
    fn drop_is_copy(&self, from: &std::path::Path, dest: &std::path::Path, m: Modifiers) -> bool {
        if m.command {
            true
        } else if m.shift {
            false
        } else {
            drive_key(from) != drive_key(dest)
        }
    }

    fn external_drops(&mut self, ctx: &Context, cmds: &mut Vec<Cmd>) {
        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
        let ptr = ctx.input(|i| i.pointer.latest_pos());
        let idx = ptr.and_then(|p| self.pane_rects.iter().position(|r| r.contains(p))).unwrap_or(self.ws.tab().active);
        let dest = self.ws.tab().panes.get(idx).map(|p| p.dir.clone());
        if hovering {
            if let Some(d) = &dest {
                if let Some(r) = self.pane_rects.get(idx) {
                    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::new("yile_drop_overlay")));
                    p.rect_stroke(r.shrink(3.0), 8.0, egui::Stroke::new(2.0_f32, ui::theme::accent(true)));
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
        match cmd {
            Cmd::Open(p) => {
                if p.is_dir() {
                    self.nav(p);
                } else {
                    let r = platform::open_path(&p);
                    self.check(r);
                }
            }
            Cmd::OpenInNewTab(p) => {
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
                    for (p, is_dir) in items {
                        if is_dir {
                            self.exec(ctx, Cmd::OpenInNewTab(p));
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
                if p.is_file() {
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
                    let (dir, view) = (tab.panes[0].dir.clone(), tab.panes[0].view.clone());
                    let mut p = crate::workspace::pane::Pane::new(id, dir, view);
                    p.load(&sc);
                    tab.panes.push(p);
                    tab.active = 1;
                } else {
                    let keep = tab.active.min(tab.panes.len() - 1);
                    let p = tab.panes.remove(keep);
                    tab.panes.clear();
                    tab.panes.push(p);
                    tab.active = 0;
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
            Cmd::DropOn { paths, dest, copy } => {
                let paths: Vec<PathBuf> = paths.into_iter().filter(|p| p.exists() && !(dest.starts_with(p)) && (copy || p.parent() != Some(dest.as_path()))).collect();
                if paths.is_empty() {
                    return;
                }
                self.spawn_op(OpRequest { kind: if copy { OpKind::Copy } else { OpKind::Move }, sources: paths, dest: Some(dest) });
            }
            Cmd::RunOp(req) => self.spawn_op(req),
            Cmd::Trash | Cmd::Delete => {
                let permanent = matches!(cmd, Cmd::Delete);
                let paths = self.ws.pane().selected_paths();
                if paths.is_empty() {
                    return;
                }
                let kind = if permanent { OpKind::Delete } else { OpKind::Trash };
                let req = OpRequest { kind, sources: paths.clone(), dest: None };
                if permanent || self.settings.confirm_trash {
                    let names: Vec<String> = paths.iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
                    self.confirm = Some(Confirm {
                        title: if permanent { "Delete permanently?".into() } else { "Move to Recycle Bin?".into() },
                        text: if permanent { format!("{} item(s) will be deleted for good. This can't be undone.", paths.len()) } else { format!("Move {} item(s) to the Recycle Bin?", paths.len()) },
                        names,
                        yes: if permanent { "Delete".into() } else { "Move to Recycle Bin".into() },
                        danger: permanent,
                        req,
                    });
                } else {
                    self.spawn_op(req);
                }
            }
            Cmd::Rename => {
                if !self.ws.pane_mut().begin_rename() {
                    self.toast("Select a single item to rename.", true);
                }
            }
            Cmd::CancelRename => self.ws.pane_mut().rename = None,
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
                let r = platform::show_properties(self.hwnd, &paths);
                self.check(r);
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
                if !self.bookmarks.iter().any(|b| b.path == p) {
                    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string());
                    self.bookmarks.push(Bookmark { name, path: p });
                    places::save_bookmarks(&self.bookmarks);
                }
            }
            Cmd::RemoveBookmark(i) => {
                if i < self.bookmarks.len() {
                    self.bookmarks.remove(i);
                    places::save_bookmarks(&self.bookmarks);
                }
            }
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
            }
            Cmd::OpenSettings => self.show_settings = !self.show_settings,
        }
    }

    fn refresh_active_tab(&mut self, now: Instant) {
        for p in self.ws.tab_mut().panes.iter_mut() {
            p.mark_changed(now);
        }
    }

    fn paste_into(&mut self, dest: PathBuf) {
        let Some(clip) = platform::clipboard_get() else {
            self.toast("There's nothing to paste.", true);
            return;
        };
        let sources: Vec<PathBuf> = clip.paths.into_iter().filter(|p| p.exists()).collect();
        if sources.is_empty() {
            self.toast("The copied items no longer exist.", true);
            return;
        }
        let kind = if clip.cut { OpKind::Move } else { OpKind::Copy };
        if clip.cut {
            platform::clipboard_clear();
            self.cut.clear();
        }
        self.spawn_op(OpRequest { kind, sources, dest: Some(dest) });
    }

    fn create_item(&mut self, folder: bool) {
        let dir = self.ws.pane().dir.clone();
        let target = unique_path(&dir, if folder { "New folder" } else { "New text document.txt" }, folder);
        let made = if folder { std::fs::create_dir(&target) } else { std::fs::File::create(&target).map(|_| ()) };
        match made {
            Ok(()) => {
                let name = target.file_name().map(|n| n.to_string_lossy().into_owned());
                let p = self.ws.pane_mut();
                p.pending_select = name;
                p.pending_rename = true;
                p.reload(&self.scanner, true);
            }
            Err(e) => self.toast(format!("Couldn't create it: {e}"), true),
        }
    }

    fn commit_rename(&mut self, text: String) {
        let Some(r) = self.ws.pane_mut().rename.take() else { return };
        let new = text.trim().to_owned();
        if new == r.original {
            return;
        }
        if let Err(e) = validate_name(&new) {
            self.toast(e, true);
            self.ws.pane_mut().rename = Some(crate::workspace::pane::Rename { original: r.original, text, fresh: true });
            return;
        }
        let dir = self.ws.pane().dir.clone();
        let (from, to) = (dir.join(&r.original), dir.join(&new));
        if to.exists() && !r.original.eq_ignore_ascii_case(&new) {
            self.toast(format!("\"{new}\" already exists in this folder."), true);
            self.ws.pane_mut().rename = Some(crate::workspace::pane::Rename { original: r.original, text, fresh: true });
            return;
        }
        match std::fs::rename(&from, &to) {
            Ok(()) => {
                let p = self.ws.pane_mut();
                p.pending_select = Some(new);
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
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        if self.hwnd == 0 {
            self.hwnd = platform::window_hwnd(frame);
        }
        self.now = ctx.input(|i| i.time);
        self.poll(ctx);
        let mut cmds: Vec<Cmd> = Vec::new();
        self.keys(ctx, &mut cmds);
        ui::draw(self, ctx, &mut cmds);
        self.process_drag(ctx, &mut cmds);
        self.external_drops(ctx, &mut cmds);

        if self.show_settings {
            let mut open = true;
            if dialogs::settings_window(ctx, &mut open, &mut self.settings) {
                ui::theme::apply(ctx, self.settings.theme);
                self.settings.save();
            }
            self.show_settings = open;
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
            self.last_settings = self.settings.clone();
        }

        self.track_window(ctx);
        if self.last_session_check.elapsed() > Duration::from_secs(3) {
            self.last_session_check = Instant::now();
            self.save_session(false);
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_session(true);
        self.settings.save();
    }
}
