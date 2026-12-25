use crate::{
    files::scan::{ScanEvent, Scanner, SearchJob, SearchProgress},
    model::{FileEntry, Listing, ViewMode, ViewSettings},
    nav::History,
    platform, places,
    ui::pane_view::LayoutCache,
};
use eframe::egui::Pos2;
use std::{
    collections::{HashMap, HashSet},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{atomic::{AtomicBool, Ordering}, Arc},
    time::{Duration, Instant},
};

/// Settings > "Include subfolders when filtering" (new panes start with it). Kept in sync by the app.
pub static SEARCH_SUBFOLDERS_DEFAULT: AtomicBool = AtomicBool::new(false);
/// Where the view was in a folder when it was left: brought back by Back/Forward (experimental).
#[derive(Clone, Debug, Default)]
pub struct Place {
    pub scroll: (f32, f32),
    pub selected: Vec<String>,
    pub cursor: Option<String>,
}

/// A search through the subfolders (filter text + "Include subfolders"); the listing holds its results.
pub struct Search {
    /// The lower-cased filter text it searches for.
    pub query: String,
    pub hidden: bool,
    pub progress: Arc<SearchProgress>,
    /// The person pressed Stop.
    pub stopped: bool,
}

/// Tile shapes the Minimal Icons view can take (width / height).
pub const TILE_SHAPES: [f32; 6] = [1.0, 4.0 / 3.0, 1.6, 16.0 / 9.0, 0.75, 2.0 / 3.0];

/// The tile shape for a folder from the shapes of its first thumbnails: the common shape most of them are closest
/// to, if at least 60% agree; square otherwise (a mixed folder looks as it always did).
pub fn pick_tile_shape(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 1.0;
    }
    let mut counts = [0usize; TILE_SHAPES.len()];
    for &a in samples {
        let nearest = (0..TILE_SHAPES.len())
            .min_by(|&i, &j| (a.ln() - TILE_SHAPES[i].ln()).abs().total_cmp(&(a.ln() - TILE_SHAPES[j].ln()).abs()))
            .unwrap_or(0);
        counts[nearest] += 1;
    }
    let (best, n) = counts.iter().enumerate().max_by_key(|(_, n)| **n).map(|(i, n)| (i, *n)).unwrap_or((0, 0));
    if n * 10 >= samples.len() * 6 { TILE_SHAPES[best] } else { 1.0 }
}

pub struct Rename {
    /// The entry being renamed (see `FileEntry::id`).
    pub id: String,
    /// Its name as it was.
    pub original: String,
    pub text: String,
    pub fresh: bool,
    /// Several items selected: they all get the typed name, numbered "name (1)", "name (2)"... in the order shown
    /// (empty: only this one).
    pub group: Vec<crate::files::batch::Item>,
    /// Closing brackets put in by themselves and not typed over yet (see ui::brackets).
    pub brackets: u32,
}

pub struct Band {
    pub start: Pos2,
    pub base: HashSet<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    Prev,
    Next,
    Up,
    Down,
    Home,
    End,
}

/// One folder view: where it is, how it's displayed, what's selected, and the state of its background scan.
pub struct Pane {
    pub id: u64,
    pub dir: PathBuf,
    pub history: History,
    pub view: ViewSettings,
    pub filter: String,
    /// The filter also searches every subfolder (the toggle next to the filter box).
    pub recursive: bool,
    /// Set while the listing shows search results instead of the folder's own items.
    pub search: Option<Search>,
    search_due: Option<Instant>,
    prune_at: Option<Instant>,
    /// Minimal Icons view: the folder's tile shape (width / height); 0 = not decided yet (square meanwhile).
    pub tile_aspect: f32,
    tile_samples: Vec<f32>,
    tile_seen: HashSet<PathBuf>,
    tile_first: Option<Instant>,
    /// (listing generation, how many items can have a thumbnail).
    tile_total: (u64, usize),
    /// Just decided: the app remembers it for this folder.
    pub tile_decided: Option<f32>,
    /// The folder's right-click menu was open last frame (the selection is drawn greyer meanwhile).
    pub bg_menu_open: bool,
    pub listing: Listing,
    pub collapsed: HashSet<String>,
    pub selected: HashSet<String>,
    pub anchor: Option<String>,
    pub cursor: Option<String>,
    pub sel_count: usize,
    pub sel_dirs: usize,
    pub sel_bytes: u64,
    /// Tells one selection from another (the same items give the same number, in any order).
    pub sel_key: u64,
    pub loading: bool,
    /// The listing generation last told to loose.rs (the folder's own loose-files answer, for the sidebar).
    pub loose_fed: u64,
    pub error: Option<String>,
    pub rename: Option<Rename>,
    pub reveal: bool,
    pub pending_select: Option<String>,
    /// Per folder: the item the cursor was on when we left it, so coming back (Back, a breadcrumb, a bookmark)
    /// lands on it again instead of at the top with nothing selected.
    pub left_on: HashMap<PathBuf, String>,
    /// Select these (ids) once the folder is reloaded (after a batch rename).
    pub pending_select_many: Vec<String>,
    pub pending_rename: bool,
    pub layout: LayoutCache,
    pub reset_scroll: bool,
    /// Places left behind, per folder (this session only).
    places: HashMap<PathBuf, Place>,
    /// Back/Forward arrived here: put this place back once the folder is listed.
    pending_place: Option<Place>,
    /// The scroll offset to apply on the next frame (taken by the view).
    pub restore_scroll: Option<(f32, f32)>,
    pub scroll_x: f32,
    /// The vertical scroll position (Details / Icons), for scrolling during a drag.
    pub scroll_y: f32,
    /// For double-click detection that restarts whenever the folder changes.
    pub last_click: Option<(String, Instant)>,
    pub band: Option<Band>,
    pub dirty: bool,
    pub refresh_at: Option<Instant>,
    typeahead: String,
    typeahead_at: Instant,
    gen: u64,
    scan_buf: Vec<FileEntry>,
    scan_silent: bool,
    scanning: bool,
    last_rebuild: Instant,
    refresh_again: bool,
    /// When the running scan started, and how long the last one took (with sorting): refreshes because something
    /// in the folder changed wait longer in folders that are slow to list, so a folder that's being filled (a
    /// download of thousands of files) isn't listed over and over without a break.
    scan_started: Instant,
    scan_took: Duration,
}

