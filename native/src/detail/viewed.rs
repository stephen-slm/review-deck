//! Which files the reviewer has marked "Viewed".
//!
//! [`PrViewedStore`] keeps the marks in the `settings` table under `viewed_files:<node ID>`
//! as `{"head": "<sha>", "paths": [...], "savedAt": <unix seconds>}`. The Go app reads settings
//! by key only, so the extra keys are invisible to it, and no schema migration is needed.
//! [`prune`] drops marks older than 30 days.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use review_deck_core::services::Core;
use serde_json::{Value, json};

/// Viewed marks for one pull request, stored per PR head SHA so a new push starts unviewed;
/// this trait keeps the diff pane independent of that storage.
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

const KEY_PREFIX: &str = "viewed_files:";
/// Marks untouched this long are pruned, so the settings table stays bounded.
pub const MAX_AGE_SECS: i64 = 30 * 24 * 60 * 60;

/// The settings key holding a PR's viewed marks.
pub fn setting_key(node_id: &str) -> String {
    format!("{KEY_PREFIX}{node_id}")
}

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Deletes marks saved more than `max_age_secs` before `now` (or without a timestamp).
pub fn prune(core: &Core, now: i64, max_age_secs: i64) {
    prune_prefix(core, KEY_PREFIX, now, max_age_secs);
}

/// Deletes the settings under `prefix` whose JSON `savedAt` is more than `max_age_secs`
/// before `now`, or missing.
pub fn prune_prefix(core: &Core, prefix: &str, now: i64, max_age_secs: i64) {
    let Ok(rows) = core.db().settings_with_prefix(prefix) else {
        return;
    };
    for (key, raw) in rows {
        let saved = serde_json::from_str::<Value>(&raw)
            .ok()
            .and_then(|v| v["savedAt"].as_i64());
        if saved.is_none_or(|at| now - at > max_age_secs) {
            let _ = core.db().delete_setting(&key);
        }
    }
}

#[derive(Default)]
struct Marks {
    /// The head the stored paths were marked at.
    stored_head: String,
    stored: HashSet<String>,
    /// The head of the latest fetched PR; `None` until one arrives. List copies never set it,
    /// as they may be stale.
    current_head: Option<String>,
}

impl Marks {
    fn applies(&self) -> bool {
        self.current_head.as_deref() == Some(self.stored_head.as_str())
    }
}

/// Marks persisted in the core's settings for one PR, `{"head", "paths", "savedAt"}`. They
/// apply only while the fetched PR is at the head they were made at; a mismatch hides them
/// without deleting them, and the first mark at a new head replaces them.
pub struct PrViewedStore {
    core: Arc<Core>,
    key: String,
    marks: Mutex<Marks>,
}

