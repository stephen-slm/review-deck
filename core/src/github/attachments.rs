//! Private PR attachments.
//!
//! A picture pasted into a PR or comment is stored as
//! `https://github.com/user-attachments/assets/<uuid>`. In a public repository that URL
//! redirects to a signed S3 URL. In a private one, github.com answers it only for a browser
//! session: with an API token it serves a web page. The API's rendered HTML (`bodyHTML`)
//! carries the same picture as `https://private-user-images.githubusercontent.com/...
//! <uuid>.<ext>?jwt=...`, a URL signed for a few minutes that loads with or without the
//! token. [`Client::attachment_urls`] reads those for a PR, its comments and reviews, and
//! [`attachment_id`] matches them to the Markdown's URLs.

use std::time::Instant;

use serde_json::Value;

use super::Client;
use crate::Result;

const ATTACHMENT_HTML_QUERY: &str = "query($id:ID!){node(id: $id){... on PullRequest{bodyHTML,comments(first: 100){nodes{bodyHTML}},reviews(first: 100){nodes{bodyHTML}},reviewThreads(first: 100){nodes{comments(first: 50){nodes{bodyHTML}}}}}}}";

const ASSETS_PREFIX: &str = "https://github.com/user-attachments/assets/";
const SIGNED_PREFIX: &str = "https://private-user-images.githubusercontent.com/";

/// Whether Markdown text links an attachment that may need a signed URL.
pub fn mentions_attachments(text: &str) -> bool {
    text.contains(ASSETS_PREFIX)
}

/// The UUIDs of the `github.com/user-attachments/assets/<uuid>` URLs in Markdown text.
pub fn attachment_ids(text: &str) -> Vec<String> {
    let mut ids = Vec::new();
    for (start, _) in text.match_indices(ASSETS_PREFIX) {
        if let Some(id) = attachment_id(&text[start..])
            && !ids.contains(&id)
        {
            ids.push(id);
        }
    }
    ids
}

fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.char_indices().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => c == '-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// The attachment's UUID, from `github.com/user-attachments/assets/<uuid>` or a signed
/// `private-user-images.githubusercontent.com/<user>/<n>-<uuid>.<ext>?jwt=...` URL.
pub fn attachment_id(url: &str) -> Option<String> {
    if let Some(rest) = url.strip_prefix(ASSETS_PREFIX) {
        let id = rest.get(..36)?;
        return is_uuid(id).then(|| id.to_ascii_lowercase());
    }
    let rest = url.strip_prefix(SIGNED_PREFIX)?;
    let file = rest.split(['?', '#']).next()?.rsplit('/').next()?;
    let stem = file.split('.').next()?;
    let id = stem.get(stem.len().checked_sub(36)?..)?;
    is_uuid(id).then(|| id.to_ascii_lowercase())
}

/// The signed image URLs in rendered HTML, `&amp;` decoded.
pub fn signed_urls(html: &str) -> Vec<String> {
    let mut urls = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find(SIGNED_PREFIX) {
        let tail = &rest[start..];
        let end = tail
            .find(['"', '\'', ' ', '<', '>', ')'])
            .unwrap_or(tail.len());
        let url = tail[..end].replace("&amp;", "&");
        if !urls.contains(&url) {
            urls.push(url);
        }
        rest = &tail[end..];
    }
    urls
}

fn collect_html(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, v) in map {
                match (key.as_str(), v) {
                    ("bodyHTML", Value::String(html)) => out.extend(signed_urls(html)),
                    _ => collect_html(v, out),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|v| collect_html(v, out)),
        _ => {}
    }
}

impl Client {
    /// `(uuid, signed URL)` for every attachment in the PR's description, comments,
    /// reviews and review comments.
    pub fn attachment_urls(&self, node_id: &str) -> Result<Vec<(String, String)>> {
        let start = Instant::now();
        let data: Value = self.graphql(
            ATTACHMENT_HTML_QUERY,
            Some(serde_json::json!({ "id": node_id })),
        )?;
        let mut urls = Vec::new();
        collect_html(&data, &mut urls);
        let found: Vec<(String, String)> = urls
            .into_iter()
            .filter_map(|url| Some((attachment_id(&url)?, url)))
            .collect();
        self.logf(
            "gql:attachments",
            &format!(
                "nodeID={node_id} {} signed in {:?}",
                found.len(),
                start.elapsed()
            ),
        );
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::github::fake::FakeTransport;

    const ID: &str = "a1044263-6e9e-48c8-baa3-a8819847cd2c";

    #[test]
    fn ids_are_found_in_markdown_and_html_sources() {
        let text = format!(
            "![image]({ASSETS_PREFIX}{ID})\n<img alt=\"x\" src=\"{ASSETS_PREFIX}{ID}\" />\n{ASSETS_PREFIX}nope"
        );
        assert_eq!(attachment_ids(&text), [ID]);
        assert!(mentions_attachments(&text));
        assert!(!mentions_attachments("![x](https://img.example/a.png)"));
    }

    #[test]
    fn ids_match_between_markdown_and_signed_urls() {
        assert_eq!(
            attachment_id(&format!("{ASSETS_PREFIX}{ID}")).as_deref(),
            Some(ID)
        );
        assert_eq!(
            attachment_id(&format!(
                "{SIGNED_PREFIX}177647991/728189402-{ID}.png?jwt=eyJ.x.y"
            ))
            .as_deref(),
            Some(ID)
        );
        for url in [
            "https://github.com/user-attachments/assets/not-a-uuid",
            "https://evil.com/user-attachments/assets/a1044263-6e9e-48c8-baa3-a8819847cd2c",
            "https://private-user-images.githubusercontent.com/1/2-short.png",
        ] {
            assert_eq!(attachment_id(url), None, "{url}");
        }
    }

    #[test]
    fn signed_urls_are_read_from_body_html_of_every_comment() {
        let signed = format!("{SIGNED_PREFIX}1/2-{ID}.png?jwt=abc&amp;x=1");
        let other = "b65281bf-b88a-4031-9b9b-e13bc57facd6";
        let body = serde_json::json!({"data": {"node": {
            "bodyHTML": format!("<p><img src=\"{signed}\" alt=\"image\"></p>"),
            "comments": {"nodes": [{"bodyHTML": format!(
                "<a href=\"{SIGNED_PREFIX}9/8-{other}.gif?jwt=q\"><img src=\"{SIGNED_PREFIX}9/8-{other}.gif?jwt=q\"></a>"
            )}]},
            "reviews": {"nodes": []},
            "reviewThreads": {"nodes": []},
        }}});
        let fake = FakeTransport::new();
        fake.on_graphql("bodyHTML", &body.to_string());
        let client = Client::with_transport(Arc::new(fake.clone()));
        let urls = client.attachment_urls("PR_1").unwrap();
        assert_eq!(
            urls,
            [
                (
                    ID.to_string(),
                    format!("{SIGNED_PREFIX}1/2-{ID}.png?jwt=abc&x=1")
                ),
                (
                    other.to_string(),
                    format!("{SIGNED_PREFIX}9/8-{other}.gif?jwt=q")
                ),
            ]
        );
        assert_eq!(
            fake.graphql_calls()[0].variables,
            Some(serde_json::json!({"id": "PR_1"}))
        );
    }
}
