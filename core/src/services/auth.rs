//! Port of Go's `internal/services/auth.go`.

use super::Core;
use crate::error::ResultExt;
use crate::github::models::ViewerInfo;
use crate::github::{Client, GithubError};
use crate::{Error, Result};

/// Authentication with GitHub (Go's `AuthService`).
pub struct AuthService<'a> {
    core: &'a Core,
}

impl<'a> AuthService<'a> {
    pub(super) fn new(core: &'a Core) -> Self {
        Self { core }
    }

    /// Validate a personal access token, store it and the viewer, and switch every
    /// service to the new client. Returns the viewer.
    pub fn login(&self, token: &str) -> Result<ViewerInfo> {
        let client = (self.core.shared.factory)(token).wrap_err("create github client")?;
        let viewer = client.get_viewer().map_err(|error| {
            let context = match error.github() {
                Some(GithubError::Auth { .. }) => "invalid token",
                Some(GithubError::Http { status: 403, .. }) => "GitHub refused sign-in",
                Some(GithubError::RateLimited { .. }) => "GitHub rate limited sign-in",
                Some(GithubError::Transport(_)) => "could not connect to GitHub",
                _ => "could not verify token with GitHub",
            };
            crate::error::wrap(context, error)
        })?;
        if viewer.login.is_empty() {
            return Err(GithubError::Protocol("GitHub returned no signed-in user".into()).into());
        }

        let db = self.core.db();
        db.set_setting("github_token", token)
            .wrap_err("store token")?;
        db.set_setting("viewer_login", &viewer.login)?;
        db.set_setting("viewer_name", &viewer.name)?;
        db.set_setting("viewer_avatar", &viewer.avatar_url)?;

        self.core.set_client(Some(client));
        Ok(viewer)
    }

    /// Remove the stored token and viewer and clear every client.
    pub fn logout(&self) -> Result<()> {
        self.core.set_client(None);
        let db = self.core.db();
        // Go ignores these errors.
        for key in [
            "github_token",
            "viewer_login",
            "viewer_name",
            "viewer_avatar",
        ] {
            let _ = db.delete_setting(key);
        }
        Ok(())
    }

    /// Whether a client is configured (a stored token was loaded or login succeeded).
    pub fn is_authenticated(&self) -> bool {
        self.core.client().is_some()
    }

    /// The cached viewer from the database. Fails with `NotAuthenticated` when no viewer is
    /// stored. Teams are not stored, so they are empty.
    pub fn get_user(&self) -> Result<ViewerInfo> {
        let db = self.core.db();
        let login = match db.get_setting("viewer_login") {
            Ok(Some(login)) => login,
            _ => return Err(Error::NotAuthenticated),
        };
        let name = db
            .get_setting("viewer_name")
            .ok()
            .flatten()
            .unwrap_or_default();
        let avatar = db
            .get_setting("viewer_avatar")
            .ok()
            .flatten()
            .unwrap_or_default();
        Ok(ViewerInfo {
            login,
            name,
            avatar_url: avatar,
            teams: Vec::new(),
        })
    }

    /// The current GitHub client.
    pub fn get_client(&self) -> Option<Client> {
        self.core.client()
    }
}

#[cfg(test)]
mod tests {
    use crate::Error;
    use crate::github::GithubError;
    use crate::github::fake::FakeTransport;
    use crate::services::test_support::*;

    #[test]
    fn login_stores_token_and_viewer() {
        let fake = FakeTransport::new();
        let core = logged_in(&fake);
        let db = core.db();
        assert_eq!(
            db.get_setting("github_token").unwrap().as_deref(),
            Some("tok")
        );
        assert_eq!(
            db.get_setting("viewer_login").unwrap().as_deref(),
            Some("me")
        );
        assert_eq!(
            db.get_setting("viewer_name").unwrap().as_deref(),
            Some("Me")
        );
        assert_eq!(
            db.get_setting("viewer_avatar").unwrap().as_deref(),
            Some("https://a/me")
        );
        assert!(core.auth().is_authenticated());
        let user = core.auth().get_user().unwrap();
        assert_eq!((user.login.as_str(), user.name.as_str()), ("me", "Me"));
    }

    #[test]
    fn login_with_bad_token_stores_nothing() {
        let fake = FakeTransport::new();
        fake.on_graphql_response("{viewer{", 401, r#"{"message":"Bad credentials"}"#);
        let core = core_with(&fake);
        let err = core.auth().login("bad").unwrap_err();
        assert!(matches!(err.github(), Some(GithubError::Auth { .. })));
        assert!(err.to_string().contains("Bad credentials"), "{err}");
        assert_eq!(core.db().get_setting("github_token").unwrap(), None);
        assert!(!core.auth().is_authenticated());
    }

    #[test]
    fn login_distinguishes_refusal_and_secondary_rate_limit() {
        let fake = FakeTransport::new();
        let core = core_with(&fake);
        fake.on_graphql_response(
            "{viewer{",
            403,
            r#"{"message":"Resource not accessible by personal access token"}"#,
        );
        let refused = core.auth().login("tok").unwrap_err();
        assert!(matches!(
            refused.github(),
            Some(GithubError::Http { status: 403, .. })
        ));
        assert!(refused.to_string().contains("GitHub refused sign-in"));

        fake.on_graphql_response(
            "{viewer{",
            403,
            r#"{"message":"You have exceeded a secondary rate limit."}"#,
        );
        let limited = core.auth().login("tok").unwrap_err();
        assert!(matches!(
            limited.github(),
            Some(GithubError::RateLimited { .. })
        ));
        assert!(limited.to_string().contains("GitHub rate limited sign-in"));
        assert_eq!(core.db().get_setting("github_token").unwrap(), None);
    }

    #[test]
    fn logout_clears_token_viewer_and_client() {
        let fake = FakeTransport::new();
        let core = logged_in(&fake);
        core.auth().logout().unwrap();
        for key in [
            "github_token",
            "viewer_login",
            "viewer_name",
            "viewer_avatar",
        ] {
            assert_eq!(core.db().get_setting(key).unwrap(), None, "{key}");
        }
        assert!(!core.auth().is_authenticated());
        assert!(matches!(
            core.auth().get_user(),
            Err(Error::NotAuthenticated)
        ));
        assert!(matches!(
            core.pull_requests().get_my_prs_page("", 10, ""),
            Err(Error::NotAuthenticated)
        ));
    }
}
