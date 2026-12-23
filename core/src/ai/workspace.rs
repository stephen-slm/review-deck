//! Checkout, branch and terminal actions on a tracked repo's local clone.

use super::{GH_NOT_INSTALLED_URL, WorkspaceService, gh_env, other};
use crate::{Result, gitutil};

impl WorkspaceService {
    /// Check out a PR's branch in the tracked repo's clone with `gh pr checkout`,
    /// refusing when the working tree has uncommitted changes.
    pub fn checkout_pr(&self, repo_owner: &str, repo_name: &str, pr_number: i64) -> Result<()> {
        let repo = self.tracked_repo(repo_owner, repo_name)?;
        if !gitutil::is_gh_installed() {
            return Err(other(GH_NOT_INSTALLED_URL));
        }
        let dirty = gitutil::has_uncommitted_changes(&repo.local_path)
            .map_err(|e| other(format!("cannot check working tree: {e}")))?;
        if dirty {
            return Err(other(format!(
                "you have uncommitted changes in {} — stash or commit before checking out",
                repo.local_path
            )));
        }
        gitutil::checkout_pr(&repo.local_path, pr_number, &gh_env(&self.db)).map(|_| ())
    }

    /// The current branch of a tracked repo's clone.
    pub fn get_current_branch(&self, repo_owner: &str, repo_name: &str) -> Result<String> {
        let repo = self.tracked_repo(repo_owner, repo_name)?;
        gitutil::get_current_branch(&repo.local_path)
    }

    /// Open a terminal window at a tracked repo's clone.
    pub fn open_terminal(&self, repo_owner: &str, repo_name: &str) -> Result<()> {
        let repo = self.tracked_repo(repo_owner, repo_name)?;
        gitutil::open_terminal(&repo.local_path)
    }
}