impl PrViewedStore {
    /// Loads one PR's marks, first pruning every PR's marks older than [`MAX_AGE_SECS`].
    pub fn new(core: Arc<Core>, node_id: &str) -> Self {
        prune(&core, now_secs(), MAX_AGE_SECS);
        let key = setting_key(node_id);
        let stored = core
            .settings()
            .get_setting(&key)
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
        let stored_head = stored
            .as_ref()
            .and_then(|v| v["head"].as_str())
            .unwrap_or_default()
            .to_owned();
        let paths = stored
            .as_ref()
            .and_then(|v| v["paths"].as_array())
            .map(|paths| {
                paths
                    .iter()
                    .filter_map(|p| p.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        Self {
            core,
            key,
            marks: Mutex::new(Marks {
                stored_head,
                stored: paths,
                current_head: None,
            }),
        }
    }

    /// The head of a PR fetched from GitHub; true when that changed which marks apply.
    pub fn set_head(&self, head: &str) -> bool {
        let mut marks = self.marks.lock().expect("viewed marks lock");
        let before = marks.applies();
        let moved = marks.current_head.as_deref() != Some(head);
        marks.current_head = Some(head.to_owned());
        moved && (before || marks.applies())
    }

    fn save(&self, marks: &Marks) {
        let result = if marks.stored.is_empty() {
            self.core.db().delete_setting(&self.key)
        } else {
            let mut sorted: Vec<_> = marks.stored.iter().collect();
            sorted.sort();
            let value = json!({
                "head": marks.stored_head,
                "paths": sorted,
                "savedAt": now_secs(),
            })
            .to_string();
            self.core.settings().set_setting(&self.key, &value)
        };
        if let Err(error) = result {
            eprintln!("review-deck: could not save viewed files: {error}");
        }
    }
}

impl ViewedStore for PrViewedStore {
    fn viewed(&self) -> HashSet<String> {
        let marks = self.marks.lock().expect("viewed marks lock");
        if marks.applies() {
            marks.stored.clone()
        } else {
            HashSet::new()
        }
    }

    fn set_viewed(&self, path: &str, viewed: bool) {
        let mut marks = self.marks.lock().expect("viewed marks lock");
        let Some(head) = marks.current_head.clone() else {
            return;
        };
        if !marks.applies() {
            marks.stored_head = head;
            marks.stored.clear();
        }
        let changed = if viewed {
            marks.stored.insert(path.to_owned())
        } else {
            marks.stored.remove(path)
        };
        if changed {
            self.save(&marks);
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

    fn core() -> Arc<Core> {
        let db = review_deck_core::storage::Db::open_in_memory().unwrap();
        let core = Core::open_with(db, |_: &str| {
            Ok(
                Arc::new(review_deck_core::github::fake::FakeTransport::new())
                    as Arc<dyn review_deck_core::github::Transport>,
            )
        });
        Arc::new(core.unwrap())
    }

    fn paths(names: &[&str]) -> HashSet<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    #[test]
    fn marks_apply_only_at_their_head_and_survive_a_mismatch() {
        let core = core();
        let store = PrViewedStore::new(core.clone(), "PR_1");
        // No fetched head yet: nothing applies and marking is a no-op.
        store.set_viewed("a.rs", true);
        assert!(store.viewed().is_empty());

        assert!(!store.set_head("h1"));
        store.set_viewed("a.rs", true);
        assert_eq!(store.viewed(), paths(&["a.rs"]));

        // Reopened: a stale head hides the marks without deleting them.
        let store = PrViewedStore::new(core.clone(), "PR_1");
        assert!(store.viewed().is_empty());
        assert!(!store.set_head("h0"));
        assert!(store.viewed().is_empty());
        assert!(store.set_head("h1"));
        assert_eq!(store.viewed(), paths(&["a.rs"]));

        // A mark at a new head starts that head afresh.
        assert!(store.set_head("h2"));
        store.set_viewed("b.rs", true);
        assert_eq!(store.viewed(), paths(&["b.rs"]));
        let store = PrViewedStore::new(core, "PR_1");
        store.set_head("h2");
        assert_eq!(store.viewed(), paths(&["b.rs"]));
    }

    #[test]
    fn prune_drops_marks_older_than_the_limit() {
        let core = core();
        let settings = core.settings();
        let now = 10 * MAX_AGE_SECS;
        let row = |at: i64| json!({"head": "h", "paths": ["a.rs"], "savedAt": at}).to_string();
        settings
            .set_setting(&setting_key("old"), &row(now - MAX_AGE_SECS - 1))
            .unwrap();
        settings
            .set_setting(&setting_key("fresh"), &row(now - 60))
            .unwrap();
        settings
            .set_setting(&setting_key("legacy"), r#"{"head":"h","paths":[]}"#)
            .unwrap();
        settings.set_setting("viewed_other", &row(0)).unwrap();

        prune(&core, now, MAX_AGE_SECS);

        let keys: Vec<String> = core
            .db()
            .settings_with_prefix("")
            .unwrap()
            .into_iter()
            .map(|(key, _)| key)
            .filter(|key| key.starts_with("viewed"))
            .collect();
        assert_eq!(keys, ["viewed_files:fresh", "viewed_other"]);
    }
}
