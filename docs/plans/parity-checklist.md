# Native Parity Checklist

Every Wails-bound method the React frontend calls, every event it consumes,
and every key binding, mapped to the native implementation. The Go and React
code is removed only when every row is ticked.

Generated from `frontend/src` on 2026-12-03 (live routes only: `/my-prs`,
`/review-requests`, `/flagged`, `/global-settings`, `/pr/:nodeId`,
`/onboarding`). Completed the same day, when the Go, Wails and React code was removed.

Legend: `[x]` done, `[-]` removed on purpose.

Paths are relative to `native/src`, and core paths are in brackets.

## Bound methods

| Status | Method | Native |
|---|---|---|
| [x] | App.SendNotification | views/settings.rs test button → notify.rs |
| [x] | App.SetPollInterval | views/settings.rs [services/mod.rs `set_poll_interval`; running poller only, as Go] |
| [x] | App.SyncOrgMembers | detail/assign.rs, when the member cache is empty [pull_requests.rs] |
| [x] | AuthService.GetUser | state.rs [services/auth.rs] |
| [x] | AuthService.IsAuthenticated | state.rs [services/auth.rs] |
| [x] | AuthService.Login | views/token_form.rs → state.rs [services/auth.rs] |
| [x] | AuthService.Logout | views/settings.rs, palette.rs → state.rs [services/auth.rs] |
| [x] | PullRequestService.AddLabels | detail/assign.rs label picker |
| [x] | PullRequestService.AddPRComment | detail/conversation.rs (general comment) |
| [x] | PullRequestService.ApprovePR | detail/actions.rs `approve` |
| [x] | PullRequestService.GetFileContent | detail/view.rs `fetch_content` (context expansion) |
| [x] | PullRequestService.GetFilesSinceCommit | detail/view.rs `load_since_files` |
| [x] | PullRequestService.GetMyPRsAllReposPage | prs.rs `ListKey::fetch` |
| [x] | PullRequestService.GetMyPRsPage | core `get_my_prs_page` (per org, with exclusions); the lists show the same PRs through the all-repos search |
| [x] | PullRequestService.GetMyRecentMergedAllReposPage | prs.rs `ListKey::fetch` (14 days) |
| [x] | PullRequestService.GetMyRecentMergedPage | core `get_my_recent_merged_page` (per org, with exclusions); the lists show the same PRs through the all-repos search |
| [x] | PullRequestService.GetOrgMembers | detail/assign.rs reviewer picker |
| [x] | PullRequestService.GetPRCheckRuns | detail/view.rs `load_checks` |
| [x] | PullRequestService.GetPRComments | detail/view.rs `load_comments` |
| [x] | PullRequestService.GetPRCommits | detail/view.rs `load_node_details` |
| [x] | PullRequestService.GetPRFiles | detail/view.rs `load_files` |
| [x] | PullRequestService.GetRepoLabels | detail/assign.rs, after the cached labels |
| [x] | PullRequestService.GetReviewRequestsAllReposPage | prs.rs `ListKey::fetch` (direct and team) |
| [x] | PullRequestService.GetReviewRequestsPage | core `get_review_requests_page` (per org, with exclusions); the lists show the same PRs through the all-repos search |
| [x] | PullRequestService.GetReviewedByMeAllReposPage | prs.rs `ListKey::fetch` |
| [x] | PullRequestService.GetReviewedByMePage | core `get_reviewed_by_me_page` (per org, with exclusions); the lists show the same PRs through the all-repos search |
| [x] | PullRequestService.GetSinglePR | detail/view.rs `start_refresh` |
| [x] | PullRequestService.GetSinglePRByNodeID | detail/view.rs `start_refresh` (first load) |
| [x] | PullRequestService.GetTeamReviewRequestsPage | core `get_team_review_requests_page` (per org, with exclusions); the lists show the same PRs through the all-repos search |
| [x] | PullRequestService.MarkReadyForReview | detail/rail.rs, palette.rs → detail/actions.rs |
| [x] | PullRequestService.MergePR | detail/actions.rs `merge`, prs.rs (list rows) |
| [x] | PullRequestService.RemoveLabels | detail/assign.rs label picker |
| [x] | PullRequestService.ReplyToThread | detail/threads.rs `submit_reply` |
| [x] | PullRequestService.RequestChangesPR | detail/actions.rs `submit_request_changes` |
| [x] | PullRequestService.RequestReviews | detail/assign.rs |
| [x] | PullRequestService.ResolveThread | detail/threads.rs (optimistic, rolled back on error) |
| [x] | PullRequestService.SubmitBatchReview | detail/composer.rs, detail/pending_review.rs |
| [x] | PullRequestService.SyncTeamsForOrg | views/settings/tracking.rs (add org, Sync) |
| [x] | PullRequestService.UnresolveThread | detail/threads.rs |
| [-] | PullRequestService.UpdatePRComment | Removed: code tour dropped (2026-12-03) |
| [x] | RepoService.AddRepo | palette.rs |
| [x] | RepoService.GetTrackedRepos | detail/view.rs (local clone lookup) |
| [x] | RepoService.RemoveRepo | views/settings/tracking.rs Tracked repositories |
| [x] | SettingsService.AddExcludedRepo | views/settings/tracking.rs [applied to every all-repos and poller search] |
| [x] | SettingsService.AddReviewPriority | views/settings/tracking.rs Priority reviewers |
| [x] | SettingsService.AddTrackedOrg | views/settings/tracking.rs Organizations |
| [x] | SettingsService.GetCachedRepoLabels | detail/assign.rs |
| [x] | SettingsService.GetExcludedRepos | views/settings/tracking.rs [services/settings.rs `excluded_repos_for_tracked_orgs`] |
| [x] | SettingsService.GetReviewPriorities | prs.rs, detail/view.rs |
| [x] | SettingsService.GetSetting / SetSetting (all keys) | preferences.rs, views/settings.rs typed setters, views/my_prs.rs, detail/viewed.rs, detail/findings.rs |
| [x] | SettingsService.GetTrackedOrgs | prs.rs, detail/assign.rs |
| [x] | SettingsService.GetTrackedTeams | prs.rs |
| [x] | SettingsService.RemoveExcludedRepo | views/settings/tracking.rs |
| [x] | SettingsService.RemoveReviewPriority | views/settings/tracking.rs |
| [x] | SettingsService.RemoveTrackedOrg | views/settings/tracking.rs |
| [x] | SettingsService.SetTeamEnabled | views/settings/tracking.rs Teams |
| [x] | SettingsService.UpdateReviewPriorityOrder | views/settings/tracking.rs (move up/down) |
| [-] | WorkspaceService.AppendCodeTourToDescription | Removed: code tour dropped (2026-12-03) |
| [x] | WorkspaceService.ApplyPRDescription | detail/ai_panels.rs (Apply, Apply keeping current) |
| [x] | WorkspaceService.ApplyPRTitle | detail/ai_panels.rs |
| [x] | WorkspaceService.CancelAIReview | detail/ai_panels.rs |
| [x] | WorkspaceService.CancelAISummary | detail/ai_panels.rs |
| [-] | WorkspaceService.CancelCodeTour | Removed: code tour dropped (2026-12-03) |
| [x] | WorkspaceService.CancelGenerateDescription | detail/ai_panels.rs |
| [x] | WorkspaceService.CancelGenerateTitle | detail/ai_panels.rs |
| [x] | WorkspaceService.CheckToolAvailability | detail/view.rs `check_tools` |
| [x] | WorkspaceService.CheckoutPR | detail/header.rs, palette.rs → detail/actions.rs |
| [x] | WorkspaceService.DeleteAIReview | detail/ai_panels.rs (Delete, and before a re-run) |
| [x] | WorkspaceService.GetAIReview | detail/ai_panels.rs `load_ai_cache` |
| [x] | WorkspaceService.GetAISummary | detail/ai_panels.rs `load_ai_cache` |
| [-] | WorkspaceService.GetCodeTour | Removed: code tour dropped (2026-12-03) |
| [x] | WorkspaceService.GetCurrentBranch | detail/view.rs |
| [x] | WorkspaceService.GetDefaultDescriptionPrompt | views/settings.rs |
| [x] | WorkspaceService.GetDefaultReviewPrompt | views/settings.rs |
| [x] | WorkspaceService.GetDefaultTitlePrompt | views/settings.rs |
| [x] | WorkspaceService.OpenTerminal | detail/header.rs, palette.rs → detail/actions.rs |
| [-] | WorkspaceService.SetCodeTourCommentID | Removed: code tour dropped (2026-12-03) |
| [x] | WorkspaceService.StartAIReview | detail/ai_panels.rs (structured review, Shift+E) |
| [x] | WorkspaceService.StartAISummary | detail/ai_panels.rs |
| [-] | WorkspaceService.StartCodeTour | Removed: code tour dropped (2026-12-03) |
| [x] | WorkspaceService.StartGenerateDescription | detail/ai_panels.rs (Shift+D) |
| [x] | WorkspaceService.StartGenerateTitle | detail/ai_panels.rs (Shift+H) |

