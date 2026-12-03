//! Where UI preferences live.
//!
//! The theme lives in the core SQLite `theme` setting, shared with the Go build
//! ([`CorePreferences`]). Tests use the in-memory store.

use std::sync::{Arc, Mutex};

use review_deck_core::services::Core;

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

/// Preferences in the core database's settings table.
pub struct CorePreferences {
    core: Arc<Core>,
}

impl CorePreferences {
    pub fn new(core: Arc<Core>) -> Self {
        Self { core }
    }
}

impl PreferenceStore for CorePreferences {
    fn theme(&self) -> Option<String> {
        self.core.settings().get_setting("theme").ok().flatten()
    }

    fn set_theme(&self, value: &str) {
        // `settings().set_theme` only knows the web app's three themes; write the raw value
        // so the native-only `ayu` round-trips (the web app reads it as `system`).
        if let Err(error) = self.core.settings().set_setting("theme", value) {
            crate::debug_log::report(
                "settings:set",
                format!("store theme: {error}"),
                crate::debug_log::LogLevel::Error,
            );
        }
    }
}
