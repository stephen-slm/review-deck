//! Discover review stacks from open pull requests with exact, repository-qualified refs.

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::{Value, json};

use super::{Client, GithubError};
use crate::{Error, Result};

const MAX_REQUESTS: usize = 96;
const MAX_ENTRIES: usize = 40;

const CURRENT_QUERY: &str = "query ReviewStackCurrent($id: ID!) {
  node(id: $id) { ... on PullRequest {
    id number title state headRefName baseRefName
    headRepository { id nameWithOwner defaultBranchRef { name } }
    baseRepository { id nameWithOwner defaultBranchRef { name } }
  } }
}";

const PARENTS_QUERY: &str = "query ReviewStackParents($repo: ID!, $ref: String!, $cursor: String) {
  node(id: $repo) { ... on Repository {
    id parent { id }
    pullRequests(states: [OPEN], first: 25, after: $cursor, headRefName: $ref, orderBy: {field: CREATED_AT, direction: ASC}) {
      pageInfo { hasNextPage endCursor }
      nodes { id number title state headRefName baseRefName
        headRepository { id nameWithOwner defaultBranchRef { name } }
        baseRepository { id nameWithOwner defaultBranchRef { name } }
      }
    }
  } }
}";

const CHILDREN_QUERY: &str = "query ReviewStackChildren($repo: ID!, $ref: String!, $cursor: String) {
  node(id: $repo) { ... on Repository {
    id
    pullRequests(states: [OPEN], first: 25, after: $cursor, baseRefName: $ref, orderBy: {field: CREATED_AT, direction: ASC}) {
      pageInfo { hasNextPage endCursor }
      nodes { id number title state headRefName baseRefName
        headRepository { id nameWithOwner defaultBranchRef { name } }
        baseRepository { id nameWithOwner defaultBranchRef { name } }
      }
    }
  } }
}";

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StackRepository {
    pub id: String,
    pub name_with_owner: String,
    default_branch_ref: Option<RefName>,
}

#[derive(Debug, Clone, Deserialize)]
struct RefName {
    name: String,
}

fn is_default_branch(repository: Option<&StackRepository>, name: &str) -> bool {
    repository
        .and_then(|repo| repo.default_branch_ref.as_ref())
        .is_some_and(|reference| reference.name == name)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StackPullRequest {
    #[serde(rename = "id")]
    pub node_id: String,
    pub number: i64,
    pub title: String,
    pub state: String,
    #[serde(rename = "headRefName")]
    pub head_ref: String,
    #[serde(rename = "baseRefName")]
    pub base_ref: String,
    pub head_repository: Option<StackRepository>,
    pub base_repository: Option<StackRepository>,
}

impl StackPullRequest {
    fn base(&self) -> Option<Branch<'_>> {
        Some(Branch {
            repo: &self.base_repository.as_ref()?.id,
            name: &self.base_ref,
        })
    }

    fn head(&self) -> Option<Branch<'_>> {
        Some(Branch {
            repo: &self.head_repository.as_ref()?.id,
            name: &self.head_ref,
        })
    }
}

/// A stack in depth-first order. Parent indices refer to earlier entries; a subtree ends
/// before the next entry of equal or smaller depth.
#[derive(Debug, Default)]
pub struct PullRequestStack {
    pub entries: Vec<StackEntry>,
    /// Multiple open PRs with the same source branch cannot identify a unique parent.
    pub ambiguous: bool,
}

#[derive(Debug)]
pub struct StackEntry {
    pub pr: StackPullRequest,
    pub parent: Option<usize>,
    pub depth: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Branch<'a> {
    repo: &'a str,
    name: &'a str,
}

#[derive(Deserialize)]
struct Node<T> {
    node: Option<T>,
}

impl<T> Default for Node<T> {
    fn default() -> Self {
        Self { node: None }
    }
}

#[derive(Deserialize)]
struct RepositoryId {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RepositoryPage {
    id: String,
    parent: Option<RepositoryId>,
    pull_requests: Connection,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connection {
    nodes: Vec<StackPullRequest>,
    page_info: PageInfo,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Default)]
enum Parent {
    #[default]
    None,
    Unique(StackPullRequest),
    Ambiguous,
}

struct Discovery<'a> {
    client: &'a Client,
    remaining_requests: usize,
    parents: HashMap<String, HashMap<String, Parent>>,
    stack: PullRequestStack,
}

