//! Cursor pagination state for a PR list: a port of `frontend/src/stores/prStore.ts`'s
//! `PaginationState` helpers (navigation, page cache and the auto-fill append).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::github::models::{PageInfo, PrPage, PullRequest};

/// How long a cached page stays valid (`PAGE_CACHE_TTL_MS`).
pub const PAGE_CACHE_TTL: Duration = Duration::from_secs(2 * 60);

/// The default page size (`DEFAULT_PAGE_SIZE`).
pub const DEFAULT_PAGE_SIZE: i64 = 25;

/// Page sizes offered in the table footer (`PAGE_SIZE_OPTIONS`).
pub const PAGE_SIZE_OPTIONS: [i64; 4] = [10, 25, 35, 50];

/// Which page to move to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageDirection {
    First,
    Next,
    Prev,
}

/// A previously fetched page.
#[derive(Debug, Clone, PartialEq)]
pub struct CachedPage {
    pub items: Vec<PullRequest>,
    pub page_info: PageInfo,
    pub fetched_at: Instant,
}

/// Where a navigation goes: fetch `cursor`, then show page `new_page` with `new_stack`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Navigation {
    pub cursor: String,
    pub new_page: usize,
    pub new_stack: Vec<String>,
}

/// One list's pagination (`PaginationState`).
#[derive(Debug, Clone, PartialEq)]
pub struct PaginationState {
    /// Items currently displayed.
    pub items: Vec<PullRequest>,
    /// 1-based page number.
    pub current_page: usize,
    pub page_size: i64,
    pub has_next_page: bool,
    pub end_cursor: String,
    pub total_count: i64,
    /// Cursors used to reach each page: `[""]` for page 1; its length is `current_page`.
    pub cursor_stack: Vec<String>,
    pub page_cache: BTreeMap<usize, CachedPage>,
}

impl Default for PaginationState {
    fn default() -> Self {
        Self::new(DEFAULT_PAGE_SIZE)
    }
}

impl PaginationState {
    /// An empty first page (`emptyPagination`).
    pub fn new(page_size: i64) -> Self {
        Self {
            items: Vec::new(),
            current_page: 1,
            page_size,
            has_next_page: false,
            end_cursor: String::new(),
            total_count: 0,
            cursor_stack: vec![String::new()],
            page_cache: BTreeMap::new(),
        }
    }

    /// The cursor and stack for a move, or `None` when there is nowhere to go
    /// (`resolveNavigation`).
    pub fn resolve_navigation(&self, direction: PageDirection) -> Option<Navigation> {
        match direction {
            PageDirection::First => Some(Navigation {
                cursor: String::new(),
                new_page: 1,
                new_stack: vec![String::new()],
            }),
            PageDirection::Next => {
                if !self.has_next_page {
                    return None;
                }
                let mut new_stack = self.cursor_stack.clone();
                new_stack.push(self.end_cursor.clone());
                Some(Navigation {
                    cursor: self.end_cursor.clone(),
                    new_page: self.current_page + 1,
                    new_stack,
                })
            }
            PageDirection::Prev => {
                if self.current_page <= 1 {
                    return None;
                }
                let mut new_stack = self.cursor_stack.clone();
                new_stack.pop();
                let cursor = new_stack.last().cloned().unwrap_or_default();
                Some(Navigation {
                    cursor,
                    new_page: self.current_page - 1,
                    new_stack,
                })
            }
        }
    }

    /// Show a fetched page and cache it (`applyPageResult`).
    pub fn apply_page(&mut self, page: PrPage, nav: &Navigation) {
        self.apply_page_at(page, nav, Instant::now());
    }

    fn apply_page_at(&mut self, page: PrPage, nav: &Navigation, now: Instant) {
        self.set_page_info(&page.page_info);
        self.current_page = nav.new_page;
        self.cursor_stack = nav.new_stack.clone();
        self.page_cache.insert(
            nav.new_page,
            CachedPage {
                items: page.pull_requests.clone(),
                page_info: page.page_info,
                fetched_at: now,
            },
        );
        self.items = page.pull_requests;
    }

    /// Replace everything with a fresh first page (a refresh: the page cache is dropped).
    pub fn reset_with_first_page(&mut self, page: PrPage) {
        self.page_cache.clear();
        let nav = Navigation {
            cursor: String::new(),
            new_page: 1,
            new_stack: vec![String::new()],
        };
        self.apply_page(page, &nav);
    }

    /// A cached page that has not expired (`getCachedPage`).
    pub fn cached_page(&self, page: usize) -> Option<&CachedPage> {
        self.cached_page_at(page, Instant::now())
    }

    fn cached_page_at(&self, page: usize, now: Instant) -> Option<&CachedPage> {
        self.page_cache
            .get(&page)
            .filter(|c| now.saturating_duration_since(c.fetched_at) <= PAGE_CACHE_TTL)
    }

