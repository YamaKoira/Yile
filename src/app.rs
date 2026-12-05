use crate::{filesystem::enumerate_directory, state::{Bookmark, FileEntry, Grouping, Selection, ViewMode}};
use eframe::egui;
use std::{path::PathBuf, sync::mpsc::{self, Receiver, Sender}};

struct DirectoryResult { path: PathBuf, result: std::io::Result<Vec<FileEntry>> }

pub struct YileApp {
    pub current_path: PathBuf,
    pub path_text: String,
    pub editing_path: bool,
    pub entries: Vec<FileEntry>,
    pub selected_paths: Selection,
    pub selection_anchor: Option<PathBuf>,
    pub view_mode: ViewMode,
    pub grouping: Grouping,
    pub drag_path: Option<PathBuf>,
    pub bookmarks: Vec<Bookmark>,
    pub drives: Vec<PathBuf>,
    pub loading: bool,
    pub error: Option<String>,
    tx: Sender<DirectoryResult>,
    rx: Receiver<DirectoryResult>,
    bookmark_file: PathBuf,
}

impl YileApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        crate::ui::apply_dark_theme(&cc.egui_ctx);
        let current_path = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("C:\\"));
        let (tx, rx) = mpsc::channel();
        let bookmark_file = directories::ProjectDirs::from("", "Yama", "Yile")
            .map(|dirs| dirs.config_dir().join("bookmarks.txt"))
            .unwrap_or_else(|| PathBuf::from("bookmarks.txt"));
        let bookmarks = load_bookmarks(&bookmark_file);
        let drives = discover_drives();
        let mut app = Self {
            path_text: current_path.to_string_lossy().into_owned(), current_path, editing_path: false,
            entries: Vec::new(), selected_paths: Selection::new(), selection_anchor: None,
            view_mode: ViewMode::Details, grouping: Grouping::None, drag_path: None,
            bookmarks, drives, loading: false, error: None,
            tx, rx, bookmark_file,
        };
        app.request_directory();
        app
    }

    pub fn navigate(&mut self, path: PathBuf) {
        if !path.is_dir() { self.error = Some(format!("Not a directory: {}", path.display())); return; }
        self.current_path = path;
        self.selected_paths.clear();
        self.selection_anchor = None;
        self.path_text = self.current_path.to_string_lossy().into_owned();
        self.editing_path = false;
        self.error = None;
        self.request_directory();
    }

    pub fn go_parent(&mut self) {
        if let Some(parent) = self.current_path.parent().map(PathBuf::from) { self.navigate(parent); }
    }

    pub fn navigate_text_path(&mut self) {
        let path = PathBuf::from(self.path_text.trim());
        self.navigate(path);
    }

    fn request_directory(&mut self) {
        let path = self.current_path.clone();
        let tx = self.tx.clone();
        self.loading = true;
        std::thread::spawn(move || {
            let result = enumerate_directory(&path);
            let _ = tx.send(DirectoryResult { path, result });
        });
    }

    pub fn add_bookmark(&mut self) { self.add_bookmark_path(self.current_path.clone()); }

    pub fn add_bookmark_path(&mut self, path: PathBuf) {
        if self.bookmarks.iter().any(|b| b.path == path) { return; }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        self.bookmarks.push(Bookmark { name, path });
        self.save_bookmarks();
    }

    pub fn remove_bookmark(&mut self, index: usize) {
        if index < self.bookmarks.len() { self.bookmarks.remove(index); self.save_bookmarks(); }
    }

    fn save_bookmarks(&self) {
        if let Some(parent) = self.bookmark_file.parent() { let _ = std::fs::create_dir_all(parent); }
        let data = self.bookmarks.iter().map(|b| format!("{}\t{}", b.name.replace('\t', " "), b.path.display())).collect::<Vec<_>>().join("\n");
        let _ = std::fs::write(&self.bookmark_file, data);
    }

    fn poll_directory(&mut self) {
        while let Ok(message) = self.rx.try_recv() {
            if message.path == self.current_path {
                self.loading = false;
                match message.result { Ok(entries) => { self.entries = entries; self.error = None; }, Err(e) => { self.entries.clear(); self.error = Some(format!("Could not read directory: {e}")); } }
            }
        }
    }
}

impl eframe::App for YileApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_directory();
        crate::ui::draw(self, ctx);
        if self.loading { ctx.request_repaint_after(std::time::Duration::from_millis(100)); }
    }
}

fn load_bookmarks(path: &PathBuf) -> Vec<Bookmark> {
    let contents = match std::fs::read_to_string(path) { Ok(c) => c, Err(_) => return Vec::new() };
    contents.lines().filter_map(|line| {
        let (name, path) = line.split_once('\t')?;
        Some(Bookmark { name: name.to_owned(), path: PathBuf::from(path) })
    }).filter(|b| b.path.is_dir()).collect()
}

fn discover_drives() -> Vec<PathBuf> {
    #[cfg(target_os = "windows")]
    { (b'C'..=b'Z').map(|letter| PathBuf::from(format!("{}:\\", letter as char))).filter(|p| p.exists()).collect() }
    #[cfg(not(target_os = "windows"))]
    { vec![PathBuf::from("/")] }
}