impl Client {
    /// Find the open stack containing this PR, regardless of the user's loaded PR lists.
    /// A parent must originate at the child's exact base ref, in the same repository. Look
    /// for that parent in the base repo and its GitHub fork upstreams, not unrelated forks.
    /// Dependents are looked up where the exact head ref lives, including in a fork.
    /// A repository's default branch is a stack boundary, not a dependency on a sync PR.
    pub fn review_stack(&self, node_id: &str) -> Result<PullRequestStack> {
        let mut lookup = Discovery {
            client: self,
            remaining_requests: MAX_REQUESTS,
            parents: HashMap::new(),
            stack: PullRequestStack::default(),
        };
        let current = lookup
            .query::<StackPullRequest>(CURRENT_QUERY, json!({"id": node_id}))?
            .filter(|pr| pr.node_id == node_id)
            .ok_or_else(|| Error::Other("GitHub did not return this pull request.".into()))?;
        if current.state != "OPEN" {
            lookup.stack.entries.push(StackEntry {
                pr: current,
                parent: None,
                depth: 0,
            });
            return Ok(lookup.stack);
        }
        let mut ancestry = HashSet::new();
        let mut root = current;
        loop {
            if ancestry.len() == MAX_ENTRIES {
                return Err(entry_limit());
            }
            if !ancestry.insert(root.node_id.clone()) {
                return Err(cycle());
            }
            let Some(base) = root.base() else { break };
            if is_default_branch(root.base_repository.as_ref(), base.name) {
                break;
            }
            match lookup.parent(base)? {
                Parent::Unique(parent) => root = parent.clone(),
                Parent::Ambiguous => {
                    lookup.stack.ambiguous = true;
                    break;
                }
                Parent::None => break,
            }
        }
        lookup.visit(root, None, 0, &mut HashSet::new())?;
        if !lookup
            .stack
            .entries
            .iter()
            .any(|entry| entry.pr.node_id == node_id)
        {
            return Err(stack_changed());
        }
        Ok(lookup.stack)
    }
}

