# Review Deck

> **Note:** This codebase is 100% AI-generated. PRs, issues and contributions are welcome.

A native macOS app for working through GitHub pull requests: the ones you opened,
the ones waiting for your review, and the ones your flag rules pick out. It is
written in Rust and rendered with [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui).
The PR page has tabs for the walkthrough (description, reviews and AI summary),
the file tree and diff with inline AI findings, the conversation and the AI
review, beside a rail of reviewers, checks and actions.

## Features

### Lists

- **My PRs**: your open PRs and those merged in the last 14 days (`1`/`2`).
- **Reviews**: PRs waiting for your review and PRs you have reviewed, with
  priority PRs first, then oldest-created first, and flagged rows highlighted.
- **Flagged**: PRs matching your flag rules, with a Reason column.
- Server-side pagination, sortable columns, search, size badges (XS–XL) and
  +/− columns. When filters leave a page short, the table fetches more pages.
- Filters: drafts (`t`), stacked PRs (`s`), approved by me (`f`), hidden
  review requests (`x`), bot authors, and a review age window (1–90 days).
- Visual select (`v`), pick (`Space`), copy (`c`), open selected in GitHub (`o`).
- From the command palette (`Cmd+K`), mark the selected drafts ready for review or
  squash-merge the selected mergeable PRs.
- A sparkles mark on PRs with a cached AI review (kept for 7 days).

### PR detail

```
┌──────────┬───────────────────────────────────┬────────────┐
│ Sidebar  │ Title · repo · author · state     │ Reviewers  │
│          │ Walkthrough · Files · Conversation│ Checks     │
│          │ · AI review                (1-4)  │ Labels     │
│          │ ── Files ──┬── Diff ────────────  │ Flags      │
│          │ tree, ✓    │ unified/split diff,  │ Commits    │
│          │ viewed     │ threads, AI findings │ Approve    │
│          │            │                      │ Merge      │
└──────────┴────────────┴──────────────────────┴────────────┘
```

- **Diff**: unified or split, syntax highlighting, word diff, context
  expansion, viewed marks per file, and "since my last review".
- **Review threads** inline in the diff: reply, resolve (`r`), unresolve (`u`).
  Select lines to draft comments, then submit them together as one review.
- **Conversation**: general comments and an activity timeline.
- **Actions**: approve (`A`), request changes (`d`), squash-merge (`m`),
  close (click twice, or from the palette), assign a reviewer (`a`) or label
  (`b`), mark ready for review, check out the branch, and open a terminal in
  the local clone.

### AI

Uses the [Codex CLI](https://developers.openai.com/codex/cli/) and the
[GitHub CLI](https://cli.github.com/). It needs a local clone of the repository.

- **AI review** (`E`, on the AI review tab, `4`): a structured review with a
  summary, finding counts, findings tagged Potential issue, Refactor
  suggestion or Nitpick, and cohorts of related files. Findings show inline in the
  diff, each with **Add to review**, **Copy prompt for AI agent** and
  **Dismiss**. Reviews cached in the older markdown format still render.
- **Summary**: a short TL;DR of the PR.
- **Title** (`H`) and **description** (`D`): generate, then Regenerate,
  Discard or Apply to GitHub. Titles keep the ticket prefix from the branch
  name.
- Prompts, model limits and timeouts are configurable in Settings.

### Everything else

- **Command palette** (`Cmd+K`): navigation, PR actions, AI, workspace, theme
  and PR search.
- **Notifications**: a background poller sends macOS notifications for new
  review requests, approvals, CI changes and merges.
- **Themes**: System, Light, Nord, Ayu.
- **Settings**: GitHub authentication, appearance, notifications, PR filters
  and size thresholds, AI prompts, Codex CLI, cache and refresh intervals.
  The Tracking tab manages orgs, teams, priority reviewers, excluded
  repositories, tracked repositories and flag rules.
- **Debug panel** (`` ` ``): GitHub client requests and timings.

## Keyboard

Press `?` on any page for its shortcuts.

| Key | Action |
|-----|--------|
| `Cmd+K` | Command palette |
| `Cmd+1`–`4` | My PRs, Reviews, Flagged, Settings |
| `j`/`k`, `gg`/`G` | Move, top, bottom |
| `Shift+J`/`K` | Scroll |
| `Enter`/`l` | Open |
| `1`–`4` | PR page: Walkthrough, Files, Conversation, AI review |
| `5`/`6`, `7` | PR page: Checks, Commits; Activity |
| `h`/`l` | Switch tab or section; on Files, focus the tree or the diff |
| `j`/`k`, `Shift+J`/`K` | Diff: next/previous hunk, next/previous file |
| `Ctrl+D`/`U`, `↓`/`↑` | Diff: half a page, a few lines |
| `n`/`N` | Next / previous page |
| `/` | Search |
| `R` | Refresh |
| `o` | Open in GitHub |
| `c` | Copy |
| `Backspace` | Back (PR page) |
| `Esc` | Close overlay |

## Requirements

- macOS
- A GitHub personal access token with `repo`, `read:org` and `read:user`
- For AI features: `gh` and `codex` on `PATH`, with `codex` signed in

Data is stored in `~/Library/Application Support/reviewdeck/reviewdeck.db`.
It uses the same database and schema as the earlier Wails version, so an
existing install keeps its settings, token and caches.

## Development

The Rust toolchain is pinned in `.tool-versions`.

```bash
make run      # run from source
make test     # cargo test --workspace
make lint     # clippy -D warnings and rustfmt --check
make bundle   # target/release/bundle/Review Deck.app, ad-hoc signed
make install  # copy the bundle to /Applications
```

Notifications go through `UNUserNotificationCenter` when the app runs as a
bundle. When it runs unbundled (`make run`), they fall back to `osascript`.

## Architecture

```
review-deck/
├── core/      # review-deck-core: no UI
│   └── src/
│       ├── github/    # GraphQL + REST client, models, queries, mutations
│       ├── storage/   # SQLite (rusqlite), migrations, typed accessors
│       ├── services/  # auth, settings, repos, pull requests, flags, poller,
│       │              # filters, pagination, clipboard and table logic
│       ├── ai/        # codex and gh tasks: review, summary, title,
│       │              # description
│       └── gitutil.rs # remotes, checkout, terminal
├── native/    # review-deck-native, binary `review-deck`
│   ├── assets/        # fonts, icons, file icons
│   ├── bundle/        # Info.plist, AppIcon.icns
│   └── src/
│       ├── app.rs, state.rs, route.rs, runtime.rs
│       ├── theme/     # System, Light, Nord, Ayu
│       ├── views/     # onboarding, lists, table, settings, shortcuts
│       ├── detail/    # PR page: header, walkthrough, diff, threads,
│       │              # composer, findings, AI panels, rail
│       ├── palette.rs # Cmd+K
│       └── ui/        # toast, markdown, badges
└── scripts/bundle-macos.sh
```

The core is blocking: `reqwest::blocking` and rusqlite behind a mutex. The app
runs it on GPUI background tasks, so there is no async runtime. The GitHub
client sits behind a `Transport` trait, which lets tests use a fake. Its
GraphQL documents are checked against requests recorded from the Go client.
