use std::path::PathBuf;

const LIMIT: usize = 200;

#[derive(Default, Clone)]
pub struct History {
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
}

impl History {
    /// Record that we are leaving `from` for a brand new location.
    pub fn visit(&mut self, from: PathBuf) {
        if self.back.last() != Some(&from) {
            self.back.push(from);
            if self.back.len() > LIMIT {
                self.back.remove(0);
            }
        }
        self.forward.clear();
    }

    pub fn back(&mut self, current: PathBuf) -> Option<PathBuf> {
        let target = self.back.pop()?;
        self.forward.push(current);
        Some(target)
    }

    pub fn forward(&mut self, current: PathBuf) -> Option<PathBuf> {
        let target = self.forward.pop()?;
        self.back.push(current);
        Some(target)
    }

    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_and_forward() {
        let mut h = History::default();
        h.visit(PathBuf::from("a"));
        h.visit(PathBuf::from("b"));
        assert_eq!(h.back(PathBuf::from("c")), Some(PathBuf::from("b")));
        assert_eq!(h.back(PathBuf::from("b")), Some(PathBuf::from("a")));
        assert!(!h.can_back());
        assert_eq!(h.forward(PathBuf::from("a")), Some(PathBuf::from("b")));
        h.visit(PathBuf::from("b"));
        assert!(!h.can_forward());
    }
}
