# Native GPUI Review Deck — Design

Date: 2026-12-03

## Goal

Replace the Wails (Go + React) app with a native Rust application rendered by
[GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui), following
the approach used in `~/source/scripts/fun/peeker/native`. The PR detail view
adopts a CodeRabbit-style layout: walkthrough, file tree and diff with inline
severity-tagged AI findings, and a right rail for reviewers, checks and actions.

Scope is full feature parity with the current app. The Go, Wails and React code
is removed only after the native app reaches parity.

## Decisions

| Question | Decision |
|---|---|
| Backend | Rewrite `internal/` in Rust as a library crate the GPUI app links directly. No IPC. |
| Scope | Full parity in one go. |
| PR detail layout | Walkthrough + review (CodeRabbit). |
| Persistence | Same SQLite file and schema; continue the existing migration sequence. |
| Concurrency | Blocking core (`reqwest::blocking`, rusqlite behind a mutex) called from GPUI background tasks. No tokio. |
| AI review format | Structured JSON via `codex exec --output-schema`; legacy markdown reviews still render. |

## Architecture

```
review-deck/
├── Cargo.toml        # workspace; dev-profile opt-level 3 for gpui, taffy, syntect
├── core/             # crate review-deck-core (no UI)
│   └── src/
│       ├── config.rs     # data dir (matches Go config.DataDir)
│       ├── github/       # GraphQL + REST client, models, queries, mutations
│       ├── storage/      # rusqlite DB, migrations 1..N, typed accessors
│       ├── services/     # auth, pull requests, settings, repos, flags, metrics, poller
│       ├── ai/           # codex + gh subprocess tasks
│       └── gitutil/      # remote parsing, checkout, terminal
└── native/           # crate review-deck-native, binary `review-deck`
    ├── assets/       # Inter, JetBrains Mono, file icons (from peeker)
    └── src/
        ├── main.rs, app.rs       # window, root entity, routing, key bindings
        ├── theme/                # Nord, Ayu, Light, System (from peeker)
        ├── views/                # onboarding, dashboard, lists, detail, settings
        ├── detail/               # walkthrough, file tree, diff pane, rail, threads
        ├── palette.rs            # Cmd+K command palette
        └── ui/                   # buttons, badges, table, markdown, activity ring
```

The core crate's public API mirrors the Wails-bound methods in
`internal/services/*.go` (about 120 methods), so each React call site maps to
one Rust function. Models in `internal/github/models.go` become `serde` structs
with the same JSON field names; the SQLite cache stores the same JSON.

### Reuse from Peeker

Copy and adapt, without sharing a crate: theme palettes and derivation, bundled
fonts, file icons, syntect highlighting, the virtualized diff pane and its
separate render entity, the file tree with review ticks, the activity ring, and
the Clippy rule that bans repeating animations. GPUI 0.2.2 and GPUI Component
0.5.1 are pinned to the same versions as Peeker.

## UI

### Shell

- Left sidebar: queue sections (Dashboard, Review Requests, My PRs, Reviewed By
  Me, Flagged) with counts, then the selected section's PR list. Settings at
  the bottom.
- Command palette (Cmd+K) with the same commands, PR search and theme picker as
  today. `?` shows the shortcut overlay for the current view.
- Vim-style keys as listed in `readme.md`, bound through GPUI actions and key
  contexts per view.

### List views

Dashboard stat cards and PR tables with sort, search, server-side pagination,
size badges, flags, draft/stacked/approved filters, hide (`x`), visual select
(`v`), pick (`Space`), copy (`c`), open selected (`o`). Behaviour follows
`frontend/src/components/pr/PRTable.tsx` and the page components.

### PR detail (CodeRabbit layout)

```
┌──────────┬───────────────────────────────────┬────────────┐
│ Queue    │ #123 Title · repo · author · age  │ Reviewers  │
│ sections │ ── Walkthrough ─────────────────  │ Checks     │
│          │ Summary; cohort table (name,      │ Labels     │
│ PR list  │ files, summary); description      │ Flags      │
│          │ ── Files ──┬── Diff ────────────  │ Commits    │
│          │ tree, ✓    │ unified/split diff,   │ Approve    │
│          │ per file   │ inline threads and    │ Req. chgs  │
│          │            │ AI finding cards      │ Merge      │
└──────────┴────────────┴───────────────────────┴────────────┘
```

- Header: title, number, repo, author, branch, state, size, last refreshed.
- Walkthrough collapses to its header. It shows the AI summary and cohorts when
  present, otherwise a "Generate walkthrough" action, plus the PR description
  rendered as markdown.
- Files and diff use Peeker's renderer. Review threads from GitHub and AI
  findings render inline at their lines. Finding cards show severity
  (Potential issue, Refactor suggestion, Nitpick), title, body, an optional
  suggestion diff, and actions: post as a review comment, copy the prompt for
  an AI agent, or dismiss.
- Pending review bar: inline comments drafted locally are submitted together
  through `SubmitBatchReview`, as today.
- A Conversation section below the diff holds the activity timeline and general
  comments. Code tour, AI description and AI title open as panels or dialogs
  with Regenerate, Discard and Apply.
- Right rail: reviewers with state and assign (`a`), checks with status, labels
  with assign (`b`), flag reasons, commits, and the approve, request changes,
  merge and ready-for-review actions.

### Settings and onboarding

One settings view with the current sections: GitHub auth, theme, filters,
teams and priorities, flag rules, AI prompts and limits, and the advanced
intervals. Onboarding takes a PAT and tracked orgs, as `OnboardingPage.tsx`
does now.

## Data flow

1. A view requests data through an `AppState` entity that owns the core
   services handle (`Arc<Core>`).
2. `AppState` runs the call on `cx.background_spawn`, stores the result, and
   calls `cx.notify()`. Requests carry a generation number, so stale responses
   are dropped.
3. A short-TTL cache (the cache-expiry setting) avoids refetching lists on
   navigation; `R` forces a refresh.
4. The poller runs on a background thread at the configured interval and emits
   change events over a channel. `AppState` applies them and sends macOS
   notifications through `UNUserNotificationCenter` (ported from
   `notification_darwin.m` via `objc2`).
5. AI tasks run `gh pr diff` and `codex exec` as child processes, with the
   configured timeout and cancellation. Results are written to the existing
   cache tables.

Images in markdown (avatars, attachments) are fetched with the authenticated
client and cached in memory, which replaces the Wails image proxy.

## Error handling

- Core returns `anyhow`-style typed errors. Rate-limit and auth failures are
  distinct variants, so the UI can show "re-authenticate" or a retry time.
- Every background call reports failure as a toast; list views keep their last
  good data and show the error inline.
- Mutations (approve, merge, comment) disable their control while running and
  re-enable it on error with the message shown.
- Missing `gh` or `codex` disables the related actions with an install hint,
  as `CheckToolAvailability` does today.
- AI output that fails schema validation falls back to showing the raw text.

## Testing

- Core: unit tests for query builders, model decoding (fixtures recorded from
  the current Go queries), migrations against a copy of an existing DB, flag
  rules, filters and the review age window. GitHub calls go through a trait so
  services can be tested with a fake.
- Port the existing `internal/github/queries_test.go` cases.
- Native: GPUI `test-support` tests for routing, key bindings, list filtering
  and diff anchoring, following Peeker's tests.
- Parity checklist: every Wails-bound method and every shortcut in `readme.md`
  is ticked off against the native app before the Go and React code is
  removed.
