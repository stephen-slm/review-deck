//! GitHub API client: a port of Go's `internal/github`.
//!
//! All network access goes through [`Transport`], so tests use [`fake::FakeTransport`].
//! GraphQL documents are the exact strings shurcooL/githubv4 derives from the Go query
//! structs (`core/tests/fixtures/go_graphql_requests.json` records them).

pub mod attachments;
mod error;
#[cfg(any(test, feature = "fake"))]
pub mod fake;
pub mod models;
mod mutations;
#[cfg(test)]
mod parity_tests;
mod queries;
mod rest;
pub mod stack;
mod viewer;

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::Result;

pub use error::GithubError;
pub(crate) use error::is_transient_message;
pub use mutations::{DraftThread, MergeMethod};
pub use queries::{PullRequestState, build_query, build_repo_scope, parse_repo_from_url};
pub use viewer::RateLimitInfo;

const API_URL: &str = "https://api.github.com";
const GRAPHQL_URL: &str = "https://api.github.com/graphql";

/// Called with a tag and message for each query execution (Go's `LogFunc`).
pub type LogFn = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// A GraphQL request body, encoded like shurcooL/graphql: `variables` is omitted when the
/// query takes none.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GraphQlRequest {
    pub query: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variables: Option<Value>,
}

/// A raw HTTP response.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// The first value of a header, matched case-insensitively.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn content_type(&self) -> Option<&str> {
        self.header("content-type")
    }

    /// Go's `resp.Status`, e.g. `502 Bad Gateway`.
    fn status_line(&self) -> String {
        match reqwest::StatusCode::from_u16(self.status)
            .ok()
            .and_then(|s| s.canonical_reason())
        {
            Some(reason) => format!("{} {reason}", self.status),
            None => self.status.to_string(),
        }
    }
}

/// Authenticated access to GitHub. Implementations return any HTTP status as `Ok`; only
/// failures before a response arrives are errors.
pub trait Transport: Send + Sync {
    /// POST a GraphQL request to `https://api.github.com/graphql`.
    fn graphql(&self, request: &GraphQlRequest) -> Result<HttpResponse>;
    /// GET an absolute URL with the token, optionally setting `Accept`.
    fn get(&self, url: &str, accept: Option<&str>) -> Result<HttpResponse>;

    /// Like [`Transport::get`], failing once the body passes `max_bytes`. Transports that
    /// stream override this to stop reading early.
    fn get_limited(&self, url: &str, max_bytes: usize) -> Result<HttpResponse> {
        let response = self.get(url, None)?;
        check_body_size(response.body.len() as u64, max_bytes)?;
        Ok(response)
    }

    /// One hop of an image fetch: a GET that does not follow redirects, with the token only
    /// when `with_token`. [`Client::fetch_image`] follows the hops itself so the token is
    /// never sent past a GitHub host (a signed S3 URL also rejects a second credential).
    fn get_image_hop(&self, url: &str, with_token: bool, max_bytes: usize) -> Result<HttpResponse> {
        let _ = with_token;
        self.get_limited(url, max_bytes)
    }
}

/// Redirects an image fetch follows, as Go's `http.Client` (10).
pub const MAX_IMAGE_REDIRECTS: usize = 10;

/// Images larger than this are refused (`Client::fetch_image`).
pub const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;

fn check_body_size(len: u64, max_bytes: usize) -> Result<()> {
    if len > max_bytes as u64 {
        return Err(GithubError::Other(format!("response body exceeds {max_bytes} bytes")).into());
    }
    Ok(())
}

/// The real transport: reqwest with a bearer token.
pub struct HttpTransport {
    http: reqwest::blocking::Client,
    /// The same, without following redirects: image hops are followed one by one.
    images: reqwest::blocking::Client,
    token: String,
}

impl HttpTransport {
    /// Go's `oauth2.NewClient` has no timeout and relies on context cancellation; a
    /// blocking client has no context, so bound connects and whole requests instead.
    const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
    const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

