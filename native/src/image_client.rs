//! GPUI's HTTP client, used by `img()` for avatars and markdown images.
//!
//! The web app sent GitHub-hosted images through Go's authenticated image proxy, so
//! private attachments loaded, and let the webview fetch any other image directly.
//! [`ImageClient`] does the same: GitHub hosts go through the core client (the token
//! never leaves GitHub hosts), everything else is a plain GET. Requests run on a small
//! worker pool, concurrent requests for one URL share a fetch, bodies over
//! [`MAX_IMAGE_BYTES`] are refused, and successful bodies are kept in a byte-capped LRU.
//!
//! A private repository's pasted picture (`github.com/user-attachments/assets/<uuid>`)
//! does not load with a token: github.com serves a web page. The detail page registers the
//! signed URLs the API renders for its PR ([`register_attachments`]), and a fetch of such a
//! URL uses the signed one, waiting briefly for it when github.com refused the plain one.
//! The body is cached under the Markdown's URL, so it outlives the signature.

use std::collections::HashMap;
use std::io::Read as _;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context as _, anyhow};
use bytes::Bytes;
use futures::FutureExt as _;
use futures::channel::oneshot;
use futures::future::BoxFuture;
use gpui::http_client::{self, AsyncBody, HttpClient, Request, Response, Url, http::HeaderValue};
pub use review_deck_core::github::MAX_IMAGE_BYTES;
use review_deck_core::github::attachments::attachment_id;
use review_deck_core::github::is_allowed_image_url;
use review_deck_core::services::Core;

use crate::debug_log::{LogLevel, report};

const WORKERS: usize = 4;
/// Encoded image bytes kept in memory.
pub const CACHE_BYTES: usize = 64 * 1024 * 1024;
const USER_AGENT: &str = "review-deck";

/// How an image URL is fetched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageRoute {
    /// A GitHub host while signed in: through the core client, with the token.
    Authenticated,
    /// Any other http(s) URL, or a GitHub host while signed out (Go's proxy fell back to
    /// `http.DefaultClient`): a GET without credentials.
    Plain,
    /// Not http(s).
    Rejected,
}

pub fn route_image(url: &str, signed_in: bool) -> ImageRoute {
    let http = Url::parse(url).is_ok_and(|u| matches!(u.scheme(), "http" | "https"));
    if !http {
        ImageRoute::Rejected
    } else if signed_in && is_allowed_image_url(url) {
        ImageRoute::Authenticated
    } else {
        ImageRoute::Plain
    }
}

/// How long a refused attachment waits for the detail page to register its signed URL.
const SIGNED_WAIT: Duration = Duration::from_secs(15);

/// Attachment UUID → signed URL, from the API's rendered HTML.
#[derive(Default)]
struct Signed {
    urls: Mutex<HashMap<String, String>>,
    changed: Condvar,
}

fn signed() -> &'static Signed {
    static SIGNED: OnceLock<Signed> = OnceLock::new();
    SIGNED.get_or_init(Signed::default)
}

/// Records signed attachment URLs (`Client::attachment_urls`), newest winning.
pub fn register_attachments(urls: impl IntoIterator<Item = (String, String)>) {
    let signed = signed();
    signed
        .urls
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .extend(urls);
    signed.changed.notify_all();
}

/// Whether a signed URL is known for the attachment.
pub fn has_signed_attachment(id: &str) -> bool {
    signed()
        .urls
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(id)
}

/// The signed URL for `id`, waiting up to `wait` for one to be registered.
fn signed_attachment(id: &str, wait: Duration) -> Option<String> {
    let signed = signed();
    let urls = signed.urls.lock().unwrap_or_else(|e| e.into_inner());
    let (urls, _) = signed
        .changed
        .wait_timeout_while(urls, wait, |urls| !urls.contains_key(id))
        .unwrap_or_else(|e| e.into_inner());
    urls.get(id).cloned()
}

#[derive(Clone)]
struct Fetched {
    content_type: String,
    body: Bytes,
}

type Job = Box<dyn FnOnce() + Send>;
/// Errors are shared between waiters as text (`anyhow::Error` is not `Clone`).
type Waiter = oneshot::Sender<Result<Fetched, String>>;

/// Least-recently-used cache bounded by total body size.
struct Cache {
    capacity: usize,
    bytes: usize,
    tick: u64,
    entries: HashMap<String, (Fetched, u64)>,
}

