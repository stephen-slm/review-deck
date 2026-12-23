//! REST endpoints: a port of Go's `files.go`.

use serde::Deserialize;

use super::models::PrFile;
use super::{API_URL, Client, GithubError, decode_json};
use crate::Result;
use crate::error::ResultExt;

const ACCEPT_JSON: &str = "application/vnd.github.v3+json";
const ACCEPT_RAW: &str = "application/vnd.github.v3.raw";
/// Files per page, and the page cap: GitHub returns at most 3000 files.
const PER_PAGE: usize = 100;
const MAX_PAGES: usize = 30;

/// A file in `GET /repos/{owner}/{repo}/pulls/{number}/files` or a compare response.
#[derive(Default, Deserialize)]
#[serde(default)]
struct RestPrFile {
    filename: String,
    status: String,
    additions: i64,
    deletions: i64,
    changes: i64,
    patch: String,
    previous_filename: String,
    contents_url: Option<String>,
}

impl From<RestPrFile> for PrFile {
    fn from(f: RestPrFile) -> Self {
        // Use the link only as provenance; callers build their own Contents API URL.
        let content_head = f
            .contents_url
            .as_deref()
            .and_then(|url| url.split_once('?'))
            .and_then(|(_, query)| query.split('&').find_map(|arg| arg.strip_prefix("ref=")))
            .filter(|head| head.len() == 40 && head.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .map(str::to_owned);
        PrFile {
            filename: f.filename,
            status: f.status,
            additions: f.additions,
            deletions: f.deletions,
            changes: f.changes,
            patch: f.patch,
            previous_filename: f.previous_filename,
            content_head,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CompareResponse {
    status: String,
    files: Option<Vec<RestPrFile>>,
}

impl Client {
    /// The changed files of a pull request with their unified diff patches. GraphQL has no
    /// per-file patches, so this uses REST, up to 30 pages of 100.
    pub fn get_pr_files(&self, owner: &str, repo: &str, number: i64) -> Result<Vec<PrFile>> {
        let mut all = Vec::new();
        let mut page = 1;
        loop {
            let url = format!(
                "{API_URL}/repos/{owner}/{repo}/pulls/{number}/files?per_page=100&page={page}"
            );
            let response = self
                .rest_get(&url, ACCEPT_JSON)
                .wrap_err("fetch PR files")?;
            if response.status != 200 {
                return Err(GithubError::from_api_status(&response).into());
            }
            let files: Vec<RestPrFile> = decode_json(&response.body).wrap_err("decode PR files")?;
            let count = files.len();
            all.extend(files.into_iter().map(PrFile::from));
            if count < PER_PAGE {
                break;
            }
            page += 1;
            if page > MAX_PAGES {
                break;
            }
        }
        Ok(all)
    }

    /// The raw content of a file at a git ref, via the Contents API.
    pub fn get_file_content(
        &self,
        owner: &str,
        repo: &str,
        path: &str,
        git_ref: &str,
    ) -> Result<String> {
        let mut url = reqwest::Url::parse(API_URL).expect("valid GitHub API URL");
        url.path_segments_mut()
            .expect("GitHub API URL has path segments")
            .extend(["repos", owner, repo, "contents"])
            .extend(path.split('/'));
        url.query_pairs_mut().append_pair("ref", git_ref);
        let response = self
            .rest_get(url.as_str(), ACCEPT_RAW)
            .wrap_err("fetch file content")?;
        if response.status != 200 {
            return Err(GithubError::from_api_status(&response).into());
        }
        Ok(String::from_utf8_lossy(&response.body).into_owned())
    }

    /// The files changed between two commits, for "diff since last review".
    pub fn compare_commits(
        &self,
        owner: &str,
        repo: &str,
        base: &str,
        head: &str,
    ) -> Result<Vec<PrFile>> {
        let mut all = Vec::new();
        let mut page = 1;
        loop {
            let Some(files) = self.compare_page(owner, repo, base, head, page)?.files else {
                break;
            };
            let count = files.len();
            all.extend(files.into_iter().map(PrFile::from));
            if count < PER_PAGE {
                break;
            }
            page += 1;
            if page > MAX_PAGES {
                break;
            }
        }
        Ok(all)
    }

    /// A checkpoint is useful only if it is an ancestor of the current head.
    pub fn compare_checkpoint(
        &self,
        owner: &str,
        repo: &str,
        checkpoint: &str,
        head: &str,
    ) -> Result<Vec<PrFile>> {
        let result = self.compare_page(owner, repo, checkpoint, head, 1)?;
        let reason = match result.status.as_str() {
            "ahead" | "identical" => match result.files {
                Some(files) if files.len() < 300 => {
                    return Ok(files.into_iter().map(PrFile::from).collect());
                }
                Some(_) => {
                    "GitHub limits checkpoint comparisons to 300 files, so this comparison may be incomplete."
                }
                None => "GitHub did not provide the files changed since your checkpoint.",
            },
            "behind" => "The current head is behind your checkpoint.",
            "diverged" => "The current head and your checkpoint have diverged.",
            _ => "GitHub could not establish how the current head relates to your checkpoint.",
        };
        Err(crate::Error::Other(reason.into()))
    }

    fn compare_page(
        &self,
        owner: &str,
        repo: &str,
        base: &str,
        head: &str,
        page: usize,
    ) -> Result<CompareResponse> {
        // GitHub puts all reported changed files on page one; `per_page` paginates commits.
        let url = format!(
            "{API_URL}/repos/{owner}/{repo}/compare/{base}...{head}?per_page=100&page={page}"
        );
        let response = self
            .rest_get(&url, ACCEPT_JSON)
            .wrap_err("compare commits")?;
        if response.status != 200 {
            return Err(GithubError::from_api_status(&response).into());
        }
        decode_json(&response.body).wrap_err("decode compare")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::github::fake::{FakeTransport, json_response, response};

    fn client(fake: &FakeTransport) -> Client {
        Client::with_transport(Arc::new(fake.clone()))
    }

    fn files_page(start: usize, count: usize) -> String {
        let files: Vec<String> = (start..start + count)
            .map(|i| {
                format!(
                    r#"{{"sha":"s{i}","filename":"f{i}.rs","status":"modified","additions":1,"deletions":0,"changes":1,"patch":"@@ -1 +1 @@"}}"#
                )
            })
            .collect();
        format!("[{}]", files.join(","))
    }

    #[test]
    fn get_pr_files_decodes_recorded_response() {
        let fake = FakeTransport::new();
        fake.on_get(
            "/pulls/7/files",
            json_response(
                r#"[{"sha":"abc","filename":"src/new.rs","status":"renamed","additions":3,"deletions":1,
                "changes":4,"contents_url":"https://api.github.com/repos/o/r/contents/src%2Fnew.rs?ref=057df26bae7bd2f6c572462684302ea58c8fbdef",
                "patch":"@@ -1,2 +1,4 @@\n-old\n+new\n+more\n+lines","previous_filename":"src/old.rs"},
                {"sha":"def","filename":"logo.png","status":"added","additions":0,"deletions":0,"changes":0,
                "contents_url":"https://api.github.com/repos/o/r/contents/logo.png?ref=moving-branch"}]"#,
            ),
        );
        let files = client(&fake).get_pr_files("o", "r", 7).unwrap();
        assert_eq!(
            files,
            vec![
                PrFile {
                    filename: "src/new.rs".into(),
                    status: "renamed".into(),
                    additions: 3,
                    deletions: 1,
                    changes: 4,
                    patch: "@@ -1,2 +1,4 @@\n-old\n+new\n+more\n+lines".into(),
                    previous_filename: "src/old.rs".into(),
                    content_head: Some("057df26bae7bd2f6c572462684302ea58c8fbdef".into()),
                },
                PrFile {
                    filename: "logo.png".into(),
                    status: "added".into(),
                    ..Default::default()
                },
            ]
        );
        assert_eq!(
            fake.get_calls(),
            vec![(
                "https://api.github.com/repos/o/r/pulls/7/files?per_page=100&page=1".to_string(),
                Some(ACCEPT_JSON.to_string())
            )]
        );
    }

    #[test]
    fn get_pr_files_paginates_until_short_page_and_caps_at_30() {
        let fake = FakeTransport::new();
        fake.queue_get("page=1", json_response(&files_page(0, 100)));
        fake.queue_get("page=2", json_response(&files_page(100, 3)));
        assert_eq!(client(&fake).get_pr_files("o", "r", 1).unwrap().len(), 103);

        let full = FakeTransport::new();
        full.on_get("/files", json_response(&files_page(0, 100)));
        assert_eq!(client(&full).get_pr_files("o", "r", 1).unwrap().len(), 3000);
        assert_eq!(full.get_calls().len(), 30);
    }

    #[test]
    fn rest_errors_keep_github_reason_but_not_proxy_html() {
        let fake = FakeTransport::new();
        fake.on_get("/files", response(404, r#"{"message":"Not Found"}"#));
        let err = client(&fake).get_pr_files("o", "r", 1).unwrap_err();
        assert_eq!(
            err.to_string(),
            "GitHub API returned 404 Not Found: Not Found"
        );
        assert!(matches!(
            err.github(),
            Some(GithubError::Http { status: 404, .. })
        ));

        fake.on_get("/files", response(502, "<html>proxy diagnostic</html>"));
        let err = client(&fake).get_pr_files("o", "r", 1).unwrap_err();
        assert_eq!(err.to_string(), "GitHub API returned 502 Bad Gateway");

        fake.on_get("/files", json_response("{not json"));
        let err = client(&fake).get_pr_files("o", "r", 1).unwrap_err();
        assert!(err.to_string().starts_with("decode PR files: "), "{err}");
    }

    #[test]
    fn get_file_content_escapes_path_and_ref_and_requests_raw() {
        let fake = FakeTransport::new();
        fake.on_get("/contents/", json_response("fn main() {}\n"));
        let content = client(&fake)
            .get_file_content("o", "r", "src/file?#.rs", "feature/x y")
            .unwrap();
        assert_eq!(content, "fn main() {}\n");
        assert_eq!(
            fake.get_calls(),
            vec![(
                "https://api.github.com/repos/o/r/contents/src/file%3F%23.rs?ref=feature%2Fx+y"
                    .to_string(),
                Some(ACCEPT_RAW.to_string())
            )]
        );
    }

    #[test]
    fn rest_files_decode_nulls_like_go() {
        let fake = FakeTransport::new();
        fake.on_get(
            "/files",
            json_response(r#"[{"filename":"a","status":null,"additions":null,"patch":null,"previous_filename":null}]"#),
        );
        let files = client(&fake).get_pr_files("o", "r", 1).unwrap();
        assert_eq!(
            files,
            vec![PrFile {
                filename: "a".into(),
                ..Default::default()
            }]
        );

        fake.on_get("/files", json_response("null"));
        assert!(client(&fake).get_pr_files("o", "r", 1).unwrap().is_empty());

        fake.on_get("/compare/", json_response(r#"{"files":null}"#));
        assert!(
            client(&fake)
                .compare_commits("o", "r", "a", "b")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn compare_commits_checkpoint_rejects_rewrites_and_unknown_history() {
        let fake = FakeTransport::new();
        let client = client(&fake);
        for (status, detail) in [
            ("behind", "behind your checkpoint"),
            ("diverged", "have diverged"),
            ("unknown", "could not establish"),
        ] {
            fake.on_get(
                "/compare/",
                json_response(&format!(
                    r#"{{"status":"{status}","files":[{{"filename":"irrelevant.rs"}}]}}"#
                )),
            );
            let error = client.compare_checkpoint("o", "r", "a", "b").unwrap_err();
            assert!(error.to_string().contains(detail), "{error}");
        }

        fake.on_get("/compare/", json_response(r#"{"status":"ahead"}"#));
        let error = client.compare_checkpoint("o", "r", "a", "b").unwrap_err();
        assert!(error.to_string().contains("did not provide the files"));
    }

    #[test]
    fn compare_commits_checkpoint_never_treats_capped_results_as_complete() {
        let fake = FakeTransport::new();
        fake.on_get(
            "/compare/",
            json_response(&format!(
                r#"{{"status":"ahead","files":{}}}"#,
                files_page(0, 300)
            )),
        );
        let error = client(&fake)
            .compare_checkpoint("o", "r", "a", "b")
            .unwrap_err();
        assert!(error.to_string().contains("may be incomplete"), "{error}");
        assert_eq!(fake.get_calls().len(), 1);
    }

    #[test]
    fn compare_commits_reads_files() {
        let fake = FakeTransport::new();
        let head = "057df26bae7bd2f6c572462684302ea58c8fbdef";
        fake.on_get(
            "/compare/a1...",
            json_response(&format!(
                r#"{{"status":"ahead","files":[{{"filename":"x.go","status":"modified","patch":null,
                "contents_url":"https://api.github.com/repos/o/r/contents/x.go?ref={head}"}}]}}"#
            )),
        );
        let files = client(&fake).compare_commits("o", "r", "a1", head).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].filename, "x.go");
        assert_eq!(files[0].content_head.as_deref(), Some(head));
        assert_eq!(
            fake.get_calls()[0].0,
            format!("https://api.github.com/repos/o/r/compare/a1...{head}?per_page=100&page=1")
        );
    }
}