    pub fn new(token: &str) -> Result<Self> {
        let builder = || {
            reqwest::blocking::Client::builder()
                .user_agent(concat!("review-deck/", env!("CARGO_PKG_VERSION")))
                .connect_timeout(Self::CONNECT_TIMEOUT)
                .timeout(Self::REQUEST_TIMEOUT)
        };
        // This client sends mutations, so only explicit read-side retries are allowed.
        let http = builder()
            .retry(reqwest::retry::never())
            .build()
            .map_err(|e| GithubError::Other(e.to_string()))?;
        let images = builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| GithubError::Other(e.to_string()))?;
        Ok(Self {
            http,
            images,
            token: token.to_string(),
        })
    }

    fn send(&self, request: reqwest::blocking::RequestBuilder) -> Result<HttpResponse> {
        self.send_limited(request.bearer_auth(&self.token), None)
    }

    /// Sends `request`; with `max_bytes`, refuses a larger `Content-Length` and stops
    /// reading once the body passes the limit.
    fn send_limited(
        &self,
        request: reqwest::blocking::RequestBuilder,
        max_bytes: Option<usize>,
    ) -> Result<HttpResponse> {
        let mut response = request
            .send()
            .map_err(|e| GithubError::Transport(e.to_string()))?;
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string())))
            .collect();
        let body = match max_bytes {
            None => response
                .bytes()
                .map_err(|e| GithubError::Transport(e.to_string()))?
                .to_vec(),
            Some(max) => {
                use std::io::Read as _;
                if let Some(len) = response.content_length() {
                    check_body_size(len, max)?;
                }
                let mut body = Vec::new();
                (&mut response)
                    .take(max as u64 + 1)
                    .read_to_end(&mut body)
                    .map_err(|e| GithubError::Transport(e.to_string()))?;
                check_body_size(body.len() as u64, max)?;
                body
            }
        };
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

impl Transport for HttpTransport {
    fn graphql(&self, request: &GraphQlRequest) -> Result<HttpResponse> {
        self.send(self.http.post(GRAPHQL_URL).json(request))
    }

    fn get(&self, url: &str, accept: Option<&str>) -> Result<HttpResponse> {
        let mut request = self.http.get(url);
        if let Some(accept) = accept {
            request = request.header(reqwest::header::ACCEPT, accept);
        }
        self.send(request)
    }

    fn get_limited(&self, url: &str, max_bytes: usize) -> Result<HttpResponse> {
        self.send_limited(self.http.get(url).bearer_auth(&self.token), Some(max_bytes))
    }

    fn get_image_hop(&self, url: &str, with_token: bool, max_bytes: usize) -> Result<HttpResponse> {
        let mut request = self.images.get(url);
        if with_token {
            request = request.bearer_auth(&self.token);
        }
        self.send_limited(request, Some(max_bytes))
    }
}

/// The GitHub client (Go's `Client`). Cheap to clone.
#[derive(Clone)]
pub struct Client {
    transport: Arc<dyn Transport>,
    log: Option<LogFn>,
    retry_delay: Duration,
}

impl Client {
    /// Go waits 3s before retrying a transient search failure.
    const RETRY_DELAY: Duration = Duration::from_secs(3);

    /// A client for the given personal access token (Go's `NewClient`).
    pub fn new(token: &str) -> Result<Self> {
        Ok(Self::with_transport(Arc::new(HttpTransport::new(token)?)))
    }

    pub fn with_transport(transport: Arc<dyn Transport>) -> Self {
        Self {
            transport,
            log: None,
            retry_delay: Self::RETRY_DELAY,
        }
    }

    /// Set the logging callback for query tracing (Go's `SetLogFunc`).
    pub fn set_log_func(&mut self, log: LogFn) {
        self.log = Some(log);
    }

    /// Change the delay before retrying a transient search failure (tests use zero).
    pub fn set_retry_delay(&mut self, delay: Duration) {
        self.retry_delay = delay;
    }

