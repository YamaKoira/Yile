use crate::{config, model::ViewSettings};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Theme {
    #[default]
    Dark,
    Light,
}

/// Where the window opens.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum WindowStart {
    /// Same size and place on screen as when it was last closed.
    #[default]
    Remember,
    /// The last size, in the middle of the main monitor.
    Centered,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Startup {
    /// Reopen the tabs and window as they were.
    #[default]
    Restore,
    /// Always start in `start_path`.
    Folder,
    Home,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Spacing {
    /// Icons view: cells are as tight as they get. Names sit on a picture's lower edge (dark strip), or under a smaller
    /// type icon.
    Minimal,
    Small,
    #[default]
    Medium,
    Large,
}

impl Spacing {
    pub fn step(self) -> f32 {
        match self {
            Spacing::Minimal | Spacing::Small => 0.0,
            Spacing::Medium => 1.0,
            Spacing::Large => 2.0,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum LabelLen {
    Small,
    #[default]
    Medium,
    Long,
}

impl LabelLen {
    /// Most characters a List column will make room for; longer names are cut with an ellipsis.
    pub fn chars(self) -> usize {
        match self {
            LabelLen::Small => 20,
            LabelLen::Medium => 32,
            LabelLen::Long => 56,
        }
    }
}

/// Which selected folders get their size counted for the bottom bar.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CountFolders {
    Off,
    /// Only on drives known to be SSDs: it reads through everything inside, which keeps a hard drive busy.
    #[default]
    Ssd,
    Always,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Ellipsis {
    /// "this is a very lo…"
    #[default]
    End,
    /// "this is a v…ame.png" (keeps the extension visible)
    Middle,
}

/// What a plain drop (no Shift or Ctrl) does.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum DropDefault {
    /// Windows' rule: move on the same drive, copy to another drive.
    #[default]
    Windows,
    /// Always move, also to another drive (Ctrl still copies).
    Move,
}

/// Right-click while dragging toggles copy / move (same choices as Yuva).
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum DragToggle {
    Off,
    /// Edit the drag thread's keyboard-state table.
    #[default]
    ThreadState,
    /// Hold down a real Ctrl or Shift key.
    KeyInjection,
}

impl DragToggle {
    /// 0 = off, 1 = thread state, 2 = key injection (for the drag-out code).
    pub fn mode(self) -> u8 {
        match self {
            DragToggle::Off => 0,
            DragToggle::ThreadState => 1,
            DragToggle::KeyInjection => 2,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Settings {
    pub label_len: LabelLen,
    pub ellipsis: Ellipsis,
    /// Delete moves files into Yile's own trash (`.ycore\trash`) instead of the Windows Recycle Bin.
    pub use_yile_trash: bool,
    /// Dropping a web link downloads it (Ctrl keeps a .url shortcut).
    pub allow_url_drops: bool,
    /// Dropping files onto a program or script (.exe, .bat, .sh, .lua...) starts it with them, like Explorer.
    pub drop_on_programs: bool,
    /// Icon size in Icons view, synced across every folder.
    pub icon_size: f32,
    /// Icon size of a row in Details/List view (text scales with it), synced across every folder.
    pub row_size: f32,
    pub spacing: Spacing,
    pub hide_single_tab_bar: bool,
    pub list_thumbnails: bool,
    /// Ask Move/Copy in a menu under the cursor after a drop instead of following Shift/Ctrl.
    pub ask_on_drop: bool,
    /// A plain drop: Windows' rule or always move.
    pub drop_default: DropDefault,
    /// Right-click while dragging switches Move <-> Copy.
    pub drag_toggle: DragToggle,
    pub theme: Theme,
    /// Yile's own colour (selection, links, highlights): red, green, blue. None = the usual blue.
    pub accent: Option<[u8; 3]>,
    /// The frame around an archive's contents, its tab and the mark in the path bar. None = amber.
    pub archive_color: Option<[u8; 3]>,
    pub startup: Startup,
    pub window_start: WindowStart,
    /// Tile-aware windows: a new window from one snapped to half the screen takes the other half
    /// (from a maximised one: maximised too).
    pub tile_spawn: bool,
    pub start_path: String,
    /// The Home folder (Home button, sidebar Home, "Start in my home folder"). Blank = the Windows user folder.
    pub home_path: String,
    pub remember_views: bool,
    pub auto_media_icons: bool,
    pub thumbnails: bool,
    /// Folders with files directly inside them get a sheet of paper on their icon.
    pub loose_files: bool,
    /// Home, Desktop, Documents, Downloads, Pictures, Music and Videos get a small symbol on their folder icon.
    pub special_folder_icons: bool,
    /// A folder with a name colour (its own or from the rules) has its built-in icon in that colour too.
    pub tint_folder_icons: bool,
    /// The bottom bar shows the size of selected folders.
    pub count_folders: CountFolders,
    /// New tabs start with "Include subfolders" on in the filter box.
    pub search_subfolders: bool,
    /// Windows: the taskbar Jump List (right-click Yile's taskbar button) lists the bookmarks of one sidebar section.
    pub jump_list: bool,
    /// Title of the sidebar section the Jump List shows.
    pub jump_list_section: String,
    /// Search results (the filter with "Include subfolders") in the folder's own view, as filtering does...
    pub search_view_default: bool,
    /// ...or always in this one.
    pub search_view: crate::model::view::ViewMode,
    /// Where the Folder icon window keeps new icons by default.
    pub folder_icon_storage: crate::foldericons::Storage,
    pub thumb_cache_on_drive: bool,
    pub confirm_trash: bool,
    pub native_drag_out: bool,
    pub sevenzip_path: String,
    /// Double-click goes into archives like into folders (off: the program they belong to opens).
    pub open_archives: bool,
    /// yuva.exe for "Play in Yuva" / "Add to queue" (blank: C:\Program Files\Yuva, then PATH).
    pub yuva_path: String,
    /// Program for "Edit" on text and script files (blank: Notepad; Linux: $VISUAL or the default app).
    pub text_editor: String,
    /// Double-click opens text files (not scripts: those still run) in the text editor above,
    /// instead of whatever Windows has for that extension.
    pub text_in_editor: bool,
    /// What Ctrl+N makes: the name of a template in the Templates folders, or blank for an empty "Text Document.txt".
    pub new_file_template: String,
    pub default_view: ViewSettings,
    /// Experimental: copy and move with Yile's own engine instead of Windows' (jobs button, conflicts in Yile).
    pub copy_engine: bool,
    /// Copy engine: a job that finds names already there opens the jobs window by itself.
    pub jobs_auto_show: bool,
    /// Copy engine: Replace sends the old file to Yile's trash (off: it's deleted).
    pub replace_to_trash: bool,
    /// Copy engine: the jobs button is always in the toolbar (otherwise only while something runs or just ran).
    pub jobs_always_show: bool,
    /// Copy engine: how many finished file operations the jobs window keeps.
    pub jobs_keep: usize,
    /// Copy engine, "minimal": file operations show in the bottom bar (text + thin progress line) instead of a
    /// toolbar button, and finished copies / moves are noted there instead of as notifications.
    pub jobs_in_status_bar: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::Dark,
            accent: None,
            archive_color: None,
            startup: Startup::Restore,
            window_start: WindowStart::Remember,
            tile_spawn: false,
            start_path: String::new(),
            home_path: String::new(),
            remember_views: true,
            auto_media_icons: true,
            label_len: LabelLen::Medium,
            ellipsis: Ellipsis::End,
            use_yile_trash: true,
            allow_url_drops: true,
            drop_on_programs: true,
            icon_size: 72.0,
            row_size: 18.0,
            spacing: Spacing::Medium,
            hide_single_tab_bar: true,
            list_thumbnails: false,
            ask_on_drop: false,
            drop_default: DropDefault::Windows,
            drag_toggle: DragToggle::ThreadState,
            thumbnails: true,
            loose_files: true,
            special_folder_icons: true,
            tint_folder_icons: true,
            count_folders: CountFolders::Ssd,
            search_subfolders: false,
            jump_list: true,
            jump_list_section: "Places".into(),
            search_view_default: true,
            search_view: crate::model::view::ViewMode::Details,
            folder_icon_storage: crate::foldericons::Storage::Folder,
            thumb_cache_on_drive: true,
            confirm_trash: false,
            native_drag_out: true,
            sevenzip_path: String::new(),
            open_archives: true,
            yuva_path: String::new(),
            text_editor: String::new(),
            text_in_editor: false,
            new_file_template: String::new(),
            default_view: ViewSettings::default(),
            // Linux has no copy dialog of its own to fall back on: without the engine there's no progress, no pause and
            // no question about names that are taken.
            copy_engine: cfg!(not(windows)),
            jobs_auto_show: true,
            replace_to_trash: true,
            jobs_always_show: false,
            jobs_keep: 15,
            jobs_in_status_bar: false,
        }
    }
}

impl Settings {
    /// What `jobs_keep` can be.
    pub const JOBS_KEEP: std::ops::RangeInclusive<usize> = 5..=50;

    pub fn load() -> Self {
        config::read_json_lenient("settings.json").unwrap_or_default()
    }
}