/// Somewhere a pane can go: a folder, all trashes together, or a place in an archive.
fn is_folder(p: &Path) -> bool {
    p.is_dir() || crate::trash::is_all(p) || crate::archfs::is_place(p)
}

pub fn nearest_existing(p: &Path) -> PathBuf {
    if crate::trash::is_all(p) || crate::archfs::is_place(p) {
        return p.to_path_buf();
    }
    let mut cur = p.to_path_buf();
    loop {
        if cur.is_dir() {
            return cur;
        }
        match cur.parent() {
            Some(parent) if parent != cur => cur = parent.to_path_buf(),
            _ => return places::home_dir(),
        }
    }
}

/// Turns what a person typed into a path: strips quotes, expands `~`, fixes a bare drive letter.
/// Fills in environment variables like the Run box does: %APPDATA%, %LOCALAPPDATA%\Temp,
/// and on Linux also $HOME / ${XDG_CONFIG_HOME}. Unknown names are left as typed.
pub fn expand_env(text: &str) -> String {
    let lookup = |name: &str| std::env::var_os(name).map(|v| v.to_string_lossy().into_owned());
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) if j > 0 => match lookup(&after[..j]) {
                Some(v) => {
                    out.push_str(&v);
                    rest = &after[j + 1..];
                }
                None => {
                    out.push('%');
                    rest = after;
                }
            },
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    if cfg!(windows) {
        return out;
    }
    // $NAME and ${NAME}
    let mut done = String::new();
    let mut rest = out.as_str();
    while let Some(i) = rest.find('$') {
        done.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let (name, tail) = if let Some(b) = after.strip_prefix('{') {
            match b.find('}') {
                Some(j) => (&b[..j], &b[j + 1..]),
                None => ("", after),
            }
        } else {
            let end = after.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(after.len());
            (&after[..end], &after[end..])
        };
        match (!name.is_empty()).then(|| lookup(name)).flatten() {
            Some(v) => {
                done.push_str(&v);
                rest = tail;
            }
            None => {
                done.push('$');
                rest = after;
            }
        }
    }
    done.push_str(rest);
    done
}

pub fn clean_path_text(text: &str) -> PathBuf {
    let expanded = expand_env(text.trim().trim_matches('"'));
    let t = expanded.trim();
    if t == "~" {
        return places::home_dir();
    }
    if let Some(rest) = t.strip_prefix("~/").or_else(|| t.strip_prefix("~\\")) {
        return places::home_dir().join(rest);
    }
    let bytes = t.as_bytes();
    if bytes.len() == 2 && bytes[1] == b':' {
        return PathBuf::from(format!("{t}\\"));
    }
    let trimmed = if t.len() > 3 { t.trim_end_matches(['\\', '/']) } else { t };
    PathBuf::from(trimmed)
}

impl Pane {
    pub fn new(id: u64, dir: PathBuf, view: ViewSettings) -> Self {
        Self {
            id,
            dir,
            history: History::default(),
            view,
            filter: String::new(),
            recursive: SEARCH_SUBFOLDERS_DEFAULT.load(Ordering::Relaxed),
            search: None,
            search_due: None,
            prune_at: None,
            tile_aspect: 0.0,
            tile_samples: Vec::new(),
            tile_seen: HashSet::new(),
            tile_first: None,
            tile_total: (u64::MAX, 0),
            tile_decided: None,
            bg_menu_open: false,
            listing: Listing::default(),
            collapsed: HashSet::new(),
            selected: HashSet::new(),
            anchor: None,
            cursor: None,
            sel_count: 0,
            sel_dirs: 0,
            sel_bytes: 0,
            sel_key: 0,
            loading: false,
            loose_fed: u64::MAX,
            error: None,
            rename: None,
            reveal: false,
            pending_select: None,
            left_on: HashMap::new(),
            pending_select_many: Vec::new(),
            pending_rename: false,
            layout: LayoutCache::default(),
            reset_scroll: false,
            places: HashMap::new(),
            pending_place: None,
            restore_scroll: None,
            scroll_x: 0.0,
            scroll_y: 0.0,
            last_click: None,
            band: None,
            dirty: false,
            refresh_at: None,
            typeahead: String::new(),
            typeahead_at: Instant::now(),
            gen: 0,
            scan_buf: Vec::new(),
            scan_silent: false,
            scanning: false,
            last_rebuild: Instant::now(),
            refresh_again: false,
            scan_started: Instant::now(),
            scan_took: Duration::ZERO,
        }
    }

