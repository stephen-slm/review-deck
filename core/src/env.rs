//! Process environment fixes: port of `ensurePATH` from Go's `main.go`.

use std::process::Command;

/// Directories appended to PATH when missing, relative to `home` where needed.
fn extra_dirs(home: &str) -> [String; 5] {
    [
        "/opt/homebrew/bin".to_string(),
        "/usr/local/bin".to_string(),
        format!("{home}/.local/bin"),
        format!("{home}/.npm-global/bin"),
        "/usr/local/go/bin".to_string(),
    ]
}

/// Augment PATH on macOS so CLI tools in common locations (Homebrew, npm globals,
/// `~/.local/bin`) are found. Apps launched from Finder or Spotlight inherit a minimal
/// PATH (`/usr/bin:/bin:/usr/sbin:/sbin`).
///
/// Call it once at startup, before spawning threads: it sets a process environment
/// variable, which is not safe while other threads read the environment.
pub fn ensure_path() {
    if !cfg!(target_os = "macos") {
        return;
    }
    let current = std::env::var("PATH").unwrap_or_default();

    // The user's full login shell PATH. `-i` also sources .zshrc/.bashrc, where many
    // users add PATH entries.
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/zsh".to_string());
    let shell_path = Command::new(&shell)
        .args(["-l", "-i", "-c", "echo $PATH"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned());

    let home = std::env::var("HOME").unwrap_or_default();
    let merged = merge_path(&current, shell_path.as_deref(), &home);
    // SAFETY: documented to run at startup before any other thread exists.
    unsafe { std::env::set_var("PATH", merged) };
}

/// The PATH `ensure_path` sets: the shell's PATH (trimmed) if non-empty, else `current`,
/// followed by each common directory not already present.
pub fn merge_path(current: &str, shell_path: Option<&str>, home: &str) -> String {
    let mut path = match shell_path.map(str::trim) {
        Some(s) if !s.is_empty() => s.to_string(),
        _ => current.to_string(),
    };
    let mut existing: std::collections::HashSet<String> =
        path.split(':').map(str::to_string).collect();
    for dir in extra_dirs(home) {
        if existing.insert(dir.clone()) {
            path.push(':');
            path.push_str(&dir);
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXTRAS: &str = "/opt/homebrew/bin:/usr/local/bin:/Users/me/.local/bin:/Users/me/.npm-global/bin:/usr/local/go/bin";

    #[test]
    fn appends_missing_dirs_to_current() {
        assert_eq!(
            merge_path("/usr/bin:/bin", None, "/Users/me"),
            format!("/usr/bin:/bin:{EXTRAS}")
        );
    }

    #[test]
    fn shell_path_replaces_current() {
        assert_eq!(
            merge_path("/usr/bin", Some("  /a:/opt/homebrew/bin\n"), "/Users/me"),
            "/a:/opt/homebrew/bin:/usr/local/bin:/Users/me/.local/bin:/Users/me/.npm-global/bin:/usr/local/go/bin"
        );
    }

    #[test]
    fn blank_shell_path_keeps_current() {
        assert_eq!(
            merge_path("/usr/bin", Some(" \n"), "/Users/me"),
            format!("/usr/bin:{EXTRAS}")
        );
    }

    #[test]
    fn no_duplicates_when_all_present() {
        let full = format!("/x:{EXTRAS}");
        assert_eq!(merge_path(&full, None, "/Users/me"), full);
    }

    #[test]
    fn empty_current_matches_go() {
        // Go splits "" into [""] and appends with a leading ':'.
        assert_eq!(merge_path("", None, "/Users/me"), format!(":{EXTRAS}"));
    }

    #[test]
    fn empty_home() {
        assert!(merge_path("/usr/bin", None, "").contains(":/.local/bin:"));
    }
}