impl Cache {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            bytes: 0,
            tick: 0,
            entries: HashMap::new(),
        }
    }

    fn get(&mut self, url: &str) -> Option<Fetched> {
        self.tick += 1;
        let tick = self.tick;
        self.entries.get_mut(url).map(|(fetched, used)| {
            *used = tick;
            fetched.clone()
        })
    }

    fn insert(&mut self, url: String, fetched: Fetched) {
        let size = fetched.body.len();
        if size > self.capacity {
            return;
        }
        self.tick += 1;
        if let Some((old, _)) = self.entries.insert(url, (fetched, self.tick)) {
            self.bytes -= old.body.len();
        }
        self.bytes += size;
        while self.bytes > self.capacity {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(url, _)| url.clone())
            else {
                break;
            };
            if let Some((evicted, _)) = self.entries.remove(&oldest) {
                self.bytes -= evicted.body.len();
            }
        }
    }
}

struct Shared {
    core: Option<Arc<Core>>,
    plain: OnceLock<Result<reqwest::blocking::Client, String>>,
    cache: Mutex<Cache>,
    in_flight: Mutex<HashMap<String, Vec<Waiter>>>,
}

fn too_large(len: u64) -> anyhow::Result<()> {
    if len > MAX_IMAGE_BYTES as u64 {
        return Err(anyhow!("image exceeds {MAX_IMAGE_BYTES} bytes"));
    }
    Ok(())
}

impl Shared {
    fn fetch(&self, url: &str) -> anyhow::Result<Fetched> {
        let client = self.core.as_ref().and_then(|core| core.client());
        match route_image(url, client.is_some()) {
            ImageRoute::Rejected => Err(anyhow!("unsupported image url: {url}")),
            ImageRoute::Authenticated => {
                let client = client.context("signed out")?;
                // The core applies MAX_IMAGE_BYTES while reading.
                let fetch = |url: &str| -> anyhow::Result<Fetched> {
                    let (content_type, body) = client.fetch_image(url)?;
                    Ok(Fetched {
                        content_type,
                        body: body.into(),
                    })
                };
                let Some(id) = attachment_id(url).filter(|_| !url.contains("?jwt=")) else {
                    return fetch(url);
                };
                if let Some(signed) = signed_attachment(&id, Duration::ZERO) {
                    return fetch(&signed);
                }
                // A public repository's attachment redirects to S3; a private one needs the
                // signed URL the detail page is fetching.
                match fetch(url) {
                    Ok(fetched) => Ok(fetched),
                    Err(error) => match signed_attachment(&id, SIGNED_WAIT) {
                        Some(signed) => fetch(&signed),
                        None => Err(error),
                    },
                }
            }
            ImageRoute::Plain => {
                let plain = self
                    .plain
                    .get_or_init(|| {
                        reqwest::blocking::Client::builder()
                            .user_agent(USER_AGENT)
                            .connect_timeout(Duration::from_secs(30))
                            .timeout(Duration::from_secs(60))
                            .build()
                            .map_err(|e| e.to_string())
                    })
                    .as_ref()
                    .map_err(|e| anyhow!("http client: {e}"))?;
                let response = plain.get(url).send()?;
                let status = response.status();
                if !status.is_success() {
                    return Err(anyhow!("image: upstream returned {status}"));
                }
                if let Some(len) = response.content_length() {
                    too_large(len)?;
                }
                let content_type = response
                    .headers()
                    .get(reqwest::header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .to_string();
                let mut body = Vec::new();
                response
                    .take(MAX_IMAGE_BYTES as u64 + 1)
                    .read_to_end(&mut body)?;
                too_large(body.len() as u64)?;
                Ok(Fetched {
                    content_type,
                    body: body.into(),
                })
            }
        }
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Fetches `url` and answers everyone waiting on it.
    fn run(&self, url: String) {
        let result = self.fetch(&url).map_err(|error| format!("{error:#}"));
        match &result {
            Ok(fetched) => self.cache().insert(url.clone(), fetched.clone()),
            Err(error) => report("image", format!("{url}: {error}"), LogLevel::Warn),
        }
        let waiters = self
            .in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&url)
            .unwrap_or_default();
        for waiter in waiters {
            let _ = waiter.send(result.clone());
        }
    }
}

pub struct ImageClient {
    shared: Arc<Shared>,
    jobs: Mutex<Sender<Job>>,
}

impl ImageClient {
    pub fn new(core: Option<Arc<Core>>) -> Self {
        Self::with_cache_bytes(core, CACHE_BYTES)
    }

