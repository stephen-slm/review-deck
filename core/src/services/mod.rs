//! Application services: ports of Go's `internal/services` plus the business logic the
//! React stores held, so the native UI stays thin.
//!
//! [`Core`] replaces Go's `App`: it owns the database, the current GitHub client and the
//! poller. Service handles ([`AuthService`], [`PullRequestService`], ...) borrow it and are
//! cheap to create, so call `core.pull_requests().get_my_prs_page(..)` and so on.

mod auth;
pub mod clipboard;
pub mod filters;
pub mod flags;
pub mod format;
pub mod pagination;
mod poller;
pub mod pr_size;
mod pull_requests;
mod repos;
mod settings;
pub mod table;

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::Duration;

use chrono::{Days, Local, NaiveDate};

use crate::github::{Client, LogFn, Transport};
use crate::storage::Db;
use crate::{Error, Result, config};

pub use auth::AuthService;
pub use flags::{FlagRule, FlagRuleType, FlagService, NewFlagRule, SizeOp};
pub use poller::{
    MEMBER_SYNC_INTERVAL, Notification, NotificationType, PollEvent, PollResult, Poller,
    REQUEST_DELAY, diff_results, is_only_disabled_team_request,
};
pub use pr_size::{PrSizeLabel, PrSizeThresholds};
pub use pull_requests::PullRequestService;
pub use repos::RepoService;
pub use settings::{ReviewTemplate, SettingsService, Theme};

/// Builds a GitHub client for a token (Go's `gh.NewClient`). Tests swap in a fake transport.
pub type ClientFactory = Arc<dyn Fn(&str) -> Result<Client> + Send + Sync>;

/// The default poll interval (`NewPoller(db, 5*time.Minute)` in Go's `NewApp`).
const DEFAULT_POLL_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// State shared between the services and the poller thread.
pub(crate) struct Shared {
    pub(crate) db: Arc<Db>,
    /// The client and its generation, bumped on every login and logout.
    client: RwLock<(u64, Option<Client>)>,
    factory: ClientFactory,
    log: RwLock<Option<LogFn>>,
    /// `PullRequestService.viewerLogin`: the login and the client generation it was
    /// fetched with, so a late answer from a replaced client is never used.
    viewer_login: Mutex<Option<(u64, String)>>,
    /// Set while a background org-member sync runs (`search_org_members`).
    pub(crate) member_sync_in_flight: AtomicBool,
}

impl Shared {
    pub(crate) fn client(&self) -> Option<Client> {
        self.client_entry().map(|(_, c)| c)
    }

    /// The current client with its generation.
    pub(crate) fn client_entry(&self) -> Option<(u64, Client)> {
        let slot = self.client.read().unwrap_or_else(|e| e.into_inner());
        slot.1.clone().map(|c| (slot.0, c))
    }

    pub(crate) fn client_generation(&self) -> u64 {
        self.client.read().unwrap_or_else(|e| e.into_inner()).0
    }

    pub(crate) fn require_client(&self) -> Result<Client> {
        self.client().ok_or(Error::NotAuthenticated)
    }

