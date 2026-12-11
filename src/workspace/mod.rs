pub mod pane;

use crate::{
    files::scan::Scanner,
    model::ViewSettings,
    nav::crumbs,
    session::{Session, TabState},
};
use pane::{nearest_existing, Pane};
use std::path::PathBuf;

pub struct Tab {
    pub id: u64,
    pub panes: Vec<Pane>,
    pub active: usize,
}

impl Tab {
    pub fn pane(&self) -> &Pane {
        &self.panes[self.active.min(self.panes.len() - 1)]
    }

    pub fn pane_mut(&mut self) -> &mut Pane {
        let i = self.active.min(self.panes.len() - 1);
        &mut self.panes[i]
    }

    pub fn title(&self) -> String {
        let dir = &self.pane().dir;
        crumbs(dir).last().map(|c| c.label.clone()).unwrap_or_else(|| dir.display().to_string())
    }
}

pub struct Workspace {
    pub tabs: Vec<Tab>,
    pub active: usize,
    next_id: u64,
    pub closed: Vec<(PathBuf, ViewSettings)>,
}

impl Workspace {
    pub fn empty() -> Self {
        Self { tabs: Vec::new(), active: 0, next_id: 1, closed: Vec::new() }
    }

    pub fn next_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn from_session(s: &Session, sc: &Scanner) -> Self {
        let mut ws = Self::empty();
        for t in &s.tabs {
            let mut panes = Vec::new();
            for p in t.panes.iter().take(2) {
                let id = ws.next_id();
                let mut pane = Pane::new(id, nearest_existing(&PathBuf::from(&p.dir)), p.view.clone());
                pane.load(sc);
                panes.push(pane);
            }
            let tab_id = ws.next_id();
            let active = t.active_pane.min(panes.len() - 1);
            ws.tabs.push(Tab { id: tab_id, panes, active });
        }
        ws.active = s.active_tab.min(ws.tabs.len().saturating_sub(1));
        ws
    }

    pub fn snapshot(&self) -> Vec<TabState> {
        self.tabs
            .iter()
            .map(|t| TabState {
                panes: t
                    .panes
                    .iter()
                    .map(|p| crate::session::PaneState { dir: p.dir.to_string_lossy().into_owned(), view: p.view.clone() })
                    .collect(),
                active_pane: t.active,
            })
            .collect()
    }

    pub fn open_tab(&mut self, dir: PathBuf, view: ViewSettings, sc: &Scanner, activate: bool) {
        let pid = self.next_id();
        let tid = self.next_id();
        let mut pane = Pane::new(pid, dir, view);
        pane.load(sc);
        self.tabs.push(Tab { id: tid, panes: vec![pane], active: 0 });
        if activate {
            self.active = self.tabs.len() - 1;
        }
    }

    /// Move the tab at `from` so it ends up at index `to` (counted after it is taken out). The active tab stays active.
    pub fn move_tab(&mut self, from: usize, to: usize) {
        if from >= self.tabs.len() {
            return;
        }
        let active_id = self.tabs.get(self.active).map(|t| t.id);
        let tab = self.tabs.remove(from);
        let to = to.min(self.tabs.len());
        self.tabs.insert(to, tab);
        if let Some(id) = active_id {
            self.active = self.tabs.iter().position(|t| t.id == id).unwrap_or(0);
        }
    }

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.active.min(self.tabs.len() - 1)]
    }

    pub fn tab_mut(&mut self) -> &mut Tab {
        let i = self.active.min(self.tabs.len() - 1);
        &mut self.tabs[i]
    }

    pub fn pane(&self) -> &Pane {
        self.tab().pane()
    }

    pub fn pane_mut(&mut self) -> &mut Pane {
        self.tab_mut().pane_mut()
    }

    pub fn find_pane(&mut self, id: u64) -> Option<&mut Pane> {
        self.tabs.iter_mut().flat_map(|t| t.panes.iter_mut()).find(|p| p.id == id)
    }
}