## Backend behaviour with no direct frontend call

| Status | Behaviour | Native |
|---|---|---|
| [x] | PATH augmentation for Finder launches | main.rs [env.rs] |
| [x] | Background poller (cache refresh, metrics, pruning, interval setting) | runtime.rs starts and stops it [services/poller.rs] |
| [x] | Authenticated image fetch for markdown images and avatars | image_client.rs [github `fetch_image`, host allowlist, 20 MB cap] |
| [x] | Debug log events to the debug panel | runtime.rs → state.rs → views/debug_panel.rs |
| [x] | AI task lifecycle events | detail/ai_panels.rs: callbacks over a channel, scoped to the PR and request |

## Global keys (hooks/useVimNavigation.ts)

| Status | Key | Native |
|---|---|---|
| [x] | Cmd+K | palette.rs |
| [x] | Cmd+1..5 | app.rs (Cmd+1–4; Cmd+5 had no route in React) |
| [x] | 1..8 | views/my_prs.rs 1–2, views/settings.rs 1–3, detail/view.rs 1–7 (1–4 centre tabs, 5/6 rail, 7 activity) |
| [x] | Escape | views/table.rs, detail/view.rs, palette, overlays |
| [x] | ? | views/shortcuts.rs |
| [x] | ` | views/debug_panel.rs |
| [x] | j / k | views/table.rs, detail/view.rs, views/settings.rs, diff pane, file tree |
| [x] | g g / G | views/table.rs, detail/view.rs |
| [x] | Shift+D / Shift+H / Shift+E | palette.rs bindings, detail/ai_panels.rs handlers |
| [x] | Enter / l | views/table.rs, detail/view.rs |
| [x] | o | views/table.rs, detail/actions.rs |
| [x] | n / N | views/table.rs |
| [x] | / | views/table.rs, file tree filter |
| [x] | R | views/table.rs (not on Flagged, as React), detail/view.rs |
| [x] | r / u | detail/threads.rs |
| [x] | h | detail/view.rs, views/settings.rs |
| [x] | Backspace | app.rs, PR page only (as React) |
| [x] | a / b | detail/view.rs |
| [x] | m | detail/view.rs |
| [x] | A | detail/view.rs |
| [x] | d | detail/view.rs |
| [x] | v | views/table.rs |
| [x] | Space | views/table.rs, detail/diff_pane.rs, detail/threads.rs |
| [x] | c | views/table.rs, detail/view.rs |
| [x] | x | views/table.rs (Reviews only, as React) |
| [x] | t / s / f | views/table.rs (f only on Reviews) |
| [x] | Shift+J / Shift+K | views/table.rs, detail/view.rs, views/settings.rs |

Component-local keys (Enter to submit, Escape to cancel in comment boxes,
request-changes dialog, settings inputs, onboarding) are covered by the
component that owns them.

## Tracking settings

React's unrouted `pages/SettingsPage.tsx` managed orgs, teams, priorities, excluded repos,
repo removal and flag rules (`/settings` redirected to `/global-settings`). The native app
has them in Settings → Tracking (key 4, `views/settings/tracking.rs`).

## Deliberate deviations

Places where the native app knowingly differs from the React app. The user accepted
the detail tabs, the structured AI review and dropping AI events for another PR on
2026-12-03.

- **Error banner on every list failure.** The React list pages swallowed most fetch
  errors (their own fetch, page-change and auto-fill calls only cleared the loading flag;
  only the store's actions set `error`). The native list screens show the banner for any
  failed list fetch, page change, auto-fill or merge, so a failure is never silent.
- **Auto-fill pauses on error.** When table filters leave a page short, React's
  auto-fill would try again on the next render after a failed fetch.
  The native table stops auto-filling while the list error is set. Refresh, a page change
  or a page-size change clears the error, and auto-fill resumes.
- **Detail tabs.** The page has React's tab set, except that Checks and Commits live in the
  rail. The centre column's tabs, each filling the column, are Walkthrough (React's
  Description, with the AI summary, title and description panels),
  AI review (React's AI Review), Files and Conversation
  (React's Comments, with Activity as a view in it). They run in the order the user asked
  for, Walkthrough, Files, Conversation, AI review, on keys 1-4. 5 and 6 focus Checks and
  Commits in the rail, and 7 opens Conversation's Activity. React's keys
  were 1 Description, 2 Checks, 3 Comments, 4 Files, 5 Commits, 6 AI Review.
- **Structured AI review.** Codex returns JSON (`--output-schema`), shown on the AI review
  tab as summary, finding counts, cohorts and a findings list, and in the diff as inline
  finding cards. Markdown reviews cached by the Go app still render.
- **Merge is always squash**, as the React detail page did. The method chooser is gone.
- **AI events for another PR or a superseded run are dropped.** React's global events
  could show another PR's result.
- **AI reviews run in the background, one per PR.** Go kept a single review slot, so
  starting a review cancelled the review of any other PR. Native keeps one slot per PR.
  Leaving the page does not stop a review. Coming back shows it running, or shows the
  saved result. A review that finishes while its page is closed raises a toast that opens
  the PR, and the lists mark PRs whose review is running.
- **Excluded repositories apply to all-repos searches.** Go applied them only to the
  per-org searches, which no live page used. Native adds `-repo:` qualifiers to every list
  and poller search, so the setting has an effect.
- **General comment box** in Conversation posts a PR comment (`AddPRComment`), which React
  only used for the code tour.
- **No code tour.** The user dropped it as unused on 2026-12-03: its panel, sidebar, step
  snippets, key and Codex task are gone, with `UpdatePRComment`. The `code_tours` table
  stays in the schema, since the database is shared with the Go app's migrations.

## Live verification (2026-12-03)

Run against a real PR (paxosglobal/paxos-infra#45735) through the core and native
functions the PR page calls, with a throwaway database. The PR was restored afterwards.

- AI review: `codex exec --output-schema` returned a structured review (summary, cohorts).
- Generate title → `ApplyPRTitle`: GitHub showed the generated title.
- Generate description → `ApplyPRDescription`: GitHub showed the generated body.
- Code tour → `tourToMarkdown` → `AddPRComment` → `SetCodeTourCommentID` →
  `UpdatePRComment` → `AppendCodeTourToDescription`: comment posted, then updated, its ID
  stored, and the tour appended to the description. (The code tour was removed later.)
- Release build read-only smoke test: My PRs and the PR page with 56 files loaded.