    fn with_cache_bytes(core: Option<Arc<Core>>, cache_bytes: usize) -> Self {
        let (jobs, receiver) = channel::<Job>();
        let receiver = Arc::new(Mutex::new(receiver));
        for index in 0..WORKERS {
            let receiver = receiver.clone();
            let spawned = std::thread::Builder::new()
                .name(format!("review-deck-images-{index}"))
                .spawn(move || work(&receiver));
            if let Err(error) = spawned {
                report("image", format!("worker thread: {error}"), LogLevel::Error);
            }
        }
        Self {
            shared: Arc::new(Shared {
                core,
                plain: OnceLock::new(),
                cache: Mutex::new(Cache::new(cache_bytes)),
                in_flight: Mutex::new(HashMap::new()),
            }),
            jobs: Mutex::new(jobs),
        }
    }
}

fn work(receiver: &Mutex<Receiver<Job>>) {
    loop {
        let job = receiver.lock().unwrap_or_else(|e| e.into_inner()).recv();
        match job {
            Ok(job) => job(),
            Err(_) => return,
        }
    }
}

fn respond(fetched: Fetched) -> anyhow::Result<Response<AsyncBody>> {
    let mut builder = Response::builder().status(200);
    if !fetched.content_type.is_empty() {
        builder = builder.header("Content-Type", fetched.content_type);
    }
    Ok(builder.body(AsyncBody::from_bytes(fetched.body))?)
}

impl HttpClient for ImageClient {
    fn type_name(&self) -> &'static str {
        "ReviewDeckImageClient"
    }

    fn user_agent(&self) -> Option<&HeaderValue> {
        None
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(
        &self,
        request: Request<AsyncBody>,
    ) -> BoxFuture<'static, anyhow::Result<Response<AsyncBody>>> {
        if request.method() != http_client::Method::GET {
            return futures::future::ready(Err(anyhow!("only GET is supported"))).boxed();
        }
        let url = request.uri().to_string();
        if let Some(hit) = self.shared.cache().get(&url) {
            return futures::future::ready(respond(hit)).boxed();
        }
        let (done, result) = oneshot::channel();
        let first = {
            let mut in_flight = self
                .shared
                .in_flight
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let waiters = in_flight.entry(url.clone()).or_default();
            waiters.push(done);
            waiters.len() == 1
        };
        let mut queued = true;
        if first {
            let shared = self.shared.clone();
            let job: Job = Box::new(move || shared.run(url));
            queued = self
                .jobs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .send(job)
                .is_ok();
        }
        async move {
            if !queued {
                return Err(anyhow!("image workers stopped"));
            }
            let fetched = result.await.context("image request dropped")?;
            respond(fetched.map_err(|e| anyhow!(e))?)
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use review_deck_core::github::Transport;
    use review_deck_core::github::fake::{FakeTransport, response};
    use review_deck_core::storage::Db;

    #[test]
    fn github_hosts_go_through_the_token_only_while_signed_in() {
        for url in [
            "https://avatars.githubusercontent.com/u/1?v=4",
            "https://github.com/user-attachments/assets/x",
            "https://private-user-images.githubusercontent.com/1/a.png",
        ] {
            assert_eq!(route_image(url, true), ImageRoute::Authenticated, "{url}");
            assert_eq!(route_image(url, false), ImageRoute::Plain, "{url}");
        }
        for url in [
            "https://img.shields.io/badge/x",
            "https://evilgithub.com/a.png",
            "https://github.com.evil.io/a.png",
        ] {
            assert_eq!(route_image(url, true), ImageRoute::Plain, "{url}");
        }
        for url in [
            "file:///etc/passwd",
            "data:image/png;base64,AA",
            "not a url",
        ] {
            assert_eq!(route_image(url, true), ImageRoute::Rejected, "{url}");
        }
    }

    fn fetched(len: usize) -> Fetched {
        Fetched {
            content_type: String::new(),
            body: vec![0; len].into(),
        }
    }

    #[test]
    fn the_cache_evicts_least_recently_used_bodies_past_its_byte_cap() {
        let mut cache = Cache::new(10);
        cache.insert("a".into(), fetched(4));
        cache.insert("b".into(), fetched(4));
        assert!(cache.get("a").is_some());
        cache.insert("c".into(), fetched(4));
        assert!(cache.get("b").is_none(), "b was least recently used");
        assert!(cache.get("a").is_some() && cache.get("c").is_some());
        assert_eq!(cache.bytes, 8);
        cache.insert("huge".into(), fetched(11));
        assert!(
            cache.get("huge").is_none(),
            "bodies over the cap are not kept"
        );
        cache.insert("a".into(), fetched(2));
        assert_eq!(cache.bytes, 6, "replacing an entry releases its old size");
    }

    fn signed_in(fake: &FakeTransport) -> Arc<Core> {
        fake.on_graphql(
            "{viewer{",
            r#"{"data":{"viewer":{"login":"me","name":"Me","avatarUrl":""}}}"#,
        );
        let transport = fake.clone();
        let core = Core::open_with(Db::open_in_memory().unwrap(), move |_: &str| {
            Ok(Arc::new(transport.clone()) as Arc<dyn Transport>)
        })
        .unwrap();
        core.auth().login("tok").unwrap();
        Arc::new(core)
    }

    fn body(response: Response<AsyncBody>) -> Vec<u8> {
        let mut body = Vec::new();
        let mut reader = response.into_body();
        futures::executor::block_on(futures::AsyncReadExt::read_to_end(&mut reader, &mut body))
            .unwrap();
        body
    }

    #[test]
    fn authenticated_images_are_fetched_once_then_cached() {
        let fake = FakeTransport::new();
        let url = "https://avatars.githubusercontent.com/u/1";
        let mut image = response(200, "PNG");
        image.headers = vec![("Content-Type".into(), "image/png".into())];
        fake.on_get(url, image);
        let client = ImageClient::new(Some(signed_in(&fake)));

        // Two requests started together share one fetch.
        let first = client.get(url, ().into(), true);
        let second = client.get(url, ().into(), true);
        let (first, second) = futures::executor::block_on(futures::future::join(first, second));
        for response in [first.unwrap(), second.unwrap()] {
            assert_eq!(response.headers()["content-type"], "image/png");
            assert_eq!(body(response), b"PNG");
        }
        let again = futures::executor::block_on(client.get(url, ().into(), true)).unwrap();
        assert_eq!(body(again), b"PNG");
        assert_eq!(fake.get_calls().len(), 1);

        let rejected = futures::executor::block_on(client.get("file:///x", ().into(), true));
        assert!(rejected.is_err());
    }

    fn page() -> review_deck_core::github::HttpResponse {
        let mut page = response(200, "<!DOCTYPE html>");
        page.headers = vec![("Content-Type".into(), "text/html; charset=utf-8".into())];
        page
    }

    fn png() -> review_deck_core::github::HttpResponse {
        let mut image = response(200, "PNG");
        image.headers = vec![("Content-Type".into(), "image/png".into())];
        image
    }

    #[test]
    fn a_private_attachment_loads_through_its_signed_url() {
        let fake = FakeTransport::new();
        let id = "11111111-2222-4333-8444-555555555555";
        let asset = format!("https://github.com/user-attachments/assets/{id}");
        let signed_url =
            format!("https://private-user-images.githubusercontent.com/1/2-{id}.png?jwt=t");
        fake.on_get("user-attachments", page());
        fake.on_get("private-user-images", png());
        let client = ImageClient::new(Some(signed_in(&fake)));

        // Refused by github.com, then served once the page registers the signed URL.
        let register = {
            let signed_url = signed_url.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(50));
                register_attachments([(id.to_string(), signed_url)]);
            })
        };
        let response = futures::executor::block_on(client.get(&asset, ().into(), true)).unwrap();
        register.join().unwrap();
        assert_eq!(body(response), b"PNG");
        assert!(has_signed_attachment(id));
        let urls: Vec<String> = fake.get_calls().into_iter().map(|(u, _)| u).collect();
        assert_eq!(urls, [asset.clone(), signed_url.clone()]);