    // ---- navigation -------------------------------------------------------------------------------------------

    /// First load of a freshly created pane.
    pub fn load(&mut self, sc: &Scanner) {
        self.start_scan(sc, false);
    }

    pub fn go(&mut self, dir: PathBuf, sc: &Scanner, record: bool) -> Result<(), String> {
        if platform::is_network_path(&dir) {
            return Err("Network locations aren't supported in Yile.".into());
        }
        if !is_folder(&dir) {
            return Err(format!("Can't find the folder {}", dir.display()));
        }
        if dir == self.dir {
            self.reload(sc, true);
            return Ok(());
        }
        if record {
            self.history.visit(self.dir.clone());
        }
        // Remember where we were in the folder we're leaving (search results aren't the folder's own items).
        if self.search.is_none() {
            if let Some(c) = self.cursor.clone().or_else(|| self.selected.iter().next().cloned()) {
                if self.left_on.len() > 500 {
                    self.left_on.clear();
                }
                self.left_on.insert(self.dir.clone(), c);
            }
            if self.places.len() > 300 {
                self.places.clear();
            }
            let place = Place { scroll: (self.scroll_x, self.scroll_y), selected: self.selected.iter().cloned().collect(), cursor: self.cursor.clone() };
            self.places.insert(self.dir.clone(), place);
        }
        // Going to a folder above this one: the subfolder we came out of. Elsewhere: what we were on last time.
        // Callers that want something else selected set pending_select after this.
        let came_from = self
            .dir
            .strip_prefix(&dir)
            .ok()
            .and_then(|rest| rest.components().next())
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .or_else(|| self.left_on.get(&dir).cloned());
        self.dir = dir;
        self.filter.clear();
        self.end_search_state();
        self.reset_tile_shape();
        self.clear_selection();
        self.last_click = None;
        self.rename = None;
        self.error = None;
        self.reset_scroll = true;
        self.listing.clear();
        self.layout = LayoutCache::default();
        self.start_scan(sc, false);
        self.pending_select = came_from;
        self.pending_place = None;
        Ok(())
    }

    /// Back/Forward: go there and put the view back where it was left (scroll position and the whole selection).
    fn go_restoring(&mut self, dir: PathBuf, sc: &Scanner) -> Result<(), String> {
        self.go(dir, sc, false)?;
        // With nothing selected there when we left, the usual highlight (the folder we came out of) still applies;
        // only the scroll position comes back.
        if let Some(place) = self.places.get(&self.dir).cloned() {
            if !place.selected.is_empty() {
                self.pending_select = None;
            }
            self.pending_place = Some(place);
        }
        Ok(())
    }

    pub fn go_up(&mut self, sc: &Scanner) -> Result<(), String> {
        let Some(parent) = self.dir.parent().map(Path::to_path_buf) else { return Ok(()) };
        self.go(parent, sc, true)
    }

    pub fn go_back(&mut self, sc: &Scanner) -> Result<(), String> {
        while let Some(target) = self.history.back(self.dir.clone()) {
            if is_folder(&target) {
                return self.go_restoring(target, sc);
            }
        }
        Ok(())
    }

    pub fn go_forward(&mut self, sc: &Scanner) -> Result<(), String> {
        while let Some(target) = self.history.forward(self.dir.clone()) {
            if is_folder(&target) {
                return self.go_restoring(target, sc);
            }
        }
        Ok(())
    }

    pub fn reload(&mut self, sc: &Scanner, silent: bool) {
        if self.scanning {
            self.refresh_again = true;
        } else {
            self.start_scan(sc, silent);
        }
    }

    fn start_scan(&mut self, sc: &Scanner, silent: bool) {
        self.gen += 1;
        self.scanning = true;
        self.scan_started = Instant::now();
        self.scan_silent = silent;
        self.scan_buf.clear();
        if !silent {
            self.loading = true;
        }
        match self.search.as_mut() {
            Some(search) => {
                search.progress.cancel.store(true, Ordering::Relaxed);
                search.progress = Arc::new(SearchProgress::default());
                search.stopped = false;
                let job = SearchJob { root: self.dir.clone(), needle: search.query.clone(), show_hidden: search.hidden, progress: search.progress.clone() };
                sc.spawn_search(job, self.id, self.gen);
            }
            None => sc.spawn(self.dir.clone(), self.id, self.gen),
        }
    }

    pub fn mark_changed(&mut self, now: Instant) {
        if self.search.is_some() {
            // Re-walking a whole tree on every change in the folder would never settle; just drop results that are
            // gone (deleted, moved away). F5 searches again.
            if self.prune_at.is_none() {
                self.prune_at = Some(now + Duration::from_millis(250));
            }
            return;
        }
        if self.refresh_at.is_none() {
            self.refresh_at = Some(now + self.refresh_delay());
        }
    }

    /// How long a change waits before the folder is listed again: 250 ms, or twice what listing it takes (at most
    /// 2 s), so listing never takes more than about a third of the time while a folder keeps changing.
    fn refresh_delay(&self) -> Duration {
        (self.scan_took * 2).clamp(Duration::from_millis(250), Duration::from_secs(2))
    }

