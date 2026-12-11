use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ViewMode {
    #[default]
    Details,
    List,
    Icons,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SortKey {
    #[default]
    Name,
    Modified,
    Type,
    Size,
    /// The Folder column of search results (subfolder relative to the searched folder).
    Folder,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum GroupBy {
    #[default]
    None,
    Name,
    Type,
    Size,
    Modified,
    MediaType,
}

impl ViewMode {
    pub const ALL: [ViewMode; 3] = [ViewMode::Details, ViewMode::List, ViewMode::Icons];
    pub fn label(self) -> &'static str {
        match self {
            ViewMode::Details => "Details",
            ViewMode::List => "List",
            ViewMode::Icons => "Icons",
        }
    }
}

impl SortKey {
    pub const ALL: [SortKey; 4] = [SortKey::Name, SortKey::Modified, SortKey::Type, SortKey::Size];
    pub fn label(self) -> &'static str {
        match self {
            SortKey::Name => "Name",
            SortKey::Modified => "Date modified",
            SortKey::Type => "Type",
            SortKey::Size => "Size",
            SortKey::Folder => "Folder",
        }
    }
}

impl GroupBy {
    pub const ALL: [GroupBy; 6] = [GroupBy::None, GroupBy::MediaType, GroupBy::Name, GroupBy::Type, GroupBy::Size, GroupBy::Modified];
    pub fn label(self) -> &'static str {
        match self {
            GroupBy::None => "None",
            GroupBy::Name => "Name",
            GroupBy::Type => "Type",
            GroupBy::Size => "Size",
            GroupBy::Modified => "Date modified",
            GroupBy::MediaType => "Media type",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct ViewSettings {
    pub mode: ViewMode,
    pub sort: SortKey,
    pub ascending: bool,
    pub group: GroupBy,
    pub folders_first: bool,
    pub show_hidden: bool,
    pub col_modified: f32,
    pub col_type: f32,
    pub col_size: f32,
    pub col_folder: f32,
}

impl Default for ViewSettings {
    fn default() -> Self {
        Self {
            mode: ViewMode::Details,
            sort: SortKey::Name,
            ascending: true,
            group: GroupBy::None,
            folders_first: true,
            show_hidden: false,
            col_modified: 150.0,
            col_type: 140.0,
            col_size: 90.0,
            col_folder: 220.0,
        }
    }
}