    /// Fetch an image for display, as Go's `ImageProxyMiddleware` did: only http(s) URLs
    /// on GitHub hosts are fetched. Redirects are followed hop by hop and the token goes
    /// only to GitHub hosts, so `github.com/user-attachments/assets/...` reaches its
    /// signed S3 URL without the token (which S3 rejects, and which must not leave GitHub).
    /// Returns the upstream content type (may be empty) and body. Go forwarded the
    /// upstream status to the webview; here a non-2xx status is an error, as is a body
    /// over [`MAX_IMAGE_BYTES`] or a web page (what github.com serves for a private
    /// attachment without a browser session: see [`attachments`]).
    pub fn fetch_image(&self, url: &str) -> Result<(String, Vec<u8>)> {
        if !is_allowed_image_url(url) {
            return Err(GithubError::Other(format!("url not allowed: {url}")).into());
        }
        let mut current = reqwest::Url::parse(url)
            .map_err(|e| GithubError::Other(format!("bad image url {url}: {e}")))?;
        for _ in 0..=MAX_IMAGE_REDIRECTS {
            let hop = current.as_str();
            let response =
                self.transport
                    .get_image_hop(hop, is_allowed_image_url(hop), MAX_IMAGE_BYTES)?;
            if let (301 | 302 | 303 | 307 | 308, Some(location)) =
                (response.status, response.header("location"))
            {
                current = current
                    .join(location)
                    .ok()
                    .filter(|next| matches!(next.scheme(), "http" | "https"))
                    .ok_or_else(|| {
                        GithubError::Other(format!("image: bad redirect to {location:?}"))
                    })?;
                continue;
            }
            if !(200..300).contains(&response.status) {
                let message = format!("image proxy: upstream returned {}", response.status_line());
                return Err(GithubError::from_status(&response, message).into());
            }
            let content_type = response.content_type().unwrap_or_default().to_string();
            if content_type.starts_with("text/html") {
                return Err(GithubError::Other(format!(
                    "image: {url} returned a web page, not an image"
                ))
                .into());
            }
            return Ok((content_type, response.body));
        }
        Err(GithubError::Other(format!("image: too many redirects for {url}")).into())
    }

    pub(crate) fn logf(&self, tag: &str, message: &str) {
        eprintln!("[github] {tag}: {message}");
        if let Some(log) = &self.log {
            log(tag, message);
        }
    }

    pub(crate) fn rest_get(&self, url: &str, accept: &str) -> Result<HttpResponse> {
        self.transport.get(url, Some(accept))
    }

    /// Run a GraphQL query or mutation and decode `data` into `T`, as
    /// shurcooL/graphql's `Client.do` does.
    pub(crate) fn graphql<T: DeserializeOwned + Default>(
        &self,
        query: &str,
        variables: Option<Value>,
    ) -> Result<T> {
        self.graphql_request(query, variables, false)
    }

    pub(crate) fn mutate<T: DeserializeOwned + Default>(
        &self,
        mutation: &str,
        input: Value,
    ) -> Result<T> {
        self.graphql_request(mutation, Some(serde_json::json!({ "input": input })), true)
    }

    fn graphql_request<T: DeserializeOwned + Default>(
        &self,
        query: &str,
        variables: Option<Value>,
        write: bool,
    ) -> Result<T> {
        let request = GraphQlRequest {
            query: query.to_owned(),
            variables,
        };
        let response = self.transport.graphql(&request)?;
        let data = parse_graphql_response(&response, write)?;
        decode(data).map_err(|_| {
            GithubError::Protocol("GitHub returned unexpected GraphQL data".into()).into()
        })
    }

    pub(crate) fn retry_delay(&self) -> Duration {
        self.retry_delay
    }
}

/// Hosts (and their subdomains) the image proxy may send the token to, from Go's
/// `ImageProxyMiddleware`. The other entries in Go's list are subdomains of these.
const IMAGE_HOSTS: [&str; 2] = ["githubusercontent.com", "github.com"];

