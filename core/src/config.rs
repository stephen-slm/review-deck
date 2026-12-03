//! Application data location, shared with the Go build.

use std::path::PathBuf;

pub const APP_NAME: &str = "reviewdeck";

/// Directory holding the SQLite database and other app data.
///
/// Matches Go's `os.UserConfigDir()/reviewdeck` (on macOS
/// `~/Library/Application Support/reviewdeck`), falling back to `~/.reviewdeck`.
pub fn data_dir() -> PathBuf {
    if let Some(dir) = dirs::config_dir() {
        return dir.join(APP_NAME);
    }
    match dirs::home_dir() {
        Some(home) => home.join(format!(".{APP_NAME}")),
        None => PathBuf::from(".").join(format!(".{APP_NAME}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn data_dir_matches_go_on_macos() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(
            data_dir(),
            home.join("Library/Application Support/reviewdeck")
        );
    }
}