        // Cached under the Markdown's URL: no second fetch once the signature expires.
        futures::executor::block_on(client.get(&asset, ().into(), true)).unwrap();
        assert_eq!(fake.get_calls().len(), 2);
    }

    #[test]
    fn a_known_signed_url_is_used_directly() {
        let fake = FakeTransport::new();
        let id = "66666666-2222-4333-8444-555555555555";
        let asset = format!("https://github.com/user-attachments/assets/{id}");
        let signed_url =
            format!("https://private-user-images.githubusercontent.com/1/2-{id}.png?jwt=t");
        register_attachments([(id.to_string(), signed_url.clone())]);
        fake.on_get("private-user-images", png());
        let client = ImageClient::new(Some(signed_in(&fake)));
        let response = futures::executor::block_on(client.get(&asset, ().into(), true)).unwrap();
        assert_eq!(body(response), b"PNG");
        let urls: Vec<String> = fake.get_calls().into_iter().map(|(u, _)| u).collect();
        assert_eq!(urls, [signed_url]);
    }

    #[test]
    fn oversized_images_are_refused() {
        let fake = FakeTransport::new();
        let url = "https://avatars.githubusercontent.com/u/2";
        let mut image = response(200, "");
        image.body = vec![0; MAX_IMAGE_BYTES + 1];
        fake.on_get(url, image);
        let client = ImageClient::new(Some(signed_in(&fake)));
        let result = futures::executor::block_on(client.get(url, ().into(), true));
        let Err(error) = result else {
            panic!("oversized image was accepted")
        };
        assert!(error.to_string().contains("exceeds"), "{error:#}");
    }
}
