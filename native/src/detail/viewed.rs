//! Which files the reviewer has marked "Viewed".

use std::collections::HashSet;
use std::sync::Mutex;

/// Viewed marks for one pull request. A later task stores them per PR head SHA, so a new push
/// starts unviewed; this trait keeps the diff pane independent of that storage.
pub trait ViewedStore: Send + Sync {
    fn viewed(&self) -> HashSet<String>;
    fn set_viewed(&self, path: &str, viewed: bool);
}

#[derive(Default)]
pub struct MemoryViewedStore {
    paths: Mutex<HashSet<String>>,
}

impl MemoryViewedStore {
    pub fn with(paths: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            paths: Mutex::new(paths.into_iter().map(Into::into).collect()),
        }
    }
}

impl ViewedStore for MemoryViewedStore {
    fn viewed(&self) -> HashSet<String> {
        self.paths.lock().expect("viewed marks lock").clone()
    }

    fn set_viewed(&self, path: &str, viewed: bool) {
        let mut paths = self.paths.lock().expect("viewed marks lock");
        if viewed {
            paths.insert(path.to_owned());
        } else {
            paths.remove(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_round_trip() {
        let store = MemoryViewedStore::with(["a.rs"]);
        store.set_viewed("b.rs", true);
        store.set_viewed("a.rs", false);
        assert_eq!(store.viewed(), HashSet::from(["b.rs".to_owned()]));
    }
}