    /// Move to a page using the cache when it is fresh (`applyCachedPage`). Returns the
    /// navigation to fetch when the page must come from the server, or `None` when it was
    /// served from the cache or there is nowhere to go.
    pub fn navigate(&mut self, direction: PageDirection) -> Option<Navigation> {
        let nav = self.resolve_navigation(direction)?;
        if let Some(cached) = self.cached_page(nav.new_page).cloned() {
            self.items = cached.items;
            self.current_page = nav.new_page;
            self.cursor_stack = nav.new_stack;
            self.set_page_info(&cached.page_info);
            return None;
        }
        Some(nav)
    }

    /// The cursor for the auto-fill fetch, or `None` without a next page. Fake poller
    /// cursors (`poller-…`) restart from the beginning.
    pub fn append_cursor(&self) -> Option<String> {
        if !self.has_next_page {
            return None;
        }
        if self.end_cursor.starts_with("poller-") {
            Some(String::new())
        } else {
            Some(self.end_cursor.clone())
        }
    }

    /// Append the next server page to the current one, skipping PRs already shown, and
    /// update the current page's cache entry (`appendNextPage`).
    pub fn append_page(&mut self, page: PrPage) {
        for pr in page.pull_requests {
            if !self.items.iter().any(|e| e.node_id == pr.node_id) {
                self.items.push(pr);
            }
        }
        self.set_page_info(&page.page_info);
        self.page_cache.insert(
            self.current_page,
            CachedPage {
                items: self.items.clone(),
                page_info: page.page_info,
                fetched_at: Instant::now(),
            },
        );
    }

    /// Every item across cached pages in page order, or the current items when nothing is
    /// cached (`getAllItems`).
    pub fn all_items(&self) -> Vec<PullRequest> {
        if self.page_cache.is_empty() {
            return self.items.clone();
        }
        self.page_cache
            .values()
            .flat_map(|p| p.items.iter().cloned())
            .collect()
    }

    /// Total pages for the footer: `ceil(total / page_size)`, at least 1.
    pub fn total_pages(&self) -> i64 {
        if self.total_count > 0 && self.page_size > 0 {
            (self.total_count + self.page_size - 1) / self.page_size
        } else {
            1
        }
    }

    fn set_page_info(&mut self, info: &PageInfo) {
        self.has_next_page = info.has_next_page;
        self.end_cursor = info.end_cursor.clone();
        self.total_count = info.total_count;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(ids: &[&str], next: Option<&str>, total: i64) -> PrPage {
        PrPage {
            pull_requests: ids
                .iter()
                .map(|id| PullRequest {
                    node_id: id.to_string(),
                    ..Default::default()
                })
                .collect(),
            page_info: PageInfo {
                has_next_page: next.is_some(),
                end_cursor: next.unwrap_or_default().to_string(),
                total_count: total,
            },
        }
    }

    fn ids(state: &PaginationState) -> Vec<String> {
        state.items.iter().map(|p| p.node_id.clone()).collect()
    }

    #[test]
    fn navigation_tracks_cursor_stack() {
        let mut state = PaginationState::new(2);
        assert_eq!(state.resolve_navigation(PageDirection::Next), None);
        assert_eq!(state.resolve_navigation(PageDirection::Prev), None);
        state.reset_with_first_page(page(&["a", "b"], Some("c1"), 5));
        assert_eq!(state.total_pages(), 3);

        let nav = state.navigate(PageDirection::Next).unwrap();
        assert_eq!(nav.cursor, "c1");
        assert_eq!(nav.new_stack, ["", "c1"]);
        state.apply_page(page(&["c", "d"], Some("c2"), 5), &nav);
        assert_eq!(
            (state.current_page, ids(&state)),
            (2, vec!["c".into(), "d".into()])
        );

        // Going back is served from the page cache.
        assert_eq!(state.navigate(PageDirection::Prev), None);
        assert_eq!(state.current_page, 1);
        assert_eq!(ids(&state), ["a", "b"]);
        assert_eq!(state.end_cursor, "c1");
        assert_eq!(state.all_items().len(), 4);

        let first = state.resolve_navigation(PageDirection::First).unwrap();
        assert_eq!((first.cursor.as_str(), first.new_page), ("", 1));
    }

    #[test]
    fn expired_cache_pages_are_refetched() {
        let mut state = PaginationState::new(2);
        state.reset_with_first_page(page(&["a"], Some("c1"), 2));
        let later = Instant::now() + PAGE_CACHE_TTL + Duration::from_secs(1);
        assert!(state.cached_page_at(1, later).is_none());
        assert!(state.cached_page(1).is_some());
    }

    #[test]
    fn append_page_dedupes_and_updates_cache() {
        let mut state = PaginationState::new(3);
        state.reset_with_first_page(page(&["a", "b"], Some("c1"), 6));
        assert_eq!(state.append_cursor().as_deref(), Some("c1"));
        state.append_page(page(&["b", "c"], None, 6));
        assert_eq!(ids(&state), ["a", "b", "c"]);
        assert!(!state.has_next_page);
        assert_eq!(state.page_cache[&1].items.len(), 3);
        assert_eq!(state.append_cursor(), None);

        state.has_next_page = true;
        state.end_cursor = "poller-1".into();
        assert_eq!(state.append_cursor().as_deref(), Some(""));
    }
}
