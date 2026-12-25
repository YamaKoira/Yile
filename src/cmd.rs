use crate::{
    files::ops::OpRequest,
    model::{GroupBy, SortKey, ViewMode},
};
use std::path::PathBuf;

/// Everything the UI can ask the app to do. Widgets push these while drawing; the app runs them afterwards,
/// which keeps drawing code free of borrow gymnastics and gives every action exactly one implementation.
#[allow(dead_code)] // a few commands (Home, Invert selection, Copy name...) are handled but have no key or menu item yet
pub enum Cmd {
    /// Open or close the jobs window (copy engine).
    ToggleJobs,
    /// Windows: Safely remove (eject) a USB stick, card or USB disk.
    SafelyRemove(PathBuf),
    /// Linux: mount a drive (by device) and open it.
    Mount(String),
    /// Linux: unmount a drive (by device).
    Unmount(String),
    /// Open a folder color rules file: for all drives (None) or for the drive this path is on.
    ColorRules(Option<PathBuf>),
    // Opening
    Open(PathBuf),
    OpenInNewTab(PathBuf),
    OpenInOtherPane(PathBuf),
    OpenWith(PathBuf),
    OpenSelection { new_tab: bool },
    // Navigation
    Navigate(PathBuf),
    NavigateText(String),
    Back,
    Forward,
    Up,
    Refresh,
    Home,
    // Tabs and panes
    NewTab,
    CloseTab(usize),
    CloseOtherTabs(usize),
    DuplicateTab(usize),
    ReopenTab,
    NextTab,
    PrevTab,
    SelectTab(usize),
    ToggleSplit,
    SwitchPane,
    /// Split view: make this pane (0 = left, 1 = right) the active one.
    FocusPane(usize),
    // Clipboard and file operations
    Cut,
    Copy,
    Paste,
    PasteInto(PathBuf),
    CopyToOther,
    MoveToOther,
    Trash,
    Delete,
    Shred,
    DropOn { paths: Vec<PathBuf>, dest: PathBuf, copy: bool },
    /// Run `target` with these as its command-line arguments (dropped files, or a dropped web link).
    LaunchWith { target: PathBuf, args: Vec<String> },
    RunOp(OpRequest),
    // Creating and renaming
    Rename,
    /// Shift+F2: the rename window (rules, preview), for one or more items.
    BatchRename,
    CommitRename(String),
    CancelRename,
    NewFolder,
    NewFile,
    // Selection
    SelectAll,
    InvertSelection,
    SelectNone,
    // Shell
    CopyPath(Vec<PathBuf>),
    CopyName(Vec<PathBuf>),
    Properties(Vec<PathBuf>),
    NativeProperties(Vec<PathBuf>),
    OpenInNewWindow(PathBuf),
    DetachTab(usize),
    /// Linux: files of this kind open in that app from now on.
    SetDefaultApp(PathBuf, crate::platform::OpenWithApp),
    /// Make a picture the wallpaper: of every monitor (None) or of one (Windows' monitor id).
    SetWallpaper(PathBuf, Option<String>),
    /// How wallpapers fill the screen (Windows uses one fit for all monitors).
    SetWallpaperFit(crate::wallpaper::Fit),
    /// Slide a tab along the tab bar: from index, to index (after taking it out).
    MoveTab(usize, usize),
    /// A tab dragged off the tab bar: open it in a new window with its top-left at this screen point.
    DetachTabAt(usize, [f32; 2]),
    NativeMenu(Vec<PathBuf>),
    TerminalHere(PathBuf),
    // Bookmarks
    AddBookmark(PathBuf),
    SideAddFolder(usize, PathBuf),
    SideNewGroup,
    SideRenameSection(usize),
    /// Colour a sidebar group's title (item None) or a sub-group's (Some(index)); None colour = plain again.
    SideColor(usize, Option<usize>, Option<String>),
    SideRenameItem(usize, usize),
    SideRemoveItem(usize, usize),
    SideRemoveSection(usize),
    SideAddSeparator(usize, usize, u8),
    SideNewSubGroup(usize, usize, u8),
    SideIndent(usize, usize, i8),
    // Open with, archives, templates, undo
    OpenWithApp(PathBuf, crate::platform::OpenWithApp),
    /// Sound files to Yuva's Music mode: play now (false) or add to the queue (true).
    Yuva(Vec<PathBuf>, bool),
    /// Text and script files to the text editor (Settings > Text editor).
    Edit(Vec<PathBuf>),
    SevenZip(crate::archive::ArchiveAction, Vec<PathBuf>),
    /// Go into an archive, like into a folder.
    OpenArchive(PathBuf),
    /// Unpack these archives next to themselves: always into a folder of their own, or only when they need one.
    Extract { archives: Vec<PathBuf>, folder: bool },
    /// Pack these into a new archive next to them (.zip, or .7z).
    Compress { paths: Vec<PathBuf>, zip: bool },
    NewFromTemplate(PathBuf),
    OpenTemplatesFolder,
    Undo,
    Redo,
    // View
    SetView(ViewMode),
    SetSort(SortKey),
    ToggleSortDir,
    SetGroup(GroupBy),
    ToggleHidden,
    ToggleFoldersFirst,
    CollapseGroups(bool),
    // UI
    FocusPath,
    FocusFilter,
    ClearFilter,
    /// The filter also searches every subfolder (on/off).
    ToggleRecursive,
    StopSearch,
    /// Go to the folder an item (a search result) is in and select it.
    OpenLocation(PathBuf),
    /// A shortcut (.lnk) or link: go to the folder of what it points to and select that.
    OpenLinkLocation(PathBuf),
    /// Open the Folder icon window for these folders.
    FolderIcon(Vec<PathBuf>),
    /// A picture from the icon library as these folders' icon (None: remove their icons).
    FolderIconSet(Vec<PathBuf>, Option<PathBuf>),
    OpenIconsFolder,
    /// Give these folders a name colour (a foldericons::COLORS key), or none.
    FolderColor(Vec<PathBuf>, Option<String>),
    OpenSettings,
    OpenTrash,
    TrashRestore,
    EmptyTrash,
    TrashPaths(Vec<PathBuf>),
    SideAddTrash(usize),
    ZoomIcons(f32),
    ZoomRows(f32),
    SetDefaultView,
    DropChoice { paths: Vec<PathBuf>, dest: PathBuf, copy: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub enum DropTarget {
    Folder(PathBuf),
    /// Add the dropped folders to this sidebar group.
    Section(usize),
    /// Move the dropped items to Yile's trash.
    Trash,
    /// Start this program or script with the dropped items as its arguments (like dropping onto an .exe in Explorer).
    Launch(PathBuf),
}

/// An in-app drag of files (between rows, panes, tabs, the sidebar...).
pub struct DragState {
    pub paths: Vec<PathBuf>,
    pub from_dir: PathBuf,
    /// Pointer position (egui points) when the drag comes from another application; egui itself sees no pointer then.
    pub ext_pos: Option<eframe::egui::Pos2>,
    /// Ctrl / Shift as reported by the OS during a drag from another application.
    pub ext_keys: (bool, bool),
    /// The drag carries a web link.
    pub url: bool,
    /// Set every frame by whichever widget the pointer is over.
    pub hover: Option<DropTarget>,
    /// Right-clicked during the drag: do the opposite of what would happen on its own (move <-> copy).
    pub flipped: bool,
}
