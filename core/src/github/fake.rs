//! An in-memory [`Transport`] for tests: canned responses matched by substring, and a
//! record of every request.
//!
//! Routes are matched newest first. A route's queued (one-shot) responses are used before
//! its standing response, so retry tests can queue a failure followed by a success.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};

use super::{GithubError, GraphQlRequest, HttpResponse, Transport};
use crate::Result;

/// A request the fake received.
#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    GraphQl(GraphQlRequest),
    Get { url: String, accept: Option<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    GraphQl,
    Get,
}

struct Route {
    kind: Kind,
    pattern: String,
    queued: VecDeque<HttpResponse>,
    standing: Option<HttpResponse>,
}

#[derive(Default)]
struct Inner {
    routes: Vec<Route>,
    calls: Vec<Call>,
    /// `(url, with_token)` of every image hop, also recorded as a GET.
    image_hops: Vec<(String, bool)>,
}

#[derive(Clone, Default)]
pub struct FakeTransport {
    inner: Arc<Mutex<Inner>>,
}

/// A 200 response with a JSON body.
pub fn json_response(body: &str) -> HttpResponse {
    response(200, body)
}

pub fn response(status: u16, body: &str) -> HttpResponse {
    HttpResponse {
        status,
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: body.as_bytes().to_vec(),
    }
}

impl FakeTransport {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn route(&self, kind: Kind, pattern: &str) -> MutexGuard<'_, Inner> {
        let mut inner = self.lock();
        if !inner
            .routes
            .iter()
            .any(|r| r.kind == kind && r.pattern == pattern)
        {
            inner.routes.push(Route {
                kind,
                pattern: pattern.to_string(),
                queued: VecDeque::new(),
                standing: None,
            });
        }
        inner
    }

    fn set(&self, kind: Kind, pattern: &str, response: HttpResponse, once: bool) {
        let mut inner = self.route(kind, pattern);
        // Move the route to the end so it takes precedence over older, broader patterns.
        let index = inner
            .routes
            .iter()
            .position(|r| r.kind == kind && r.pattern == pattern)
            .unwrap_or_default();
        let mut route = inner.routes.remove(index);
        if once {
            route.queued.push_back(response);
        } else {
            route.standing = Some(response);
        }
        inner.routes.push(route);
    }

    /// Answer every GraphQL query containing `pattern` with HTTP 200 and `body`.
    pub fn on_graphql(&self, pattern: &str, body: &str) {
        self.set(Kind::GraphQl, pattern, json_response(body), false);
    }

    pub fn on_graphql_response(&self, pattern: &str, status: u16, body: &str) {
        self.set(Kind::GraphQl, pattern, response(status, body), false);
    }

    /// Answer every GraphQL query containing `pattern` with a full response (headers too).
    pub fn on_graphql_http(&self, pattern: &str, response: HttpResponse) {
        self.set(Kind::GraphQl, pattern, response, false);
    }

    /// Answer the next GraphQL query containing `pattern` once.
    pub fn queue_graphql(&self, pattern: &str, body: &str) {
        self.set(Kind::GraphQl, pattern, json_response(body), true);
    }

    /// Answer every GET whose URL contains `pattern`.
    pub fn on_get(&self, pattern: &str, response: HttpResponse) {
        self.set(Kind::Get, pattern, response, false);
    }

    /// Answer the next GET whose URL contains `pattern` once.
    pub fn queue_get(&self, pattern: &str, response: HttpResponse) {
        self.set(Kind::Get, pattern, response, true);
    }

    pub fn calls(&self) -> Vec<Call> {
        self.lock().calls.clone()
    }

    pub fn graphql_calls(&self) -> Vec<GraphQlRequest> {
        self.calls()
            .into_iter()
            .filter_map(|c| match c {
                Call::GraphQl(r) => Some(r),
                Call::Get { .. } => None,
            })
            .collect()
    }

    /// `(url, with_token)` of every [`Transport::get_image_hop`].
    pub fn image_hops(&self) -> Vec<(String, bool)> {
        self.lock().image_hops.clone()
    }

    /// `(url, accept)` of every GET.
    pub fn get_calls(&self) -> Vec<(String, Option<String>)> {
        self.calls()
            .into_iter()
            .filter_map(|c| match c {
                Call::Get { url, accept } => Some((url, accept)),
                Call::GraphQl(_) => None,
            })
            .collect()
    }

    fn answer(&self, kind: Kind, subject: &str, call: Call) -> Result<HttpResponse> {
        let mut inner = self.lock();
        inner.calls.push(call);
        let route = inner
            .routes
            .iter_mut()
            .rev()
            .filter(|r| r.kind == kind && subject.contains(&r.pattern))
            .find(|r| !r.queued.is_empty() || r.standing.is_some());
        match route {
            Some(route) => match route.queued.pop_front() {
                Some(response) => Ok(response),
                None => Ok(route.standing.clone().unwrap_or_default()),
            },
            None => {
                Err(GithubError::Other(format!("fake transport: no response for {subject}")).into())
            }
        }
    }
}

impl Transport for FakeTransport {
    fn graphql(&self, request: &GraphQlRequest) -> Result<HttpResponse> {
        self.answer(
            Kind::GraphQl,
            &request.query,
            Call::GraphQl(request.clone()),
        )
    }

    fn get(&self, url: &str, accept: Option<&str>) -> Result<HttpResponse> {
        self.answer(
            Kind::Get,
            url,
            Call::Get {
                url: url.to_string(),
                accept: accept.map(str::to_string),
            },
        )
    }

    fn get_image_hop(&self, url: &str, with_token: bool, max_bytes: usize) -> Result<HttpResponse> {
        self.lock().image_hops.push((url.to_string(), with_token));
        self.get_limited(url, max_bytes)
    }
}
