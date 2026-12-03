//! Where UI preferences live.
//!
//! The theme belongs in the core SQLite `theme` setting, shared with the Go build. Until
//! the core services exist, an in-memory store stands in; a later task supplies a
//! core-backed [`PreferenceStore`].

use std::sync::Mutex;

pub trait PreferenceStore: Send + Sync {
    /// The stored `theme` value: "system", "light", "dark" or "ayu".
    fn theme(&self) -> Option<String>;
    fn set_theme(&self, value: &str);
}

#[derive(Default)]
pub struct MemoryPreferences {
    theme: Mutex<Option<String>>,
}

impl PreferenceStore for MemoryPreferences {
    fn theme(&self) -> Option<String> {
        self.theme.lock().ok()?.clone()
    }

    fn set_theme(&self, value: &str) {
        if let Ok(mut theme) = self.theme.lock() {
            *theme = Some(value.to_owned());
        }
    }
}
