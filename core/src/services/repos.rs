//! Port of Go's `internal/services/repo.go`. The folder picker (`SelectFolder`/`AddRepo`)
//! is a UI concern: the native app picks a path and calls [`RepoService::add_repo_from_path`].

use std::sync::Arc;

use super::Shared;
use crate::error::wrap;
use crate::gitutil::{self, RepoInfo};
use crate::storage::TrackedRepo;
use crate::{Error, Result};

/// Tracked local repositories (Go's `RepoService`).
pub struct RepoService<'a> {
    shared: &'a Arc<Shared>,
}

impl<'a> RepoService<'a> {
    pub(super) fn new(shared: &'a Arc<Shared>) -> Self {
        Self { shared }
    }

    /// Check that `path` is a Git repository with a GitHub remote and return its owner,
    /// name and remote URL.
    pub fn validate_git_repo(&self, path: &str) -> Result<RepoInfo> {
        if path.is_empty() {
            return Err(Error::Other("path is empty".into()));
        }
        if !gitutil::is_git_repo(path) {
            return Err(Error::Other(format!("not a git repository: {path}")));
        }
        gitutil::get_remote_info(path).map_err(|e| wrap("parse remote", e))
    }

    /// Validate `path`, check the GitHub repo is accessible when logged in, and track it.
    pub fn add_repo_from_path(&self, path: &str) -> Result<TrackedRepo> {
        let info = self.validate_git_repo(path)?;
        if let Some(client) = self.shared.client() {
            client.repo_exists(&info.owner, &info.repo).map_err(|e| {
                wrap(
                    &format!("cannot access {}/{} on GitHub", info.owner, info.repo),
                    e,
                )
            })?;
        }
        self.shared
            .db
            .insert_tracked_repo(path, &info.owner, &info.repo, &info.remote_url)
    }

    /// Stop tracking a repository (soft delete).
    pub fn remove_repo(&self, id: i64) -> Result<()> {
        self.shared.db.disable_tracked_repo(id)
    }

    /// Enabled tracked repositories.
    pub fn get_tracked_repos(&self) -> Result<Vec<TrackedRepo>> {
        self.shared.db.get_tracked_repos()
    }

    /// One tracked repository, or `None` if the ID is unknown.
    pub fn get_tracked_repo_by_id(&self, id: i64) -> Result<Option<TrackedRepo>> {
        self.shared.db.get_tracked_repo_by_id(id)
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use crate::github::fake::FakeTransport;
    use crate::services::test_support::*;

    fn git(dir: &std::path::Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    #[test]
    fn validation_errors_match_go() {
        let core = core_with(&FakeTransport::new());
        let repos = core.repos();
        assert_eq!(
            repos.validate_git_repo("").unwrap_err().to_string(),
            "path is empty"
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        assert_eq!(
            repos.validate_git_repo(path).unwrap_err().to_string(),
            format!("not a git repository: {path}")
        );
    }

    #[test]
    fn add_list_and_remove_repo() {
        let fake = FakeTransport::new();
        let core = logged_in(&fake);
        fake.on_graphql(
            "repository(owner:",
            r#"{"data":{"repository":{"name":"api"}}}"#,
        );
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q"]);
        git(
            dir.path(),
            &["remote", "add", "origin", "git@github.com:acme/api.git"],
        );
        let path = dir.path().to_str().unwrap();

        let repos = core.repos();
        let repo = repos.add_repo_from_path(path).unwrap();
        assert_eq!(
            (repo.repo_owner.as_str(), repo.repo_name.as_str()),
            ("acme", "api")
        );
        assert_eq!(repos.get_tracked_repos().unwrap().len(), 1);
        assert_eq!(
            repos
                .get_tracked_repo_by_id(repo.id)
                .unwrap()
                .unwrap()
                .local_path,
            path
        );
        repos.remove_repo(repo.id).unwrap();
        assert!(repos.get_tracked_repos().unwrap().is_empty());

        fake.on_graphql_response("repository(owner:", 404, "{}");
        let err = repos.add_repo_from_path(path).unwrap_err();
        assert!(
            err.to_string()
                .starts_with("cannot access acme/api on GitHub: "),
            "{err}"
        );
    }
}