    pub(crate) fn viewer_login_cache(&self) -> MutexGuard<'_, Option<(u64, String)>> {
        self.viewer_login.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The application core (Go's `App`): database, GitHub client, services and poller.
pub struct Core {
    shared: Arc<Shared>,
    poller: Poller,
}

impl Core {
    /// Open the app database in [`config::data_dir`], migrate it, and log in with the stored
    /// token if there is one, as Go's `NewApp` does.
    pub fn open_default() -> Result<Self> {
        let dir = config::data_dir();
        std::fs::create_dir_all(&dir)?;
        Self::open_path(dir.join("reviewdeck.db"))
    }

    /// Like [`Core::open_default`] for a database file at `path`.
    pub fn open_path(path: impl AsRef<Path>) -> Result<Self> {
        let db = Db::open(path)?;
        Self::open_with_factory(db, Arc::new(|token: &str| Client::new(token)))
    }

    /// Build a core whose GitHub clients use transports from `transport_factory`, so tests
    /// can inject a `FakeTransport`. Migrates `db` and restores a stored token. These
    /// clients retry transient search failures without Go's 3s pause.
    pub fn open_with(
        db: Db,
        transport_factory: impl Fn(&str) -> Result<Arc<dyn Transport>> + Send + Sync + 'static,
    ) -> Result<Self> {
        Self::open_with_factory(
            db,
            Arc::new(move |token: &str| {
                let mut client = Client::with_transport(transport_factory(token)?);
                client.set_retry_delay(Duration::ZERO);
                Ok(client)
            }),
        )
    }

    fn open_with_factory(db: Db, factory: ClientFactory) -> Result<Self> {
        db.migrate()?;
        let shared = Arc::new(Shared {
            db: Arc::new(db),
            client: RwLock::new((0, None)),
            factory,
            log: RwLock::new(None),
            viewer_login: Mutex::new(None),
            member_sync_in_flight: AtomicBool::new(false),
        });
        let poller = Poller::new(shared.clone(), DEFAULT_POLL_INTERVAL);
        let core = Self { shared, poller };

        // If we have a stored token, initialise the GitHub client.
        let token = core
            .shared
            .db
            .get_setting("github_token")?
            .unwrap_or_default();
        if !token.is_empty()
            && let Ok(client) = (core.shared.factory)(&token)
        {
            core.set_client(Some(client));
        }
        Ok(core)
    }

    pub fn db(&self) -> &Db {
        &self.shared.db
    }

    /// A shared handle to the database, for services such as
    /// [`crate::ai::WorkspaceService`] that keep their own reference.
    pub fn db_handle(&self) -> Arc<Db> {
        self.shared.db.clone()
    }

    /// The current GitHub client, if logged in.
    pub fn client(&self) -> Option<Client> {
        self.shared.client()
    }

    /// Install a query-tracing callback on the current and every future client (Go's
    /// `App.SetClient` installing `emitDebugLog`).
    pub fn set_log_func(&self, log: LogFn) {
        *self.shared.log.write().unwrap_or_else(|e| e.into_inner()) = Some(log.clone());
        let mut slot = self
            .shared
            .client
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(client) = slot.1.as_mut() {
            client.set_log_func(log);
        }
    }

    /// Replace the client for every service (Go's `AuthService.SetClient` fanning out to
    /// its consumers).
    pub(crate) fn set_client(&self, client: Option<Client>) {
        let client = client.map(|mut c| {
            if let Some(log) = self
                .shared
                .log
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .clone()
            {
                c.set_log_func(log);
            }
            c
        });
        let present = client.is_some();
        {
            let mut slot = self
                .shared
                .client
                .write()
                .unwrap_or_else(|e| e.into_inner());
            slot.0 += 1;
            slot.1 = client;
        }
        *self.shared.viewer_login_cache() = None;
        self.poller.client_changed(present);
    }

    pub fn auth(&self) -> AuthService<'_> {
        AuthService::new(self)
    }

    pub fn settings(&self) -> SettingsService<'_> {
        SettingsService::new(&self.shared.db)
    }

    pub fn repos(&self) -> RepoService<'_> {
        RepoService::new(&self.shared)
    }

    pub fn pull_requests(&self) -> PullRequestService<'_> {
        PullRequestService::new(&self.shared)
    }

    pub fn flags(&self) -> FlagService<'_> {
        FlagService::new(&self.shared.db)
    }

    pub fn poller(&self) -> &Poller {
        &self.poller
    }

    /// `App.SetPollInterval`: updates the running poller only, as Go did. The stored
    /// `poll_interval_minutes` is not written, so a restart goes back to it.
    pub fn set_poll_interval(&self, minutes: i64) -> Result<()> {
        self.poller.set_interval(minutes.clamp(1, 60));
        Ok(())
    }

    /// Stop background work (Go's `App.shutdown`; the database closes on drop).
    pub fn shutdown(&self) {
        self.poller.stop();
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        self.poller.stop();
    }
}

/// Go's `time.Now().AddDate(0, 0, -days)` formatted as a date: the local calendar date.
pub(crate) fn local_date_days_ago(days: i64) -> NaiveDate {
    let today = Local::now().date_naive();
    if days >= 0 {
        today.checked_sub_days(Days::new(days as u64))
    } else {
        today.checked_add_days(Days::new(days.unsigned_abs()))
    }
    .unwrap_or(today)
}

