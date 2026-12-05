use std::{collections::HashSet, path::PathBuf};

#[derive(Debug, Clone)]
pub struct FileEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub size: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct Bookmark {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode { Details, List, Icons }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grouping { None, Type, Name, Size }

pub type Selection = HashSet<PathBuf>;