    // ---- tile shape (Minimal Icons view) ----------------------------------------------------------------------

    pub fn reset_tile_shape(&mut self) {
        self.tile_aspect = 0.0;
        self.tile_samples.clear();
        self.tile_seen.clear();
        self.tile_first = None;
        self.tile_total = (u64::MAX, 0);
    }

    /// Wants thumbnail shapes: the folder's tile shape isn't decided yet.
    pub fn wants_tile_samples(&self) -> bool {
        self.tile_aspect == 0.0
    }

    /// A thumbnail was drawn: its shape counts towards the folder's tile shape.
    pub fn note_thumb_shape(&mut self, path: &Path, w: f32, h: f32) {
        if self.tile_aspect != 0.0 || w <= 0.0 || h <= 0.0 || !self.tile_seen.insert(path.to_path_buf()) {
            return;
        }
        self.tile_first.get_or_insert_with(Instant::now);
        self.tile_samples.push(w / h);
    }

    /// Decides once enough thumbnails were seen: a dozen, or all the folder has; or after a few seconds with at
    /// least four (some files never make a thumbnail).
    pub fn decide_tile_shape(&mut self) {
        if self.tile_aspect != 0.0 || self.tile_samples.is_empty() {
            return;
        }
        if self.tile_total.0 != self.listing.gen {
            let n = self.listing.raw.iter().filter(|e| !e.is_dir && crate::thumbs::Thumbs::wants_thumb(&e.ext)).count();
            self.tile_total = (self.listing.gen, n);
        }
        let need = self.tile_total.1.clamp(1, 12);
        let waited = self.tile_first.is_some_and(|t| t.elapsed() > Duration::from_secs(3)) && self.tile_samples.len() >= 4;
        if self.tile_samples.len() >= need || waited {
            let a = pick_tile_shape(&self.tile_samples);
            self.tile_aspect = a;
            self.tile_decided = Some(a);
            self.layout = LayoutCache::default();
        }
    }

    // ---- search through subfolders ---------------------------------------------------------------------------

    /// What the search should be right now: (lower-cased text, show hidden), or None for the plain folder view.
    fn wanted_search(&self) -> Option<(String, bool)> {
        let q = self.filter.trim().to_lowercase();
        (self.recursive && !q.is_empty() && !crate::trash::is_trash_dir(&self.dir)).then_some((q, self.view.show_hidden))
    }

    /// The filter text, the toggle or the hidden setting changed: search again soon (typing restarts the wait).
    pub fn search_changed(&mut self, now: Instant, delay_ms: u64) {
        self.search_due = Some(now + Duration::from_millis(delay_ms));
    }

    pub fn is_searching(&self) -> bool {
        self.search.is_some() && self.scanning
    }

    pub fn stop_search(&mut self) {
        if let Some(s) = self.search.as_mut() {
            if self.scanning {
                s.progress.cancel.store(true, Ordering::Relaxed);
                s.stopped = true;
            }
        }
    }

    fn end_search_state(&mut self) {
        if let Some(s) = self.search.take() {
            s.progress.cancel.store(true, Ordering::Relaxed);
        }
        self.search_due = None;
        self.prune_at = None;
        if self.view.sort == crate::model::SortKey::Folder {
            self.view.sort = crate::model::SortKey::Name;
        }
    }

    fn apply_search(&mut self, sc: &Scanner) {
        let want = self.wanted_search();
        let have = self.search.as_ref().map(|s| (s.query.clone(), s.hidden));
        if want == have {
            return;
        }
        let was_search = self.search.is_some();
        self.clear_selection();
        self.rename = None;
        self.reset_scroll = true;
        self.refresh_again = false;
        match want {
            Some((query, hidden)) => {
                if let Some(s) = self.search.take() {
                    s.progress.cancel.store(true, Ordering::Relaxed);
                }
                self.search = Some(Search { query, hidden, progress: Arc::new(SearchProgress::default()), stopped: false });
                self.listing.clear();
                self.layout = LayoutCache::default();
                self.start_scan(sc, false);
            }
            None if was_search => {
                self.end_search_state();
                // Back to the folder's own items; the results stay up until they arrive.
                self.start_scan(sc, true);
            }
            None => {}
        }
    }

    fn prune_gone(&mut self) {
        // Checking every result costs a disk call each; past this many, wait for F5 instead.
        if self.listing.raw.len() > 20_000 || crate::archfs::is_place(&self.dir) {
            return;
        }
        let before = self.listing.raw.len();
        self.listing.raw.retain(|e| std::fs::symlink_metadata(&e.path).is_ok());
        if self.listing.raw.len() != before {
            self.rebuild();
            self.prune_selection();
        }
    }