impl Discovery<'_> {
    fn query<T: serde::de::DeserializeOwned>(
        &mut self,
        document: &str,
        variables: Value,
    ) -> Result<Option<T>> {
        if self.remaining_requests == 0 {
            return Err(Error::Other(
                "Stack discovery reached its GitHub lookup limit. Review the pull requests individually.".into(),
            ));
        }
        self.remaining_requests -= 1;
        Ok(self
            .client
            .graphql::<Node<T>>(document, Some(variables))?
            .node)
    }

    fn page(
        &mut self,
        document: &str,
        repo: &str,
        name: &str,
        cursor: Option<&str>,
    ) -> Result<RepositoryPage> {
        self.query::<RepositoryPage>(
            document,
            json!({"repo": repo, "ref": name, "cursor": cursor}),
        )?
        .filter(|page| page.id == repo)
        .ok_or_else(|| {
            Error::Other(
                "GitHub did not return a repository needed to discover the stack. Check your repository access."
                    .into(),
            )
        })
    }

    fn parent(&mut self, branch: Branch<'_>) -> Result<&Parent> {
        if !self
            .parents
            .get(branch.repo)
            .is_some_and(|refs| refs.contains_key(branch.name))
        {
            let parent = self.find_parent(branch)?;
            self.parents
                .entry(branch.repo.to_owned())
                .or_default()
                .insert(branch.name.to_owned(), parent);
        }
        Ok(&self.parents[branch.repo][branch.name])
    }

    fn find_parent(&mut self, branch: Branch<'_>) -> Result<Parent> {
        let mut repo = branch.repo.to_owned();
        let mut visited = HashSet::new();
        let mut parent = Parent::None;
        loop {
            if !visited.insert(repo.clone()) {
                return Err(cycle());
            }
            let mut cursor = Cursors::default();
            loop {
                let page = self.page(PARENTS_QUERY, &repo, branch.name, cursor.current())?;
                for pr in page.pull_requests.nodes {
                    if pr.state != "OPEN"
                        || pr.head() != Some(branch)
                        || pr.base().is_none_or(|base| base.repo != repo)
                    {
                        continue;
                    }
                    match &parent {
                        Parent::None => parent = Parent::Unique(pr),
                        Parent::Unique(previous) if previous.node_id == pr.node_id => {}
                        _ => return Ok(Parent::Ambiguous),
                    }
                }
                if !cursor.advance(page.pull_requests.page_info)? {
                    let Some(upstream) = page.parent else {
                        return Ok(parent);
                    };
                    repo = upstream.id;
                    break;
                }
            }
        }
    }

    fn children(&mut self, branch: Branch<'_>) -> Result<Vec<StackPullRequest>> {
        let mut child_numbers = HashSet::new();
        let mut children = Vec::new();
        let mut cursor = Cursors::default();
        loop {
            let page = self.page(CHILDREN_QUERY, branch.repo, branch.name, cursor.current())?;
            for pr in page.pull_requests.nodes {
                if pr.state == "OPEN"
                    && pr.base() == Some(branch)
                    && child_numbers.insert(pr.number)
                {
                    if children.len() == MAX_ENTRIES - 1 {
                        return Err(entry_limit());
                    }
                    children.push(pr);
                }
            }
            if !cursor.advance(page.pull_requests.page_info)? {
                children.sort_unstable_by_key(|pr| pr.number);
                return Ok(children);
            }
        }
    }

    fn visit(
        &mut self,
        pr: StackPullRequest,
        parent: Option<usize>,
        depth: usize,
        visited: &mut HashSet<String>,
    ) -> Result<()> {
        let index = self.stack.entries.len();
        if index == MAX_ENTRIES {
            return Err(entry_limit());
        }
        if !visited.insert(pr.node_id.clone()) {
            return Err(cycle());
        }
        let mut children = Vec::new();
        if let Some(head) = pr.head()
            && !is_default_branch(pr.head_repository.as_ref(), head.name)
        {
            children = self.children(head)?;
            if !children.is_empty() {
                match self.parent(head)? {
                    Parent::Unique(found) if found.node_id == pr.node_id => {}
                    Parent::Ambiguous => {
                        self.stack.ambiguous = true;
                        children.clear();
                    }
                    _ if pr.base().is_some_and(|base| base.repo == head.repo) => {
                        return Err(stack_changed());
                    }
                    // A PR may target a sibling fork outside the source repo's upstreams.
                    // Don't infer links that couldn't be found starting from the child.
                    _ => children.clear(),
                }
            }
        }
        self.stack.entries.push(StackEntry { pr, parent, depth });
        for child in children {
            self.visit(child, Some(index), depth + 1, visited)?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Cursors {
    seen: Vec<String>,
}

impl Cursors {
    fn current(&self) -> Option<&str> {
        self.seen.last().map(String::as_str)
    }

    fn advance(&mut self, page: PageInfo) -> Result<bool> {
        if !page.has_next_page {
            return Ok(false);
        }
        let Some(next) = page
            .end_cursor
            .filter(|cursor| !cursor.is_empty() && !self.seen.contains(cursor))
        else {
            return Err(GithubError::Protocol(
                "GitHub returned an invalid cursor while discovering the stack.".into(),
            )
            .into());
        };
        self.seen.push(next);
        Ok(true)
    }
}

fn cycle() -> Error {
    Error::Other("The stack contains a branch cycle. Review the pull requests individually.".into())
}

fn stack_changed() -> Error {
    Error::Other("GitHub returned conflicting stack relationships. Retry to check for recent branch changes.".into())
}

fn entry_limit() -> Error {
    Error::Other(format!(
        "This stack exceeds the {MAX_ENTRIES}-pull-request limit. Review the pull requests individually."
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::github::fake::{FakeTransport, json_response};
    use crate::github::{GraphQlRequest, HttpResponse, Transport};

    fn pr(number: i64, base_repo: &str, base: &str, head_repo: &str, head: &str) -> Value {
        json!({
            "id": format!("PR_{number}"), "number": number, "title": format!("Change {number}"),
            "state": "OPEN", "baseRefName": base, "headRefName": head,
            "baseRepository": {"id": base_repo, "nameWithOwner": format!("{base_repo}/example")},
            "headRepository": {"id": head_repo, "nameWithOwner": format!("{head_repo}/example")}
        })
    }

    struct RepositoryTransport {
        pulls: Vec<Value>,
        upstream: HashMap<&'static str, &'static str>,
        page_size: usize,
        calls: AtomicUsize,
    }

    impl RepositoryTransport {
        fn new(pulls: Vec<Value>, page_size: usize) -> Self {
            Self {
                pulls,
                upstream: HashMap::new(),
                page_size,
                calls: AtomicUsize::new(0),
            }
        }
    }

    impl Transport for RepositoryTransport {
        fn graphql(&self, request: &GraphQlRequest) -> Result<HttpResponse> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            let vars = request.variables.as_ref().unwrap();
            let node = if request.query.starts_with("query ReviewStackCurrent") {
                self.pulls
                    .iter()
                    .find(|pr| pr["id"] == vars["id"])
                    .cloned()
                    .unwrap_or_default()
            } else {
                let repo = vars["repo"].as_str().unwrap();
                let field = if request.query.starts_with("query ReviewStackParents") {
                    assert!(request.query.contains("headRefName: $ref"));
                    "headRefName"
                } else {
                    assert!(request.query.starts_with("query ReviewStackChildren"));
                    assert!(request.query.contains("baseRefName: $ref"));
                    "baseRefName"
                };
                assert!(request.query.contains("states: [OPEN]"));
                let cursor = vars["cursor"].as_str().map_or(0, |n| n.parse().unwrap());
                let mut matches = self
                    .pulls
                    .iter()
                    .filter(|pr| {
                        pr["baseRepository"]["id"] == repo
                            && pr["state"] == "OPEN"
                            && pr[field] == vars["ref"]
                    })
                    .skip(cursor);
                let nodes: Vec<&Value> = matches.by_ref().take(self.page_size).collect();
                let next = matches.next().map(|_| (cursor + nodes.len()).to_string());
                json!({
                    "id": repo,
                    "parent": self.upstream.get(repo).map(|parent| json!({"id": parent})),
                    "pullRequests": {
                        "nodes": nodes,
                        "pageInfo": {"hasNextPage": next.is_some(), "endCursor": next}
                    }
                })
            };
            Ok(json_response(&json!({"data": {"node": node}}).to_string()))
        }

        fn get(&self, _: &str, _: Option<&str>) -> Result<HttpResponse> {
            panic!("stack discovery must not issue unrelated REST requests")
        }
    }

    #[test]
    fn finds_a_fork_stack_in_preorder_from_a_middle_pr_and_disambiguates_branch_names() {
        let mut closed = pr(7, "fork", "Feature", "fork", "unused");
        closed["state"] = json!("MERGED");
        let mut transport = RepositoryTransport::new(
            vec![
                pr(6, "fork", "Feature", "fork", "sibling"),
                pr(4, "fork", "Next", "other", "branch"),
                pr(2, "fork", "Feature", "fork", "Next"),
                pr(90, "upstream", "main", "other", "Feature"),
                pr(5, "other", "branch", "other", "leaf"),
                pr(1, "upstream", "main", "fork", "Feature"),
                pr(3, "fork", "Next", "fork", "alternative"),
                pr(91, "upstream", "main", "fork", "feature"),
                closed,
            ],
            1,
        );
        transport.upstream.insert("fork", "upstream");
        transport.upstream.insert("other", "fork");
        let stack = Client::with_transport(Arc::new(transport))
            .review_stack("PR_2")
            .unwrap();
        let order: Vec<_> = stack
            .entries
            .iter()
            .map(|entry| (entry.pr.number, entry.parent, entry.depth))
            .collect();
        assert_eq!(
            order,
            vec![
                (1, None, 0),
                (2, Some(0), 1),
                (3, Some(1), 2),
                (4, Some(1), 2),
                (5, Some(3), 3),
                (6, Some(0), 1),
            ]
        );
        assert!(!stack.ambiguous);
    }

    #[test]
    fn does_not_choose_between_two_prs_with_the_same_source_branch() {
        let transport = RepositoryTransport::new(
            vec![
                pr(1, "repo", "main", "repo", "feature"),
                pr(2, "repo", "release", "repo", "feature"),
                pr(3, "repo", "feature", "repo", "child"),
            ],
            1,
        );
        let client = Client::with_transport(Arc::new(transport));
        for (id, number) in [("PR_3", 3), ("PR_1", 1)] {
            let stack = client.review_stack(id).unwrap();
            assert!(stack.ambiguous);
            assert_eq!(
                stack
                    .entries
                    .iter()
                    .map(|entry| entry.pr.number)
                    .collect::<Vec<_>>(),
                vec![number]
            );
        }
    }

    #[test]
    fn avoids_links_that_cannot_be_resolved_between_sibling_forks() {
        let mut transport = RepositoryTransport::new(
            vec![
                pr(1, "left", "main", "right", "feature"),
                pr(2, "right", "feature", "right", "child"),
            ],
            25,
        );
        transport.upstream.insert("left", "origin");
        transport.upstream.insert("right", "origin");
        let client = Client::with_transport(Arc::new(transport));
        for id in ["PR_1", "PR_2"] {
            let stack = client.review_stack(id).unwrap();
            assert_eq!(stack.entries.len(), 1);
            assert_eq!(stack.entries[0].pr.node_id, id);
        }
    }

    #[test]
    fn the_actual_default_branch_is_not_a_dependency_on_a_sync_pr() {
        let mut change = pr(1, "repo", "trunk", "repo", "feature");
        change["baseRepository"]["defaultBranchRef"] = json!({"name": "trunk"});
        let mut sync = pr(2, "repo", "release", "repo", "trunk");
        sync["headRepository"]["defaultBranchRef"] = json!({"name": "trunk"});
        let transport = RepositoryTransport::new(vec![change, sync], 25);
        let client = Client::with_transport(Arc::new(transport));
        for id in ["PR_1", "PR_2"] {
            let stack = client.review_stack(id).unwrap();
            assert_eq!(stack.entries.len(), 1);
            assert_eq!(stack.entries[0].pr.node_id, id);
        }
    }

    #[test]
    fn rejects_cycles_instead_of_fabricating_a_root() {
        let transport = RepositoryTransport::new(
            vec![
                pr(1, "repo", "branch2", "repo", "branch1"),
                pr(2, "repo", "branch1", "repo", "branch2"),
            ],
            25,
        );
        let error = Client::with_transport(Arc::new(transport))
            .review_stack("PR_1")
            .unwrap_err();
        assert!(error.to_string().contains("branch cycle"));
    }

    #[test]
    fn rejects_a_stack_too_wide_to_discover_in_full() {
        let mut prs = vec![pr(1, "repo", "main", "repo", "feature")];
        prs.extend(
            (0..MAX_ENTRIES as i64)
                .map(|i| pr(i + 2, "repo", "feature", "repo", &format!("child-{i}"))),
        );
        let transport = RepositoryTransport::new(prs, 25);
        let error = Client::with_transport(Arc::new(transport))
            .review_stack("PR_1")
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains(&format!("{MAX_ENTRIES}-pull-request limit"))
        );
    }

    #[test]
    fn bounds_the_requests_even_when_pages_only_contain_unrelated_forks() {
        let mut prs = vec![pr(1, "repo", "feature", "repo", "child")];
        prs.extend((0..MAX_REQUESTS as i64).map(|i| pr(i + 2, "repo", "main", "other", "feature")));
        let transport = Arc::new(RepositoryTransport::new(prs, 1));
        let error = Client::with_transport(transport.clone())
            .review_stack("PR_1")
            .unwrap_err();
        assert!(error.to_string().contains("GitHub lookup limit"));
        assert_eq!(transport.calls.load(Ordering::Relaxed), MAX_REQUESTS);
    }

    #[test]
    fn reports_repeated_page_cursors_as_an_error_not_an_empty_stack() {
        let transport = FakeTransport::new();
        transport.on_graphql(
            "query ReviewStackCurrent",
            &json!({
                "data": {"node": pr(1, "repo", "main", "repo", "feature")}
            })
            .to_string(),
        );
        transport.on_graphql(
            "query ReviewStackParents",
            &json!({
                "data": {"node": {"id": "repo", "pullRequests": {
                    "nodes": [], "pageInfo": {"hasNextPage": true, "endCursor": "repeated"}
                }}}
            })
            .to_string(),
        );
        let error = Client::with_transport(Arc::new(transport))
            .review_stack("PR_1")
            .unwrap_err();
        assert!(
            matches!(error, Error::Github(GithubError::Protocol(message)) if message.contains("invalid cursor"))
        );
    }
}