/// Go's `isAllowed`: an http(s) URL whose host is, or is a subdomain of, a GitHub host.
pub fn is_allowed_image_url(raw: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(raw) else {
        return false;
    };
    if url.scheme() != "https" && url.scheme() != "http" {
        return false;
    }
    let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
    IMAGE_HOSTS
        .iter()
        .any(|allowed| host == *allowed || host.ends_with(&format!(".{allowed}")))
}

/// Check the status and `errors` of a GraphQL response and return its `data`.
fn parse_graphql_response(response: &HttpResponse, write: bool) -> Result<Value> {
    if response.status != 200 {
        return Err(GithubError::from_api_status(response).into());
    }

    #[derive(serde::Deserialize)]
    struct Envelope {
        #[serde(default)]
        data: Value,
        #[serde(default)]
        errors: Option<Vec<GraphQlErrorEntry>>,
    }
    #[derive(serde::Deserialize)]
    struct GraphQlErrorEntry {
        #[serde(default)]
        message: String,
        #[serde(rename = "type")]
        kind: Option<String>,
        extensions: Option<Extensions>,
    }
    #[derive(serde::Deserialize)]
    struct Extensions {
        code: Option<String>,
    }

    let envelope: Envelope = serde_json::from_slice(&response.body)
        .map_err(|_| GithubError::Protocol("GitHub returned an invalid GraphQL response".into()))?;
    if let Some(mut errors) = envelope.errors.filter(|e| !e.is_empty()) {
        if write
            && envelope
                .data
                .as_object()
                .is_some_and(|data| data.values().any(|value| !value.is_null()))
        {
            // A payload with errors cannot establish that the write was rejected.
            let reason = std::mem::take(&mut errors[0].message);
            return Err(GithubError::Protocol(reason).into());
        }
        // Use the reason from the error that determined the classification.
        let code = |entry: &GraphQlErrorEntry, kind: &str| {
            entry.kind.as_deref() == Some(kind)
                || entry.extensions.as_ref().and_then(|e| e.code.as_deref()) == Some(kind)
        };
        if let Some(rate) = errors.iter().find(|entry| code(entry, "RATE_LIMITED")) {
            return Err(GithubError::RateLimited {
                reset_at: error::rate_limit_reset(response),
                message: rate.message.clone(),
            }
            .into());
        }
        if let Some(auth) = errors.iter().find(|entry| code(entry, "UNAUTHENTICATED")) {
            return Err(GithubError::Auth {
                message: auth.message.clone(),
            }
            .into());
        }
        if let Some(forbidden) = errors.iter().find(|entry| code(entry, "FORBIDDEN")) {
            return Err(GithubError::Http {
                status: 403,
                message: forbidden.message.clone(),
            }
            .into());
        }
        return Err(
            GithubError::GraphQl(errors.into_iter().map(|entry| entry.message).collect()).into(),
        );
    }
    if envelope.data.is_null() {
        return Err(GithubError::Protocol("GitHub returned no GraphQL data".into()).into());
    }
    Ok(envelope.data)
}

/// Decode GraphQL data leniently like Go's jsonutil: `null` leaves the zero value.
pub(crate) fn decode<T: DeserializeOwned + Default>(mut data: Value) -> Result<T> {
    if data.is_null() {
        return Ok(T::default());
    }
    strip_nulls(&mut data);
    Ok(serde_json::from_value(data)?)
}

/// Decode a REST JSON body leniently like Go's `encoding/json`: `null` gives the zero value.
pub(crate) fn decode_json<T: DeserializeOwned + Default>(body: &[u8]) -> Result<T> {
    decode(serde_json::from_slice(body)?)
}

/// Remove `null` object members (so `#[serde(default)]` fills them) and turn `null` list
/// elements into empty objects (Go decodes them as zero structs).
fn strip_nulls(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.retain(|_, v| !v.is_null());
            map.values_mut().for_each(strip_nulls);
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                if item.is_null() {
                    *item = Value::Object(serde_json::Map::new());
                } else {
                    strip_nulls(item);
                }
            }
        }
        _ => {}
    }
}

/// Shorten a query string for log display (Go's `truncateQuery`).
pub(crate) fn truncate_query(q: &str, max: usize) -> String {
    if q.len() <= max {
        return q.to_string();
    }
    format!("{}...", &q[..floor_char_boundary(q, max)])
}

