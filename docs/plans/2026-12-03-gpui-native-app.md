# Native GPUI Review Deck Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to implement this plan task-by-task.

**Goal:** Replace the Wails/React app with a native Rust GPUI app backed by a Rust core crate, at feature parity, with a CodeRabbit-style PR detail view.

**Architecture:** A Cargo workspace at the repo root. `core/` (`review-deck-core`) is a blocking Rust library ported from `internal/` that uses the existing SQLite file. `native/` (`review-deck-native`, binary `review-deck`) is a GPUI 0.2.2 app that calls core on GPUI background tasks and reuses Peeker's theme, fonts, icons, syntax and diff rendering. Design: `docs/plans/2026-12-03-gpui-native-app-design.md`.

**Tech Stack:** Rust 1.98.1, GPUI 0.2.2, gpui-component 0.5.1, reqwest (blocking, rustls), rusqlite (bundled), serde/serde_json, chrono, syntect 5.3, pulldown-cmark, objc2 (notifications).

---

## Conventions for every task

- Toolchain: `export PATH="$HOME/.rustup/toolchains/1.98.1-aarch64-apple-darwin/bin:$PATH"` before any `cargo` command; `cargo` is not otherwise on PATH.
- The Go and TypeScript sources are the specification. Each task names the files to port; read them in full before writing Rust. Keep JSON field names identical to the Go `json:"..."` tags, because the SQLite cache stores that JSON and the Wails build must keep reading it until removal.
- Peeker reference: `~/source/scripts/fun/peeker/native` (read-only). Copy files from it rather than re-deriving them, and keep its licence files with copied assets.
- Parity source of truth: the routes live in `frontend/src/App.tsx`: `/my-prs`, `/review-requests` (includes reviewed-by-me), `/flagged`, `/global-settings`, `/pr/:nodeId` and `/onboarding`. `DashboardPage.tsx`, `SettingsPage.tsx` and `ReviewedByMePage.tsx` are unrouted and out of scope. Where `readme.md` disagrees with the code, the code wins.
- TDD for core: write the failing test, watch it fail, implement, watch it pass.
- No network in tests. GitHub access goes through the `Transport` trait (Task 3) so tests use a fake.
- Do not commit. The controller reviews each task and commits it with GitButler on `feat/gpui-native-app`.
- Finish each task with `cargo build --workspace`, `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings` all green.

---

### Task 1: Workspace scaffold

