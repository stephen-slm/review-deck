//! Viewer, organisation and rate-limit queries: ports of Go's `auth.go` and `ratelimit.go`.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::Client;
use super::models::{Team, User, ViewerInfo};
use crate::Result;
use crate::time::GoTime;

const VIEWER_QUERY: &str = "{viewer{login,name,avatarUrl}}";
const REPO_EXISTS_QUERY: &str =
    "query($name:String!$owner:String!){repository(owner: $owner, name: $name){name}}";
const SEARCH_ORG_MEMBERS_QUERY: &str = "query($query:String!){search(query: $query, type: USER, first: 10){nodes{... on User{login,name,avatarUrl,id}}}}";
const LIST_ORG_MEMBERS_QUERY: &str = "query($cursor:String$org:String!){organization(login: $org){membersWithRole(first: 100, after: $cursor){nodes{login,name,avatarUrl,id},pageInfo{hasNextPage,endCursor}}}}";
const VIEWER_TEAMS_QUERY: &str = "query($cursor:String$login:String!$org:String!){organization(login: $org){teams(first: 100, userLogins: [$login], after: $cursor){nodes{slug,name},pageInfo{hasNextPage,endCursor}}}}";
const RATE_LIMIT_QUERY: &str = "{rateLimit{limit,remaining,cost,resetAt}}";

/// The current rate limit state (Go's `RateLimitInfo`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RateLimitInfo {
    pub limit: i64,
    pub remaining: i64,
    pub cost: i64,
    pub reset_at: String,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct GqlUser {
    pub(super) id: String,
    pub(super) login: String,
    pub(super) name: String,
    pub(super) avatar_url: String,
}