/// Whether an org-member cache synced at `synced_at` is younger than `max_age` (Go's
/// `!syncedAt.IsZero() && time.Since(syncedAt) < maxAge`). A future timestamp is fresh.
pub(crate) fn member_cache_fresh(
    synced_at: Option<chrono::DateTime<chrono::Utc>>,
    max_age: Duration,
) -> bool {
    synced_at.is_some_and(|at| {
        !crate::time::is_go_zero(&at)
            && chrono::Utc::now()
                .signed_duration_since(at)
                .to_std()
                .map_or(true, |age| age < max_age)
    })
}

/// Go's `time.Now().AddDate(0, 0, -days)` as an instant.
pub(crate) fn instant_days_ago(days: i64) -> chrono::DateTime<chrono::Utc> {
    let now = Local::now();
    if days >= 0 {
        now.checked_sub_days(Days::new(days as u64))
    } else {
        now.checked_add_days(Days::new(days.unsigned_abs()))
    }
    .unwrap_or(now)
    .with_timezone(&chrono::Utc)
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::sync::Arc;

    use serde_json::{Value, json};

    use super::Core;
    use crate::github::Transport;
    use crate::github::fake::FakeTransport;
    use crate::storage::Db;

    /// A core backed by an in-memory database whose clients all use `fake`.
    pub(crate) fn core_with(fake: &FakeTransport) -> Core {
        let fake = fake.clone();
        Core::open_with(Db::open_in_memory().unwrap(), move |_token: &str| {
            Ok(Arc::new(fake.clone()) as Arc<dyn Transport>)
        })
        .unwrap()
    }

    /// A logged-in core: the token is stored and the viewer is `me`.
    pub(crate) fn logged_in(fake: &FakeTransport) -> Core {
        fake.on_graphql(
            "{viewer{",
            r#"{"data":{"viewer":{"login":"me","name":"Me","avatarUrl":"https://a/me"}}}"#,
        );
        let core = core_with(fake);
        core.auth().login("tok").unwrap();
        core
    }

    /// A search response containing `nodes`.
    pub(crate) fn search_response(nodes: Vec<Value>) -> String {
        json!({"data": {"search": {
            "issueCount": nodes.len(),
            "pageInfo": {"hasNextPage": false, "endCursor": "end"},
            "nodes": nodes,
        }}})
        .to_string()
    }

    /// A search node for a PR in `acme/<repo>`.
    pub(crate) fn pr_node(id: &str, repo: &str, extra: Value) -> Value {
        let mut node = json!({
            "id": id,
            "number": 1,
            "title": format!("PR {id}"),
            "url": format!("https://github.com/acme/{repo}/pull/1"),
            "state": "OPEN",
            "author": {"login": "alice"},
            "repository": {"name": repo, "owner": {"login": "acme"}},
            "createdAt": "2026-11-01T00:00:00Z",
            "updatedAt": "2026-11-02T00:00:00Z",
        });
        if let (Some(base), Value::Object(extra)) = (node.as_object_mut(), extra) {
            base.extend(extra);
        }
        node
    }

    /// The `query` variable of every search request, in order.
    pub(crate) fn search_queries(fake: &FakeTransport) -> Vec<String> {
        fake.graphql_calls()
            .into_iter()
            .filter(|c| c.query.contains("search("))
            .filter_map(|c| c.variables?["query"].as_str().map(str::to_string))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::Core;
    use super::test_support::*;
    use crate::github::Transport;
    use crate::github::fake::FakeTransport;
    use crate::storage::Db;

    #[test]
    fn stored_token_restores_client_on_open() {
        assert!(!core_with(&FakeTransport::new()).auth().is_authenticated());

        let db = Db::open_in_memory().unwrap();
        db.migrate().unwrap();
        db.set_setting("github_token", "tok").unwrap();
        let tokens = Arc::new(Mutex::new(Vec::new()));
        let seen = tokens.clone();
        let core = Core::open_with(db, move |token: &str| {
            seen.lock().unwrap().push(token.to_string());
            Ok(Arc::new(FakeTransport::new()) as Arc<dyn Transport>)
        })
        .unwrap();
        assert!(core.auth().is_authenticated());
        assert_eq!(*tokens.lock().unwrap(), ["tok"]);
    }

    #[test]
    fn local_dates_go_back_calendar_days() {
        let today = chrono::Local::now().date_naive();
        assert_eq!(super::local_date_days_ago(0), today);
        assert_eq!(
            super::local_date_days_ago(7),
            today - chrono::Duration::days(7)
        );
    }
}