/// The largest char boundary at or below `index` (Go slices bytes; Rust cannot split a char).
pub(crate) fn floor_char_boundary(s: &str, index: usize) -> usize {
    let mut i = index.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Go's `time.Duration.String()`, for log lines like Go's `time.Since(start)`.
pub(crate) fn go_duration(d: Duration) -> String {
    let ns = d.as_nanos();
    if ns == 0 {
        return "0s".to_string();
    }
    if ns < 1_000 {
        return format!("{ns}ns");
    }
    if ns < 1_000_000 {
        return fraction(ns, 1_000, 3, "µs");
    }
    if ns < 1_000_000_000 {
        return fraction(ns, 1_000_000, 6, "ms");
    }
    let secs = ns / 1_000_000_000;
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    let mut out = String::new();
    if h > 0 {
        out.push_str(&format!("{h}h"));
    }
    if h > 0 || m > 0 {
        out.push_str(&format!("{m}m"));
    }
    out.push_str(&fraction(
        s * 1_000_000_000 + ns % 1_000_000_000,
        1_000_000_000,
        9,
        "s",
    ));
    out
}

fn fraction(value: u128, unit: u128, digits: usize, suffix: &str) -> String {
    let (whole, rem) = (value / unit, value % unit);
    if rem == 0 {
        return format!("{whole}{suffix}");
    }
    let frac = format!("{rem:0digits$}");
    format!("{whole}.{}{suffix}", frac.trim_end_matches('0'))
}

pub(crate) fn since(start: Instant) -> String {
    go_duration(start.elapsed())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::fake::FakeTransport;

    #[test]
    fn go_duration_matches_go() {
        let cases = [
            (Duration::ZERO, "0s"),
            (Duration::from_nanos(500), "500ns"),
            (Duration::from_nanos(132_708), "132.708µs"),
            (Duration::from_nanos(1_577_166), "1.577166ms"),
            (Duration::from_millis(3000), "3s"),
            (Duration::from_millis(2500), "2.5s"),
            (Duration::from_secs(120), "2m0s"),
            (Duration::from_millis(3_723_500), "1h2m3.5s"),
        ];
        for (d, want) in cases {
            assert_eq!(go_duration(d), want);
        }
    }

    #[test]
    fn truncate_query_respects_utf8_boundaries() {
        assert_eq!(truncate_query("abc", 3), "abc");
        assert_eq!(truncate_query("abcdef", 3), "abc...");
        assert_eq!(truncate_query("aé", 2), "a...");
    }

    #[test]
    fn graphql_errors_and_statuses_are_classified() {
        let fake = FakeTransport::new();
        fake.on_graphql(
            "viewer",
            r#"{"data":{"viewer":null},"errors":[{"message":"first"},{"message":"second"}]}"#,
        );
        let client = Client::with_transport(Arc::new(fake.clone()));
        let err = client.get_viewer().unwrap_err();
        assert_eq!(
            err.github(),
            Some(&GithubError::GraphQl(vec!["first".into(), "second".into()]))
        );
        assert_eq!(err.to_string(), "first");

        fake.on_graphql(
            "viewer",
            r#"{"errors":[{"type":"RATE_LIMITED","message":"API rate limit exceeded for user ID 1."}]}"#,
        );
        let err = client.get_viewer().unwrap_err();
        assert!(matches!(
            err.github(),
            Some(GithubError::RateLimited { .. })
        ));
        assert!(!err.is_transient());

        fake.on_graphql_response("viewer", 401, r#"{"message":"Bad credentials"}"#);
        let err = client.get_viewer().unwrap_err();
        assert!(matches!(err.github(), Some(GithubError::Auth { .. })));
        assert_eq!(
            err.to_string(),
            "GitHub API returned 401 Unauthorized: Bad credentials"
        );

        fake.on_graphql_response("viewer", 502, "<html>private proxy diagnostics</html>");
        let err = client.get_viewer().unwrap_err();
        assert!(err.is_transient());
        assert_eq!(err.to_string(), "GitHub API returned 502 Bad Gateway");
    }

    #[test]
    fn graphql_write_with_partial_data_does_not_report_a_definite_rejection() {
        let fake = FakeTransport::new();
        fake.on_graphql(
            "addPullRequestReview",
            r#"{"data":{"addPullRequestReview":{"pullRequestReview":null}},"errors":[{"message":"Could not read the submitted review"}]}"#,
        );
        let error = Client::with_transport(Arc::new(fake))
            .approve_pr("PR_1", "")
            .unwrap_err();
        assert!(error.github().unwrap().mutation_outcome_unknown());
        assert!(
            error
                .to_string()
                .contains("Could not read the submitted review")
        );
    }

    #[test]
    fn graphql_rate_limit_reads_reset_header() {
        let fake = FakeTransport::new();
        let mut response = crate::github::fake::json_response(
            r#"{"errors":[{"type":"RATE_LIMITED","message":"API rate limit exceeded"}]}"#,
        );
        response
            .headers
            .push(("X-RateLimit-Reset".into(), "1800000000".into()));
        fake.on_graphql_http("viewer", response);
        let err = Client::with_transport(Arc::new(fake))
            .get_viewer()
            .unwrap_err();
        assert_eq!(
            err.github(),
            Some(&GithubError::RateLimited {
                reset_at: chrono::DateTime::from_timestamp(1_800_000_000, 0),
                message: "API rate limit exceeded".into(),
            })
        );
    }

    #[test]
    fn image_proxy_allows_only_github_hosts() {
        let allowed = [
            "https://avatars.githubusercontent.com/u/1?v=4",
            "https://private-user-images.githubusercontent.com/1/a.png?jwt=x",
            "https://github.com/user-attachments/assets/abc",
            "http://GITHUB.com/a.png",
            "https://githubusercontent.com/x",
        ];
        let denied = [
            "https://evil.com/a.png",
            "https://github.com.evil.com/a.png",
            "https://evilgithub.com/a.png",
            "https://notgithubusercontent.com/a.png",
            "ftp://github.com/a.png",
            "file:///etc/passwd",
            "github.com/a.png",
            "",
        ];
        for url in allowed {
            assert!(is_allowed_image_url(url), "{url} should be allowed");
        }
        for url in denied {
            assert!(!is_allowed_image_url(url), "{url} should be denied");
        }
    }

    #[test]
    fn fetch_image_never_sends_disallowed_urls() {
        let fake = FakeTransport::new();
        let mut png = crate::github::fake::response(200, "PNG");
        png.headers = vec![("Content-Type".into(), "image/png".into())];
        fake.on_get("", png);
        let client = Client::with_transport(Arc::new(fake.clone()));

        let err = client.fetch_image("https://evil.com/a.png").unwrap_err();
        assert!(err.to_string().contains("url not allowed"), "{err}");
        assert!(
            fake.get_calls().is_empty(),
            "token must not reach other hosts"
        );

        let (content_type, body) = client
            .fetch_image("https://avatars.githubusercontent.com/u/1")
            .unwrap();
        assert_eq!(
            (content_type.as_str(), body.as_slice()),
            ("image/png", &b"PNG"[..])
        );

        fake.on_get("", crate::github::fake::response(404, ""));
        let err = client
            .fetch_image("https://avatars.githubusercontent.com/u/2")
            .unwrap_err();
        assert!(matches!(
            err.github(),
            Some(GithubError::Http { status: 404, .. })
        ));
    }

    fn redirect(to: &str) -> HttpResponse {
        HttpResponse {
            status: 302,
            headers: vec![("Location".into(), to.into())],
            body: Vec::new(),
        }
    }

    fn png() -> HttpResponse {
        let mut png = crate::github::fake::response(200, "PNG");
        png.headers = vec![("Content-Type".into(), "image/png".into())];
        png
    }

    #[test]
    fn fetch_image_follows_redirects_sending_the_token_only_to_github_hosts() {
        let fake = FakeTransport::new();
        let asset =
            "https://github.com/user-attachments/assets/b65281bf-b88a-4031-9b9b-e13bc57facd6";
        let s3 = "https://github-production-user-asset-6210df.s3.amazonaws.com/1/2.png?X-Amz-Signature=s";
        fake.on_get(asset, redirect(s3));
        fake.on_get("amazonaws.com", png());
        let client = Client::with_transport(Arc::new(fake.clone()));
        let (content_type, body) = client.fetch_image(asset).unwrap();
        assert_eq!(
            (content_type.as_str(), body.as_slice()),
            ("image/png", &b"PNG"[..])
        );
        assert_eq!(
            fake.image_hops(),
            [(asset.to_string(), true), (s3.to_string(), false)],
            "the signed S3 URL is fetched without the token"
        );

        // A relative redirect on a GitHub host keeps the token.
        let fake = FakeTransport::new();
        fake.on_get("/u/1", redirect("/u/1/v2"));
        fake.on_get("/u/1/v2", png());
        let client = Client::with_transport(Arc::new(fake.clone()));
        client
            .fetch_image("https://avatars.githubusercontent.com/u/1")
            .unwrap();
        assert_eq!(
            fake.image_hops(),
            [
                (
                    "https://avatars.githubusercontent.com/u/1".to_string(),
                    true
                ),
                (
                    "https://avatars.githubusercontent.com/u/1/v2".to_string(),
                    true
                ),
            ]
        );
    }

    #[test]
    fn fetch_image_refuses_pages_bad_redirects_and_loops() {
        // A private attachment fetched with a token: github.com serves a web page.
        let fake = FakeTransport::new();
        let mut page = crate::github::fake::response(200, "<!DOCTYPE html>");
        page.headers = vec![("Content-Type".into(), "text/html; charset=utf-8".into())];
        fake.on_get("user-attachments", page);
        fake.on_get("/loop", redirect("https://github.com/loop"));
        fake.on_get("/file", redirect("file:///etc/passwd"));
        let client = Client::with_transport(Arc::new(fake.clone()));
        let err = client
            .fetch_image(
                "https://github.com/user-attachments/assets/a1044263-6e9e-48c8-baa3-a8819847cd2c",
            )
            .unwrap_err();
        assert!(err.to_string().contains("web page"), "{err}");
        let err = client.fetch_image("https://github.com/loop").unwrap_err();
        assert!(err.to_string().contains("too many redirects"), "{err}");
        let err = client.fetch_image("https://github.com/file").unwrap_err();
        assert!(err.to_string().contains("bad redirect"), "{err}");
        assert_eq!(
            fake.image_hops()
                .iter()
                .filter(|(url, _)| url.contains("/loop"))
                .count(),
            MAX_IMAGE_REDIRECTS + 1
        );
    }

    #[test]
    fn fetch_image_refuses_oversized_bodies() {
        let fake = FakeTransport::new();
        let mut big = crate::github::fake::response(200, "");
        big.body = vec![0; MAX_IMAGE_BYTES + 1];
        fake.on_get("", big);
        let client = Client::with_transport(Arc::new(fake));
        let err = client
            .fetch_image("https://avatars.githubusercontent.com/u/1")
            .unwrap_err();
        assert!(err.to_string().contains("exceeds"), "{err}");
    }

    #[test]
    fn logs_through_log_func() {
        let fake = FakeTransport::new();
        fake.on_graphql("node(id: $id)", r#"{"data":{"node":{}}}"#);
        let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let mut client = Client::with_transport(Arc::new(fake));
        let sink = lines.clone();
        client.set_log_func(Arc::new(move |tag, detail| {
            sink.lock().unwrap().push(format!("{tag} {detail}"))
        }));
        client.get_pr_check_runs("PR_1").unwrap();
        let lines = lines.lock().unwrap();
        assert_eq!(lines[0], "gql:checkRuns nodeID=PR_1");
        assert!(lines[1].starts_with("gql:checkRuns OK 0 runs in "));
    }
}