**Files:**
- Create: `Cargo.toml` (workspace: members `core`, `native`; `resolver = "2"`; copy `[profile.dev.package]` opt-level 3 entries from Peeker's root `Cargo.toml`)
- Create: `core/Cargo.toml`, `core/src/lib.rs`
- Create: `native/Cargo.toml` (deps pinned like Peeker's `native/Cargo.toml`: `gpui = { version = "=0.2.2", features = ["runtime_shaders"] }`, `gpui-component = { version = "=0.5.1", default-features = false }`, `gpui-component-assets = "=0.5.1"`), `native/src/main.rs` (opens an empty 1440×900 window titled "Review Deck"), `native/clippy.toml` (copy Peeker's)
- Create: `.tool-versions` (`rust 1.98.1`)
- Modify: `.gitignore` (add `/target`)

**Steps:**
1. Write the files. Copy Peeker's `Cargo.lock` as a starting point so GPUI resolves to the same versions, then run `cargo generate-lockfile --offline` or `cargo build`.
2. Run `cargo build --workspace`. Expected: success.
3. Run `cargo run -p review-deck-native` briefly. Expected: a window opens (close it manually or with `timeout 5`).

### Task 2: Core storage (config, DB, migrations, accessors)

**Port:** `internal/config/config.go`, `internal/storage/*.go` (all files).

**Files:**
- Create: `core/src/config.rs`: `data_dir()` returns the same path as Go (`dirs::config_dir()/reviewdeck`, else `~/.reviewdeck`).
- Create: `core/src/storage/mod.rs` (`Db { conn: Mutex<rusqlite::Connection> }`, `open`, `migrate`), `migrations.rs` (the same SQL statements in the same order; reads and writes the same `schema_version` table), and one module per Go file: `settings.rs`, `repos.rs`, `pullrequests.rs`, `reviews.rs`, `labels.rs`, `teams.rs`, `priorities.rs`, `org_members.rs`, `excluded_repos.rs`, `metrics.rs`, `ai_reviews.rs`, `code_tours.rs`, `ai_summaries.rs`.
- Model types from `internal/github/models.go` live in `core/src/github/models.rs`; create that file in this task, because storage depends on it.

**Tests (`core/src/storage/*` `#[cfg(test)]`, temp DB via `tempfile`):**
- `migrate_fresh_db_reaches_latest_version`
- `migrate_is_idempotent`
- `migrate_accepts_existing_go_db`: copy `~/Library/Application Support/reviewdeck/reviewdeck.db` to a temp dir when present (skip otherwise), migrate it, and read settings and tracked orgs.
- A round-trip test for each accessor file (settings, tracked orgs, teams enable/disable, priorities order, excluded repos, labels upsert/get, org member search, AI review/summary/tour save/get/delete/expiry with the Go TTLs, PR upsert/get/prune, metrics insert/query/prune).
- `models_json_matches_go_tags`: serialize a `PullRequest` and assert the key names.

### Task 3: GitHub client and transport

**Port:** `internal/github/client.go`, `ratelimit.go`, `files.go`, `auth.go`.

**Files:**
- Create: `core/src/github/mod.rs` with `trait Transport: Send + Sync { fn graphql(&self, query: &str, variables: serde_json::Value) -> Result<serde_json::Value>; fn rest_get(&self, path: &str, accept: Option<&str>) -> Result<(u16, Vec<u8>)>; fn get_url(&self, url: &str) -> Result<(u16, String, Vec<u8>)>; }`, `HttpTransport` (reqwest blocking, bearer token, `https://api.github.com`), `Client { transport: Arc<dyn Transport>, log: Option<LogFn> }`
- Create: `core/src/github/error.rs`: `GithubError` with `Auth`, `RateLimited { reset_at }`, `Transient`, `GraphQl(Vec<String>)` and `Other` variants; `is_transient` ports `isTransientError`.
- Create: `core/src/github/rest.rs` (`get_pr_files`, `get_file_content`, `compare_commits`), `core/src/github/viewer.rs` (`get_viewer`, `repo_exists`, `search_org_members`, `list_org_members`, `get_viewer_teams`, `get_rate_limit`).
- Create: `core/src/github/fake.rs` (`#[cfg(any(test, feature = "fake"))]`): `FakeTransport` that matches the query text and returns canned JSON, and records the calls it receives.

**Tests:** port the `TestIsTransientError` cases; decode a recorded REST files response, including the `patch` field; test pagination in `list_org_members`.

### Task 4: GraphQL queries

**Port:** `internal/github/queries.go` and `queries_test.go`.

**Files:**
- Create: `core/src/github/queries.rs`. Hand-write GraphQL documents that match the `prFields`, `prFieldsLight`, `checkRunsQuery`, `prCommentsQuery`, `singlePRQuery`, `singlePRByNodeIDQuery`, `prCommitsQuery` and labels struct shapes exactly. shurcooL derives field names from Go fields in lowerCamelCase and reads `graphql:"..."` tags, so carry over every alias and argument. Port `convertPRFields`, `convertPRFieldsLight`, `parseRepoFromURL`, `buildQuery`, `buildRepoScope`, `truncateQuery`, the search retry behaviour, and every public `Get*` function, including the `Page`, `ForRepo` and `MultiRepo` variants.

**Tests:** port `TestReviewRequestSearchRetry` and `TestGetReviewRequestsMultiRepoPage` onto `FakeTransport`; add `build_query_filters_bots_and_excluded_repos` and `convert_pr_fields_maps_review_decision_checks_and_size`, using a fixture JSON file under `core/tests/fixtures/`.

### Task 5: GraphQL mutations

**Port:** `internal/github/mutations.go`.

**Files:** Create `core/src/github/mutations.rs` with every function, including `DraftThread` and `SubmitBatchReview`.

**Tests:** for each mutation, assert the variables `FakeTransport` received (input object shape), and that GraphQL errors surface as `GithubError::GraphQl`.

### Task 6: Services

**Port:** `internal/services/auth.go`, `settings.go`, `settings_helpers.go`, `repo.go`, `pullrequest.go`. Also move the flag-rule logic from `frontend/src/stores/flagStore.ts` and the PR-size and filter helpers from `frontend/src/lib/prSizes.ts` and the stores into Rust. Read `frontend/src/stores/settingsStore.ts` and `prStore.ts` to find any business logic, such as hidden PRs, review templates and filtered users, that lives in the frontend.

**Files:**
- Create: `core/src/services/mod.rs` with a `Core` struct that owns `Db`, `RwLock<Option<Client>>`, and the services. `Core::open_default()` uses `config::data_dir()`.
- Create: `auth.rs`, `settings.rs` (typed getters for every key in the settings-key list below, with the Go/TS defaults), `repos.rs`, `pull_requests.rs`, `flags.rs`, `filters.rs`, `metrics.rs`.
- Settings keys: `github_token`, `viewer_login`, `viewer_name`, `viewer_avatar`, `theme`, `filter_bots`, `hide_draft_prs`, `hide_stacked_prs`, `hide_copilot_reviews`, `hidden_prs`, `filtered_review_users`, `filtered_comment_users`, `review_max_age_days`, `reviews_just_me`, `review_templates`, `pr_size_thresholds`, `pr_page_size`, `pr_refresh_interval_seconds`, `cache_ttl_minutes`, `poll_interval_minutes`, `poller_enabled`, `my_prs_active_tab`, `source_base_path`, `ai_review_prompt`, `ai_description_prompt`, `ai_title_prompt`, `ai_review_timeout_minutes`, `flag_rules`. Run `grep -rhoE "(GetSetting|SetSetting)\(['\"][a-z_]+" frontend/src internal` to confirm the list is complete.

**Tests:** login stores the token and viewer and logout clears them (fake transport); the review-age window, bot filter and excluded repos reach the query string; flag rules match keyword/size cases ported from `flagStore.ts`; the hidden-PR and filtered-user filters; paging refills when filters drop rows (if that logic exists in `prStore.ts`, move it to Rust).

### Task 7: Git utilities and AI tasks

**Port:** `internal/gitutil/*.go`, `internal/services/workspace.go`.

**Files:**
- Create: `core/src/gitutil.rs` (remote parsing, checkout via `gh pr checkout`, current branch, uncommitted check, tool detection, and a terminal launcher that prefers iTerm2 and falls back to Terminal.app).
- Create: `core/src/ai/mod.rs` (`TaskHandle` with cancel, timeout from `ai_review_timeout_minutes`, `codex exec` with the same model, reasoning effort and instructions as the Go constants), `review.rs`, `summary.rs`, `description.rs`, `title.rs` (ticket-prefix logic), `tour.rs` (append/update the PR description and comment ID tracking markers).
- Structured review: `review.rs` writes a JSON Schema to a temp file and passes `--output-schema <file>`. Schema: `{summary: string, cohorts: [{name, files: [string], summary}], findings: [{severity: "issue"|"refactor"|"nitpick", path, start_line, end_line, title, body, suggestion: string|null}]}`. Store the JSON in `ai_reviews.review`. `AiReview::parse(&str)` returns `Structured(..)` or `Markdown(String)` for legacy rows and invalid output. Merge the review prompt so it asks for this shape; keep the user's custom prompt as an extra instruction.
- Shell PATH: port `ensurePATH` from `main.go` to `core/src/env.rs`; native calls it at startup.

**Tests:** `parse_remote_url` cases (ssh, https, `.git` suffix); title ticket prefix from branch names; `AiReview::parse` for structured, legacy markdown and malformed input; command construction (args vector) for codex review without running it.

### Task 8: Poller and notifications

**Port:** `internal/services/poller.go`, `notification_darwin.go/.m`, the poll-related parts of `app.go`.

**Files:**
- Create: `core/src/services/poller.rs`: a thread that ticks at the interval, diffs results against the previous snapshot as Go does, and sends `PollEvent`s on a `std::sync::mpsc::Sender`. `set_interval`, `stop`.
- Create: `native/src/notify.rs` (later, in Task 15) for `UNUserNotificationCenter` via `objc2-user-notifications`. In this task, only define the event types in core.

**Tests:** change detection on synthetic before/after snapshots (new review request, approval, CI change, merged).

### Task 9: Native foundation (theme, fonts, assets, app state, shell)

**Copy from Peeker** (adapt names; keep licences): `assets/fonts/*`, `assets/file-icons/*`, `src/nord.rs`, `src/ayu.rs`, `src/light.rs`, the `Palette` and `apply_theme` code from `native_app.rs` (lines ~247–460), `src/activity.rs`, `src/file_icons.rs`, `src/syntax.rs`, `src/ui.rs`, `src/persistence.rs`, and the font registration and `initialize_ui` from `native_app.rs` and `main.rs`.

**Files:**
- `native/src/main.rs`: call `env::ensure_path()`, open `Core`, launch the window.
- `native/src/state.rs`: `AppState` entity holding `Arc<Core>`, the viewer, route, per-list caches with timestamps, toasts, and a generation counter per request. Add a `spawn_core` helper that runs a closure on `cx.background_spawn` and applies the result only if its generation is still current.
- `native/src/app.rs`: `Root` view with the sidebar (My PRs, Reviews, Flagged with badge counts, Settings, viewer avatar) and a content area routed by `Route` enum (`Onboarding`, `MyPrs`, `Reviews`, `Flagged`, `Settings`, `Detail(node_id)`), plus a back stack for Backspace.
- `native/src/ui/toast.rs`, `native/src/ui/markdown.rs` (pulldown-cmark to GPUI elements: headings, paragraphs, lists, code blocks with syntect, links that open in a browser, tables, images fetched through `Core` and cached).
- Theme preference: `theme` setting (System/Light/Dark mapped to Light and Nord; add Ayu).

**Tests:** GPUI `test-support`: routing and back stack; theme preference persistence.

### Task 10: Onboarding and settings

**Port:** `frontend/src/pages/OnboardingPage.tsx`, `GlobalSettingsPage.tsx`, `stores/authStore.ts`, `stores/settingsStore.ts`.

**Files:** `native/src/views/onboarding.rs`, `native/src/views/settings.rs` (every section and control from `GlobalSettingsPage.tsx`, using gpui-component inputs, switches, number fields and selects).

**Tests:** onboarding submits the token through `Core` (fake) and routes to Reviews; each settings control writes its key.

### Task 11: PR list views

**Port:** `frontend/src/components/pr/PRTable.tsx`, `pages/MyPRsPage.tsx`, `ReviewRequestsPage.tsx`, `FlaggedPRsPage.tsx`, `lib/clipboard.ts`, `lib/prSizes.ts`, the badge components, `hooks/useVimNavigation.ts` and `stores/vimStore.ts` (list keys).

**Files:** `native/src/views/table.rs` (virtualized rows, columns, sort, search box, pagination, selection, visual mode, picks), `native/src/views/my_prs.rs`, `reviews.rs`, `flagged.rs`, `native/src/ui/badges.rs`, `native/src/clipboard.rs`.

**Keys:** j/k, Enter/l, o (opens selected PRs), gg/G, n/N, /, R, v, Space, c, t, s, f, x, 1/2 tabs, Shift+J/K scroll, plus each page's other keys in `useVimNavigation.ts`.

**Tests:** filter toggles; visual-select range; clipboard formatting (port the `clipboard.ts` cases: no grouping, by repo, by size).

### Task 12: Command palette and shortcut overlay

**Port:** `components/layout/CommandPalette.tsx`, `ShortcutHintBar.tsx`.

**Files:** `native/src/palette.rs` (fuzzy match, sections, PR search across loaded lists, theme submenu, page-specific commands registered by the active view), `native/src/views/shortcuts.rs`.

**Tests:** fuzzy ranking; commands available per route.

### Task 13: PR detail — header, right rail and actions

**Port:** `pages/PRDetailPage.tsx` (header, polling refresh at `pr_refresh_interval_seconds`, keys), `detail/ReviewersSidebar.tsx`, `SidebarSection.tsx`, `ChecksTab.tsx`, `Detail*Button.tsx`, `MergeButton.tsx`, `ReviewerAssign.tsx`, `LabelAssign.tsx`.

**Files:** `native/src/detail/mod.rs` (the `PrDetail` entity and three-column layout: queue sidebar from the app shell, centre column, right rail), `native/src/detail/header.rs`, `native/src/detail/rail.rs` (reviewers, checks, labels, flags, commits list, actions), `native/src/detail/assign.rs` (reviewer and label pickers with org-member search).

**Keys:** A, d, m, a, b, h/l (sections), and the open-in-GitHub, checkout and terminal commands.

**Tests:** action buttons disable while a mutation runs and re-enable on error; merge method selection.

### Task 14: PR detail — files, diff and review threads

**Port:** `components/pr/DiffView.tsx`, `lib/diffUtils.ts`, `InlineComment.tsx`, `detail/CommentsTab.tsx` (threads), `PendingReviewBar.tsx`, `ActivityTimeline.tsx`. **Reuse Peeker:** the diff pane entity, virtualized rows, file tree with ticks and folder collapse, file header styling, unified/split view, wrap, syntax and word highlights, search (`search.rs`). Strip what depends on Peeker's local-git model; build `native/src/detail/diff_model.rs` from GitHub `PRFile.patch` instead (parse unified hunks), with context expansion through `GetFileContent`.

**Files:** `native/src/detail/diff_model.rs`, `diff_pane.rs`, `file_tree.rs`, `threads.rs` (render GitHub review threads inline at `path` and `line`; reply, resolve and unresolve with r/u), `composer.rs` (click or drag lines to draft a comment; drafts go into the pending review), `pending_review.rs` (bar with count, body and event; submit via `SubmitBatchReview`), `conversation.rs` (timeline and general comments below the diff).

**Viewed state:** "Viewed" ticks per file are stored locally per PR head SHA (new table via a new migration, or a JSON settings key) and collapse the file, as Peeker does.

**Tests:** patch parsing (hunk headers, no-newline marker, renames, binary); thread anchoring to lines, including outdated threads, which fall back to the file header; draft to pending review to batch payload.

### Task 15: Walkthrough, AI findings and AI panels

**Port:** `detail/AIReviewPanel.tsx`, `CodeTourPanel.tsx`, `CodeTourSidebar.tsx`, the AI title/description parts of `PRDetailPage.tsx`.

**Files:** `native/src/detail/walkthrough.rs` (collapsible header; AI summary; cohort table whose file links scroll the diff; PR description markdown; "Generate walkthrough" runs the structured review), `native/src/detail/findings.rs` (inline cards at `path` and `start_line..end_line` with a severity chip, title, body and suggestion diff. Actions: "Add to review", which turns the finding into a pending draft comment with a suggestion block; "Copy prompt for AI agent"; "Dismiss", stored locally. Legacy markdown reviews render as one markdown block in the walkthrough), `native/src/detail/ai_panels.rs` (title and description with Regenerate, Discard and Apply navigable by j/k and Enter; code tour panel and sidebar; cancel running tasks), `native/src/notify.rs` (macOS notifications for poll events), and poller wiring in `AppState`.

**Keys:** E (review/walkthrough), D, H, plus a code tour command in the palette.

**Tests:** finding anchoring and fallback when a line is not in the diff; "Add to review" produces the expected draft body.

### Task 16: Parity pass, Wails removal, docs

**Steps:**
1. Build `docs/plans/parity-checklist.md`: every Wails-bound method used by the frontend (`grep -rhoE "(AuthService|PullRequestService|SettingsService|RepoService|WorkspaceService|App)\.[A-Za-z]+" frontend/src | sort -u`) and every key in `useVimNavigation.ts` and the page components, each mapped to its native implementation. Fix any gaps.
2. Delete `main.go`, `app.go`, `notification_darwin.*`, `internal/`, `frontend/`, `wails.json`, `go.mod`, `go.sum`, `build/` (keep the app icon in `native/assets`), the committed `review-deck` binary and the Wails Makefile targets. Replace the Makefile with `build`, `run`, `test`, `lint` and `bundle` (a `.app` bundle with Info.plist and an ad-hoc codesign, needed for notifications).
3. Rewrite `readme.md` for the native app: features, keys, build, architecture.
4. Final: `cargo build --workspace --release`, `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, then launch and smoke test against the real account.