impl GqlUser {
    fn into_user(self) -> User {
        User {
            node_id: self.id,
            login: self.login,
            name: self.name,
            avatar_url: self.avatar_url,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct GqlPageInfo {
    pub(super) has_next_page: bool,
    pub(super) end_cursor: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ViewerData {
    viewer: GqlUser,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Nodes<T> {
    nodes: Vec<T>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Connection<T> {
    nodes: Vec<T>,
    page_info: GqlPageInfo,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SearchUsersData {
    search: Nodes<GqlUser>,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct MembersOrg {
    members_with_role: Connection<GqlUser>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct MembersData {
    organization: MembersOrg,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct TeamsOrg {
    teams: Connection<Team>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct TeamsData {
    organization: TeamsOrg,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RateLimit {
    limit: i64,
    remaining: i64,
    cost: i64,
    reset_at: GoTime,
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RateLimitData {
    rate_limit: RateLimit,
}

impl Client {
    /// The authenticated user (teams are not fetched).
    pub fn get_viewer(&self) -> Result<ViewerInfo> {
        let data: ViewerData = self.graphql(VIEWER_QUERY, None)?;
        Ok(ViewerInfo {
            login: data.viewer.login,
            name: data.viewer.name,
            avatar_url: data.viewer.avatar_url,
            teams: Vec::new(),
        })
    }

    /// Whether a repository exists and the token can read it: `Ok` if so.
    pub fn repo_exists(&self, owner: &str, name: &str) -> Result<()> {
        self.graphql::<Value>(
            REPO_EXISTS_QUERY,
            Some(json!({ "owner": owner, "name": name })),
        )
        .map(|_| ())
    }

    /// Org members whose login matches `query`, via user search with an org qualifier.
    pub fn search_org_members(&self, org: &str, query: &str) -> Result<Vec<User>> {
        let search_query = format!("{query} org:{org} type:user");
        let data: SearchUsersData = self.graphql(
            SEARCH_ORG_MEMBERS_QUERY,
            Some(json!({ "query": search_query })),
        )?;
        Ok(data
            .search
            .nodes
            .into_iter()
            .filter(|n| !n.login.is_empty())
            .map(GqlUser::into_user)
            .collect())
    }

    /// Every member of an organisation, 100 per page. Needs the `read:org` scope.
    pub fn list_org_members(&self, org: &str) -> Result<Vec<User>> {
        let mut variables = json!({ "org": org, "cursor": null });
        let mut users = Vec::new();
        loop {
            let data: MembersData =
                self.graphql(LIST_ORG_MEMBERS_QUERY, Some(variables.clone()))?;
            let members = data.organization.members_with_role;
            users.extend(
                members
                    .nodes
                    .into_iter()
                    .filter(|n| !n.login.is_empty())
                    .map(GqlUser::into_user),
            );
            if !members.page_info.has_next_page {
                break;
            }
            variables["cursor"] = Value::String(members.page_info.end_cursor);
        }
        Ok(users)
    }

    /// The teams the authenticated user belongs to in `org`.
    pub fn get_viewer_teams(&self, org: &str) -> Result<Vec<Team>> {
        let viewer = self.get_viewer()?;
        let mut variables = json!({ "org": org, "login": viewer.login, "cursor": null });
        let mut teams = Vec::new();
        loop {
            let data: TeamsData = self.graphql(VIEWER_TEAMS_QUERY, Some(variables.clone()))?;
            let connection = data.organization.teams;
            teams.extend(connection.nodes);
            if !connection.page_info.has_next_page {
                break;
            }
            variables["cursor"] = Value::String(connection.page_info.end_cursor);
        }
        Ok(teams)
    }

    /// The current GraphQL rate limit.
    pub fn get_rate_limit(&self) -> Result<RateLimitInfo> {
        let data: RateLimitData = self.graphql(RATE_LIMIT_QUERY, None)?;
        let rate = data.rate_limit;
        Ok(RateLimitInfo {
            limit: rate.limit,
            remaining: rate.remaining,
            cost: rate.cost,
            reset_at: rate.reset_at.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::github::fake::FakeTransport;

    fn client(fake: &FakeTransport) -> Client {
        Client::with_transport(Arc::new(fake.clone()))
    }

    #[test]
    fn list_org_members_paginates_and_skips_empty_logins() {
        let fake = FakeTransport::new();
        fake.queue_graphql(
            "membersWithRole",
            r#"{"data":{"organization":{"membersWithRole":{"nodes":[
                {"login":"alice","name":"Alice","avatarUrl":"a.png","id":"U_1"},
                {"login":"","name":null,"avatarUrl":"","id":"U_ghost"}],
                "pageInfo":{"hasNextPage":true,"endCursor":"c1"}}}}}"#,
        );
        fake.queue_graphql(
            "membersWithRole",
            r#"{"data":{"organization":{"membersWithRole":{"nodes":[
                {"login":"bob","name":null,"avatarUrl":"b.png","id":"U_2"}],
                "pageInfo":{"hasNextPage":false,"endCursor":null}}}}}"#,
        );
        let users = client(&fake).list_org_members("acme").unwrap();
        assert_eq!(
            users,
            vec![
                User {
                    node_id: "U_1".into(),
                    login: "alice".into(),
                    name: "Alice".into(),
                    avatar_url: "a.png".into()
                },
                User {
                    node_id: "U_2".into(),
                    login: "bob".into(),
                    name: String::new(),
                    avatar_url: "b.png".into()
                },
            ]
        );
        let calls = fake.graphql_calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(
            calls[0].variables,
            Some(json!({"org": "acme", "cursor": null}))
        );
        assert_eq!(
            calls[1].variables,
            Some(json!({"org": "acme", "cursor": "c1"}))
        );
    }

    #[test]
    fn viewer_teams_uses_viewer_login() {
        let fake = FakeTransport::new();
        fake.on_graphql("{viewer{", r#"{"data":{"viewer":{"login":"me"}}}"#);
        fake.on_graphql(
            "teams(first: 100",
            r#"{"data":{"organization":{"teams":{"nodes":[{"slug":"core","name":"Core"}],
                "pageInfo":{"hasNextPage":false,"endCursor":"x"}}}}}"#,
        );
        let teams = client(&fake).get_viewer_teams("acme").unwrap();
        assert_eq!(
            teams,
            vec![Team {
                slug: "core".into(),
                name: "Core".into()
            }]
        );
        assert_eq!(
            fake.graphql_calls()[1].variables,
            Some(json!({"org": "acme", "login": "me", "cursor": null}))
        );
    }

    #[test]
    fn rate_limit_formats_reset_at_like_go() {
        let fake = FakeTransport::new();
        fake.on_graphql(
            "rateLimit",
            r#"{"data":{"rateLimit":{"limit":5000,"remaining":4990,"cost":1,"resetAt":"2026-12-03T10:00:00Z"}}}"#,
        );
        let info = client(&fake).get_rate_limit().unwrap();
        assert_eq!(
            info,
            RateLimitInfo {
                limit: 5000,
                remaining: 4990,
                cost: 1,
                reset_at: "2026-12-03T10:00:00Z".into()
            }
        );
    }

    #[test]
    fn search_org_members_builds_query() {
        let fake = FakeTransport::new();
        fake.on_graphql(
            "type: USER",
            r#"{"data":{"search":{"nodes":[{},{"login":"stephen","id":"U_9"}]}}}"#,
        );
        let users = client(&fake).search_org_members("acme", "ste").unwrap();
        assert_eq!(users.len(), 1);
        assert_eq!(users[0].node_id, "U_9");
        assert_eq!(
            fake.graphql_calls()[0].variables,
            Some(json!({"query": "ste org:acme type:user"}))
        );
    }
}