    pub fn handle_scan(&mut self, ev: ScanEvent, sc: &Scanner) {
        match ev {
            ScanEvent::Chunk { gen, entries, .. } => {
                if gen != self.gen {
                    return;
                }
                if self.scan_silent {
                    self.scan_buf.extend(entries);
                } else {
                    self.listing.raw.extend(entries);
                    self.dirty = true;
                }
            }
            ScanEvent::Done { gen, error, .. } => {
                if gen != self.gen {
                    return;
                }
                self.scanning = false;
                self.loading = false;
                match error {
                    None => {
                        if self.scan_silent {
                            self.listing.raw = std::mem::take(&mut self.scan_buf);
                        }
                        self.error = None;
                    }
                    Some((ErrorKind::NotFound, _)) if self.scan_silent => {
                        // The folder we were looking at is gone: fall back to the closest parent that still exists.
                        self.dir = match crate::archfs::split(&self.dir) {
                            // (The archive was changed, and this folder isn't in it any more.)
                            Some((archive, inner)) if !inner.is_empty() => archive,
                            _ => nearest_existing(&self.dir),
                        };
                        self.listing.clear();
                        self.start_scan(sc, false);
                        return;
                    }
                    Some((kind, msg)) => {
                        self.error = Some(match kind {
                            ErrorKind::PermissionDenied => "Access is denied.".to_owned(),
                            ErrorKind::NotFound => "This folder no longer exists.".to_owned(),
                            _ => msg,
                        });
                        self.listing.raw.clear();
                    }
                }
                self.rebuild();
                self.scan_took = self.scan_started.elapsed();
                self.prune_selection();
                let place = self.pending_place.take();
                if let Some(place) = place.clone().filter(|pl| !pl.selected.is_empty()) {
                    // Items deleted meanwhile are simply left out; the cursor falls back to the last one still here.
                    let ids: Vec<String> = place.selected.into_iter().filter(|id| self.listing.by_id.contains_key(id)).collect();
                    let cursor = place.cursor.filter(|c| self.listing.by_id.contains_key(c)).or_else(|| ids.last().cloned());
                    self.selected = ids.into_iter().collect();
                    self.anchor = cursor.clone();
                    self.cursor = cursor;
                    self.restore_scroll = Some(place.scroll);
                    // After the scroll is back, the cursor is brought into view only if it ended up off screen.
                    self.reveal = self.cursor.is_some();
                    self.refresh_selection_summary();
                } else if let Some(place) = place {
                    self.restore_scroll = Some(place.scroll);
                }
                // A rescan is already queued (something changed while this one ran): a listing made before the items
                // waiting to be selected existed mustn't use the wish up. It waits for the next listing instead.
                // (Making two new folders in a row hit this: the first one's refresh was still running when the second
                // was made, so it showed up as "New folder" without the rename box.)
                let later = self.refresh_again;
                if later && self.pending_select_many.iter().any(|id| !self.listing.by_id.contains_key(id)) {
                    // Left as is for the next listing.
                } else if !self.pending_select_many.is_empty() {
                    let ids: HashSet<String> = std::mem::take(&mut self.pending_select_many).into_iter().filter(|id| self.listing.by_id.contains_key(id)).collect();
                    // The cursor (and the scroll) goes to the last of them as they're listed.
                    let last = self.listing.shown.iter().rev().map(|&i| &self.listing.raw[i].id).find(|id| ids.contains(*id)).cloned().or_else(|| ids.iter().next().cloned());
                    if let Some(last) = last {
                        self.selected = ids.into_iter().collect();
                        self.anchor = Some(last.clone());
                        self.cursor = Some(last);
                        self.reveal = true;
                        self.refresh_selection_summary();
                    }
                }
                if later && self.pending_select.as_ref().is_some_and(|id| self.listing.get(id).is_none()) {
                    // Not listed yet: kept (with its rename wish) for the queued rescan.
                } else if let Some(id) = self.pending_select.take() {
                    if let Some(name) = self.listing.get(&id).map(|e| e.name.clone()) {
                        self.selected.clear();
                        self.selected.insert(id.clone());
                        self.anchor = Some(id.clone());
                        self.cursor = Some(id.clone());
                        self.reveal = true;
                        if self.pending_rename {
                            self.rename = Some(Rename { id, original: name.clone(), text: name, fresh: true, group: Vec::new(), brackets: 0 });
                        }
                        self.refresh_selection_summary();
                    }
                }
                if self.pending_select.is_none() {
                    self.pending_rename = false;
                }
                if self.refresh_again {
                    self.refresh_again = false;
                    if self.pending_select.is_some() || !self.pending_select_many.is_empty() {
                        // Something you just made waits to be selected: list again right away.
                        self.start_scan(sc, true);
                    } else if self.refresh_at.is_none() {
                        self.refresh_at = Some(Instant::now() + self.refresh_delay());
                    }
                }
            }
        }
    }

    pub fn tick(&mut self, sc: &Scanner, now: Instant) {
        if self.search_due.is_some_and(|t| now >= t) {
            self.search_due = None;
            self.apply_search(sc);
        }
        if self.prune_at.is_some_and(|t| now >= t) {
            self.prune_at = None;
            if self.search.is_some() {
                self.prune_gone();
            }
        }
        if let Some(t) = self.refresh_at {
            if now >= t {
                self.refresh_at = None;
                self.reload(sc, true);
            }
        }
        if self.dirty && (!self.scanning || now.duration_since(self.last_rebuild) > Duration::from_millis(150)) {
            self.rebuild();
        }
    }

    pub fn needs_timer(&self) -> bool {
        self.refresh_at.is_some() || self.search_due.is_some() || self.prune_at.is_some() || (self.dirty && self.scanning)
    }

    pub fn rebuild(&mut self) {
        self.listing.rebuild(&self.view, &self.filter, &self.collapsed);
        self.dirty = false;
        self.last_rebuild = Instant::now();
        self.refresh_selection_summary();
    }

    // ---- selection --------------------------------------------------------------------------------------------

