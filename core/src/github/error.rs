//! GitHub API errors.

use chrono::{DateTime, Utc};
use serde_json::Value;

use super::HttpResponse;

/// GitHub's message for a GraphQL execution failure (returned with HTTP 200).
const EXECUTION_ERROR: &str = "Something went wrong while executing your query";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GithubError {
    /// HTTP 401: the token is missing, invalid or revoked.
    #[error("{message}")]
    Auth { message: String },
    /// A primary or secondary rate limit: HTTP 403/429 with rate-limit headers, or a
    /// GraphQL `RATE_LIMITED` error. `reset_at` is when GitHub says to try again, if known.
    #[error("{message}")]
    RateLimited {
        reset_at: Option<DateTime<Utc>>,
        message: String,
    },
    /// HTTP 502 or 504, which Go's `isTransientError` retries.
    #[error("{message}")]
    Transient { status: u16, message: String },
    /// The `errors` array of a GraphQL response. Displays the first message, as
    /// shurcooL/graphql does.
    #[error("{}", .0.first().map(String::as_str).unwrap_or("graphql error"))]
    GraphQl(Vec<String>),
    /// Any other non-success HTTP status.
    #[error("{message}")]
    Http { status: u16, message: String },
    /// The request or response body could not be transferred.
    #[error("{0}")]
    Transport(String),
    /// GitHub did not return a usable GraphQL response.
    #[error("{0}")]
    Protocol(String),
    #[error("{0}")]
    Other(String),
}

impl GithubError {
    /// Port of Go's `isTransientError`.
    pub fn is_transient(&self) -> bool {
        matches!(self, GithubError::Transient { .. }) || is_transient_message(&self.to_string())
    }

    /// Whether a write might have reached GitHub without a definitive response.
    pub fn mutation_outcome_unknown(&self) -> bool {
        match self {
            Self::Transport(_) | Self::Protocol(_) | Self::Transient { .. } => true,
            Self::Http { status, .. } => *status == 408 || (500..600).contains(status),
            Self::GraphQl(messages) => messages
                .iter()
                .any(|message| message.contains(EXECUTION_ERROR)),
            _ => false,
        }
    }

    /// Report the HTTP status and GitHub's JSON reason, never a raw proxy response.
    pub(super) fn from_api_status(response: &HttpResponse) -> Self {
        let mut message = format!("GitHub API returned {}", response.status_line());
        if let Ok(reason) = serde_json::from_slice::<Value>(&response.body) {
            let mut details = reason["errors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|entry| {
                    api_message(entry.as_str().or_else(|| entry["message"].as_str()))
                });
            let primary = api_message(reason["message"].as_str()).or_else(|| details.next());
            for (index, detail) in primary
                .into_iter()
                .chain(details.filter(|detail| Some(*detail) != primary))
                .enumerate()
            {
                message.push_str(if index == 0 { ": " } else { "; " });
                message.push_str(detail);
            }
        }
        Self::from_status(response, message)
    }

    pub(super) fn from_status(response: &HttpResponse, message: String) -> Self {
        let status = response.status;
        match status {
            401 => GithubError::Auth { message },
            403 | 429 if status == 429 || is_rate_limit_response(response, &message) => {
                GithubError::RateLimited {
                    reset_at: rate_limit_reset(response),
                    message,
                }
            }
            502 | 504 => GithubError::Transient { status, message },
            _ => GithubError::Http { status, message },
        }
    }
}

/// Go's `isTransientError` works on the error text.
pub(crate) fn is_transient_message(message: &str) -> bool {
    message.contains("502") || message.contains("504") || message.contains(EXECUTION_ERROR)
}

fn api_message(message: Option<&str>) -> Option<&str> {
    message
        .map(str::trim)
        .filter(|text| !text.is_empty() && !text.starts_with('<'))
}

fn is_rate_limit_response(response: &HttpResponse, message: &str) -> bool {
    response.header("x-ratelimit-remaining") == Some("0")
        || response.header("retry-after").is_some()
        || {
            let message = message.to_ascii_lowercase();
            message.contains("rate limit exceeded") || message.contains("secondary rate limit")
        }
}

/// `x-ratelimit-reset` (Unix seconds), else now + `retry-after` seconds.
pub(super) fn rate_limit_reset(response: &HttpResponse) -> Option<DateTime<Utc>> {
    if let Some(reset) = response
        .header("x-ratelimit-reset")
        .and_then(|v| v.trim().parse::<i64>().ok())
    {
        return DateTime::from_timestamp(reset, 0);
    }
    response
        .header("retry-after")
        .and_then(|v| v.trim().parse::<i64>().ok())
        .map(|secs| Utc::now() + chrono::Duration::seconds(secs))
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXECUTION_ERROR_MESSAGE: &str = "Something went wrong while executing your query on 2026-11-10T15:37:15Z. Please include `EA6A:29D133:15246AB:202630A:6AF33A26` when reporting this issue.";

    #[test]
    fn is_transient_error() {
        // Ported from Go's TestIsTransientError ("nil" has no Rust equivalent).
        let cases = [
            ("execution error", EXECUTION_ERROR_MESSAGE, true),
            (
                "bad gateway",
                "non-200 OK status code: 502 Bad Gateway",
                true,
            ),
            (
                "gateway timeout",
                "non-200 OK status code: 504 Gateway Timeout",
                true,
            ),
            (
                "validation error",
                "Field 'invalid' doesn't exist on type 'PullRequest'",
                false,
            ),
            ("authentication error", "Bad credentials", false),
            ("rate limit", "API rate limit exceeded", false),
        ];
        for (name, message, want) in cases {
            assert_eq!(
                GithubError::Other(message.into()).is_transient(),
                want,
                "{name}"
            );
            assert_eq!(
                GithubError::GraphQl(vec![message.into()]).is_transient(),
                want,
                "{name} (graphql)"
            );
            let wrapped =
                crate::error::wrap("github graphql search", GithubError::Other(message.into()));
            assert_eq!(wrapped.is_transient(), want, "{name} (wrapped)");
        }
    }

    fn response(status: u16, headers: &[(&str, &str)]) -> HttpResponse {
        HttpResponse {
            status,
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            body: Vec::new(),
        }
    }

    #[test]
    fn classifies_status_codes() {
        let msg = || "m".to_string();
        assert!(matches!(
            GithubError::from_status(&response(401, &[]), msg()),
            GithubError::Auth { .. }
        ));
        assert_eq!(
            GithubError::from_status(
                &response(
                    403,
                    &[
                        ("X-RateLimit-Remaining", "0"),
                        ("X-RateLimit-Reset", "1800000000")
                    ]
                ),
                msg()
            ),
            GithubError::RateLimited {
                reset_at: DateTime::from_timestamp(1_800_000_000, 0),
                message: msg()
            }
        );
        assert!(matches!(
            GithubError::from_status(&response(429, &[]), msg()),
            GithubError::RateLimited { reset_at: None, .. }
        ));
        assert!(matches!(
            GithubError::from_status(&response(403, &[("retry-after", "60")]), msg()),
            GithubError::RateLimited {
                reset_at: Some(_),
                ..
            }
        ));
        assert!(matches!(
            GithubError::from_status(&response(403, &[]), msg()),
            GithubError::Http { status: 403, .. }
        ));
        let gateway = GithubError::from_status(&response(502, &[]), msg());
        assert!(matches!(
            gateway,
            GithubError::Transient { status: 502, .. }
        ));
        assert!(gateway.is_transient());
        assert!(!GithubError::from_status(&response(503, &[]), msg()).is_transient());
    }
}