    fn refresh_selection_summary(&mut self) {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let (mut count, mut dirs, mut bytes, mut key) = (0, 0, 0u64, 0u64);
        if !self.selected.is_empty() {
            for e in &self.listing.raw {
                if self.selected.contains(&e.id) {
                    count += 1;
                    let mut h = DefaultHasher::new();
                    (&e.id, e.size).hash(&mut h);
                    key = key.wrapping_add(h.finish());
                    if e.is_dir {
                        dirs += 1;
                    } else {
                        bytes += e.size;
                    }
                }
            }
        }
        self.sel_count = count;
        self.sel_dirs = dirs;
        self.sel_bytes = bytes;
        self.sel_key = key;
    }

    fn prune_selection(&mut self) {
        let by = &self.listing.by_id;
        self.selected.retain(|n| by.contains_key(n));
        if self.cursor.as_ref().is_some_and(|n| !by.contains_key(n)) {
            self.cursor = None;
        }
        if self.anchor.as_ref().is_some_and(|n| !by.contains_key(n)) {
            self.anchor = None;
        }
        self.refresh_selection_summary();
    }

    pub fn clear_selection(&mut self) {
        self.selected.clear();
        self.anchor = None;
        self.cursor = None;
        self.refresh_selection_summary();
    }

    pub fn select_only(&mut self, name: &str) {
        self.selected.clear();
        self.selected.insert(name.to_owned());
        self.anchor = Some(name.to_owned());
        self.cursor = Some(name.to_owned());
        self.refresh_selection_summary();
    }

    pub fn toggle(&mut self, name: &str) {
        if !self.selected.remove(name) {
            self.selected.insert(name.to_owned());
        }
        self.anchor = Some(name.to_owned());
        self.cursor = Some(name.to_owned());
        self.refresh_selection_summary();
    }

    pub fn select_range(&mut self, to: &str, additive: bool) {
        let Some(to_pos) = self.listing.shown_pos(to) else { return };
        let from_pos = self.anchor.as_deref().and_then(|a| self.listing.shown_pos(a)).unwrap_or(to_pos);
        if !additive {
            self.selected.clear();
        }
        let (lo, hi) = (from_pos.min(to_pos), from_pos.max(to_pos));
        for k in lo..=hi {
            self.selected.insert(self.listing.raw[self.listing.shown[k]].id.clone());
        }
        if self.anchor.is_none() {
            self.anchor = Some(to.to_owned());
        }
        self.cursor = Some(to.to_owned());
        self.refresh_selection_summary();
    }

    pub fn click(&mut self, name: &str, shift: bool, ctrl: bool) {
        match (shift, ctrl) {
            (true, c) => self.select_range(name, c),
            (false, true) => self.toggle(name),
            (false, false) => self.select_only(name),
        }
    }

    pub fn select_all(&mut self) {
        self.selected = self.listing.shown.iter().map(|&i| self.listing.raw[i].id.clone()).collect();
        self.refresh_selection_summary();
    }

    pub fn invert_selection(&mut self) {
        let all: HashSet<String> = self.listing.shown.iter().map(|&i| self.listing.raw[i].id.clone()).collect();
        self.selected = all.difference(&self.selected).cloned().collect();
        self.refresh_selection_summary();
    }

    pub fn select_group(&mut self, gi: usize) {
        if let Some(g) = self.listing.groups.get(gi) {
            self.selected = g.items.iter().map(|&i| self.listing.raw[i].id.clone()).collect();
            self.refresh_selection_summary();
        }
    }

    pub fn set_band_selection(&mut self, names: Vec<String>) {
        let mut set = self.band.as_ref().map(|b| b.base.clone()).unwrap_or_default();
        set.extend(names);
        if set != self.selected {
            self.selected = set;
            self.refresh_selection_summary();
        }
    }

    pub fn step_cursor(&mut self, step: Step, shift: bool, ctrl: bool) {
        let n = self.listing.shown.len();
        if n == 0 {
            return;
        }
        let cols = self.layout.cols.max(1);
        // Icons: up/down jump a whole row, left/right one cell. List (columns): up/down one entry, left/right a column.
        let (vstep, hstep) = match self.view.mode {
            ViewMode::Icons => (cols, 1),
            ViewMode::List => (1, cols),
            ViewMode::Details => (1, 1),
        };
        let cur = self.cursor.as_deref().and_then(|c| self.listing.shown_pos(c));
        let target = match (step, cur) {
            (Step::Home, _) => 0,
            (Step::End, _) => n - 1,
            (_, None) => 0,
            (Step::Prev, Some(p)) => p.saturating_sub(hstep),
            (Step::Next, Some(p)) => (p + hstep).min(n - 1),
            (Step::Up, Some(p)) => p.saturating_sub(vstep),
            (Step::Down, Some(p)) => (p + vstep).min(n - 1),
        };
        let name = self.listing.raw[self.listing.shown[target]].id.clone();
        if shift {
            self.select_range(&name, false);
        } else if ctrl {
            self.cursor = Some(name);
        } else {
            self.select_only(&name);
        }
        self.reveal = true;
    }

    /// A jump-to-file name is being typed (a key went in less than 0.9 s ago).
    pub fn typing_ahead(&self, now: Instant) -> bool {
        !self.typeahead.is_empty() && now.duration_since(self.typeahead_at) <= Duration::from_millis(900)
    }

    /// Type-to-select: typing "pho" jumps to the first item starting with "pho".
    pub fn type_ahead(&mut self, text: &str, now: Instant) {
        if now.duration_since(self.typeahead_at) > Duration::from_millis(900) {
            self.typeahead.clear();
        }
        self.typeahead_at = now;
        self.typeahead.push_str(&text.to_lowercase());
        let buf = self.typeahead.clone();
        let n = self.listing.shown.len();
        if n == 0 {
            return;
        }
        let start = if buf.chars().count() == 1 {
            self.cursor.as_deref().and_then(|c| self.listing.shown_pos(c)).map(|p| p + 1).unwrap_or(0)
        } else {
            0
        };
        for off in 0..n {
            let k = (start + off) % n;
            let e = &self.listing.raw[self.listing.shown[k]];
            if e.key.starts_with(&buf) {
                let name = e.id.clone();
                self.select_only(&name);
                self.reveal = true;
                return;
            }
        }
    }

    pub fn selected_entries(&self) -> Vec<&FileEntry> {
        self.listing.raw.iter().filter(|e| self.selected.contains(&e.id)).collect()
    }

    pub fn selected_paths(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = self.selected_entries().into_iter().map(|e| e.path.clone()).collect();
        v.sort();
        v
    }

    /// The selected entries in the order they're shown (any not shown, e.g. in a collapsed group, after them).
    pub fn selected_in_order(&self) -> Vec<&FileEntry> {
        let l = &self.listing;
        let mut order: Vec<usize> = l.shown.iter().copied().filter(|&i| l.raw.get(i).is_some_and(|e| self.selected.contains(&e.id))).collect();
        for (i, e) in l.raw.iter().enumerate() {
            if self.selected.contains(&e.id) && !order.contains(&i) {
                order.push(i);
            }
        }
        order.into_iter().map(|i| &l.raw[i]).collect()
    }

    /// F2: edit the name in place. With several selected, the item under the cursor (or the first) is edited and the
    /// others follow its new name, numbered.
    pub fn begin_rename(&mut self) -> bool {
        let chosen = self.selected_in_order();
        let Some(first) = chosen.first() else { return false };
        let target = self.cursor.as_ref().and_then(|c| chosen.iter().find(|e| &e.id == c)).unwrap_or(first);
        let (id, name) = (target.id.clone(), target.name.clone());
        let group: Vec<crate::files::batch::Item> = if chosen.len() > 1 {
            chosen.iter().map(|e| crate::files::batch::Item { path: e.path.clone(), name: e.name.clone(), is_dir: e.is_dir }).collect()
        } else {
            Vec::new()
        };
        self.cursor = Some(id.clone());
        self.rename = Some(Rename { id, original: name.clone(), text: name, fresh: true, group, brackets: 0 });
        self.reveal = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::scan::Scanner;
    use std::sync::{mpsc::Receiver, Arc};

    fn pane_with(names: &[&str]) -> Pane {
        let mut p = Pane::new(1, PathBuf::from("/x"), ViewSettings::default());
        p.listing.raw = names.iter().map(|n| FileEntry::synthetic(n, false, 10, None)).collect();
        p.rebuild();
        p
    }

    fn pump(p: &mut Pane, sc: &Scanner, rx: &Receiver<ScanEvent>) {
        loop {
            let ev = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let done = matches!(ev, ScanEvent::Done { .. });
            p.handle_scan(ev, sc);
            if done {
                break;
            }
        }
    }

    #[test]
    fn range_and_toggle_selection() {
        let mut p = pane_with(&["a", "b", "c", "d"]);
        p.click("b", false, false);
        p.click("d", true, false);
        assert_eq!(p.sel_count, 3);
        p.click("c", false, true);
        assert_eq!(p.sel_count, 2);
        assert_eq!(p.sel_bytes, 20);
        p.invert_selection();
        assert!(p.selected.contains("c") && p.selected.contains("a"));
    }

    #[test]
    fn keyboard_steps_and_typeahead() {
        let mut p = pane_with(&["alpha", "beta", "bravo", "charlie"]);
        p.step_cursor(Step::Next, false, false);
        assert_eq!(p.cursor.as_deref(), Some("alpha"));
        p.step_cursor(Step::Next, true, false);
        assert_eq!(p.sel_count, 2);
        p.step_cursor(Step::End, false, false);
        assert_eq!(p.cursor.as_deref(), Some("charlie"));
        let now = Instant::now();
        p.type_ahead("b", now);
        assert_eq!(p.cursor.as_deref(), Some("beta"));
        p.type_ahead("r", now);
        assert_eq!(p.cursor.as_deref(), Some("bravo"));
    }

    #[test]
    fn navigates_scans_and_selects_where_we_came_from() {
        let root = std::env::temp_dir().join(format!("yile-pane-{}", std::process::id()));
        std::fs::create_dir_all(root.join("child")).unwrap();
        std::fs::write(root.join("child/f.txt"), b"1").unwrap();
        let (sc, rx) = Scanner::new(Arc::new(|| {}));
        let mut p = Pane::new(1, root.clone(), ViewSettings::default());
        p.load(&sc);
        pump(&mut p, &sc, &rx);
        assert_eq!(p.listing.shown.len(), 1);
        p.go(root.join("child"), &sc, true).unwrap();
        pump(&mut p, &sc, &rx);
        assert_eq!(p.listing.raw[0].name, "f.txt");
        p.go_up(&sc).unwrap();
        pump(&mut p, &sc, &rx);
        assert!(p.selected.contains("child"));
        p.go_back(&sc).unwrap();
        pump(&mut p, &sc, &rx);
        assert_eq!(p.dir, root.join("child"));
        // Back out of a deeper folder (not Up): still lands on the folder we came out of.
        std::fs::create_dir_all(root.join("child/deep/deeper")).unwrap();
        p.go(root.join("child/deep/deeper"), &sc, true).unwrap();
        pump(&mut p, &sc, &rx);
        p.go(root.clone(), &sc, true).unwrap();
        pump(&mut p, &sc, &rx);
        assert!(p.selected.contains("child"));
        // Back to a folder that isn't above: lands on what the cursor was on when we left it.
        p.go_back(&sc).unwrap();
        pump(&mut p, &sc, &rx);
        p.go_back(&sc).unwrap();
        pump(&mut p, &sc, &rx);
        assert_eq!(p.dir, root.join("child"));
        assert!(p.selected.contains("deep"));
        assert!(p.go(root.join("nope"), &sc, true).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn tile_shape_follows_the_majority() {
        let wide = vec![16.0 / 9.0; 10];
        assert_eq!(pick_tile_shape(&wide), 16.0 / 9.0);
        // 1920x1200 and 1920x1080 screenshots mixed: close enough shapes still pick one of them.
        let mut mix = vec![1.6; 3];
        mix.extend([16.0 / 9.0; 9]);
        assert_eq!(pick_tile_shape(&mix), 16.0 / 9.0);
        let phone = vec![0.75; 8];
        assert_eq!(pick_tile_shape(&phone), 0.75);
        // No clear majority: square, as before.
        let mixed = [16.0 / 9.0, 16.0 / 9.0, 0.75, 0.75, 1.0, 2.0 / 3.0];
        assert_eq!(pick_tile_shape(&mixed), 1.0);
        assert_eq!(pick_tile_shape(&[]), 1.0);
    }

    #[test]
    fn subfolder_search_comes_and_goes() {
        let root = std::env::temp_dir().join(format!("yile-psearch-{}", std::process::id()));
        std::fs::create_dir_all(root.join("x")).unwrap();
        std::fs::create_dir_all(root.join("y")).unwrap();
        std::fs::write(root.join("x/note.txt"), b"1").unwrap();
        std::fs::write(root.join("y/note.txt"), b"22").unwrap();
        std::fs::write(root.join("other.txt"), b"3").unwrap();
        let (sc, rx) = Scanner::new(Arc::new(|| {}));
        let mut p = Pane::new(1, root.clone(), ViewSettings::default());
        p.load(&sc);
        pump(&mut p, &sc, &rx);
        assert_eq!(p.listing.shown.len(), 3);

        p.recursive = true;
        p.filter = "note".into();
        let now = Instant::now();
        p.search_changed(now, 0);
        p.tick(&sc, now);
        assert!(p.search.is_some());
        pump(&mut p, &sc, &rx);
        p.rebuild();
        let sep = std::path::MAIN_SEPARATOR;
        let mut ids: Vec<String> = p.listing.shown.iter().map(|&i| p.listing.raw[i].id.clone()).collect();
        ids.sort();
        assert_eq!(ids, [format!("x{sep}note.txt"), format!("y{sep}note.txt")]);
        // Same name, still two separate items.
        p.select_all();
        assert_eq!(p.sel_count, 2);
        assert_eq!(p.sel_bytes, 3);
        p.click(&format!("y{sep}note.txt"), false, false);
        assert_eq!(p.selected_paths(), [root.join("y").join("note.txt")]);
        assert!(p.begin_rename());
        assert_eq!(p.rename.as_ref().unwrap().original, "note.txt");

        // Toggle off: back to the folder's own items.
        p.recursive = false;
        p.search_changed(now, 0);
        p.tick(&sc, now);
        assert!(p.search.is_none());
        pump(&mut p, &sc, &rx);
        assert_eq!(p.listing.raw.len(), 3);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn path_text_cleaning() {
        assert_eq!(clean_path_text("  \"C:\\Users\\x\\\"  "), PathBuf::from("C:\\Users\\x"));
        assert_eq!(clean_path_text("D:"), PathBuf::from("D:\\"));
        assert_eq!(clean_path_text("C:\\"), PathBuf::from("C:\\"));
    }
}

#[cfg(test)]
mod env_tests {
    use super::expand_env;
    #[test]
    fn variables_are_filled_in() {
        std::env::set_var("YILE_T_DIR", "/x/y");
        assert_eq!(expand_env("%YILE_T_DIR%"), "/x/y");
        assert_eq!(expand_env("%YILE_T_DIR%/Temp"), "/x/y/Temp");
        assert_eq!(expand_env("%NOPE_NOT_SET%/a"), "%NOPE_NOT_SET%/a");
        assert_eq!(expand_env("100% sure"), "100% sure");
        if !cfg!(windows) {
            assert_eq!(expand_env("$YILE_T_DIR/a"), "/x/y/a");
            assert_eq!(expand_env("${YILE_T_DIR}b"), "/x/yb");
            assert_eq!(expand_env("cost $5"), "cost $5");
        }
    }
}
