# Native Parity Checklist

Every Wails-bound method the React frontend calls, every event it consumes,
and every key binding, mapped to the native implementation. The Go and React
code is removed only when every row is ticked.

Generated from `frontend/src` on 2026-12-03 (live routes only: `/my-prs`,
`/review-requests`, `/flagged`, `/global-settings`, `/pr/:nodeId`,
`/onboarding`).

Legend: `[ ]` not started, `[~]` core done / UI pending, `[x]` done in core and UI.

## Bound methods

| Status | Method | Used by (frontend/src) | Native |
|---|---|---|---|
| [ ] | App.SendNotification | pages/GlobalSettingsPage.tsx | |
| [ ] | App.SetPollInterval | pages/GlobalSettingsPage.tsx | |
| [ ] | App.SyncOrgMembers | components/pr/ReviewerAssign.tsx | |
| [ ] | AuthService.GetUser | stores/authStore.ts | |
| [ ] | AuthService.IsAuthenticated | stores/authStore.ts | |
| [ ] | AuthService.Login | stores/authStore.ts | |
| [ ] | AuthService.Logout | stores/authStore.ts | |
| [ ] | PullRequestService.AddLabels | components/pr/LabelAssign.tsx | |
| [ ] | PullRequestService.AddPRComment | components/pr/detail/CodeTourPanel.tsx | |
| [ ] | PullRequestService.ApprovePR | stores/prStore.ts | |
| [ ] | PullRequestService.GetFileContent | components/pr/DiffView.tsx, detail/CodeTourPanel.tsx | |
| [ ] | PullRequestService.GetFilesSinceCommit | pages/PRDetailPage.tsx | |
| [ ] | PullRequestService.GetMyPRsAllReposPage | pages/MyPRsPage.tsx | |
| [ ] | PullRequestService.GetMyPRsPage | stores/prStore.ts | |
| [ ] | PullRequestService.GetMyRecentMergedAllReposPage | pages/MyPRsPage.tsx | |
| [ ] | PullRequestService.GetMyRecentMergedPage | stores/prStore.ts | |
| [ ] | PullRequestService.GetOrgMembers | components/pr/ReviewerAssign.tsx | |
| [ ] | PullRequestService.GetPRCheckRuns | pages/PRDetailPage.tsx | |
| [ ] | PullRequestService.GetPRComments | pages/PRDetailPage.tsx | |
| [ ] | PullRequestService.GetPRCommits | pages/PRDetailPage.tsx | |
| [ ] | PullRequestService.GetPRFiles | pages/PRDetailPage.tsx | |
| [ ] | PullRequestService.GetRepoLabels | stores/settingsStore.ts | |
| [ ] | PullRequestService.GetReviewRequestsAllReposPage | pages/ReviewRequestsPage.tsx, stores/prStore.ts | |
| [ ] | PullRequestService.GetReviewRequestsPage | stores/prStore.ts | |
| [ ] | PullRequestService.GetReviewedByMeAllReposPage | pages/ReviewRequestsPage.tsx | |
| [ ] | PullRequestService.GetReviewedByMePage | stores/prStore.ts | |
| [ ] | PullRequestService.GetSinglePR | pages/PRDetailPage.tsx | |
| [ ] | PullRequestService.GetSinglePRByNodeID | pages/PRDetailPage.tsx | |
| [ ] | PullRequestService.GetTeamReviewRequestsPage | stores/prStore.ts | |
| [ ] | PullRequestService.MarkReadyForReview | layout/CommandPalette.tsx, detail/DetailReadyForReviewButton.tsx | |
| [ ] | PullRequestService.MergePR | stores/prStore.ts | |
| [ ] | PullRequestService.RemoveLabels | components/pr/LabelAssign.tsx | |
| [ ] | PullRequestService.ReplyToThread | pr/InlineComment.tsx, detail/CommentsTab.tsx | |
| [ ] | PullRequestService.RequestChangesPR | stores/prStore.ts | |
| [ ] | PullRequestService.RequestReviews | pr/ReviewerAssign.tsx, stores/prStore.ts | |
| [ ] | PullRequestService.ResolveThread | pr/InlineComment.tsx, pages/PRDetailPage.tsx | |
| [ ] | PullRequestService.SubmitBatchReview | pr/InlineComment.tsx, detail/PendingReviewBar.tsx | |
| [ ] | PullRequestService.SyncTeamsForOrg | stores/settingsStore.ts | |
| [ ] | PullRequestService.UnresolveThread | pr/InlineComment.tsx, pages/PRDetailPage.tsx | |
| [ ] | PullRequestService.UpdatePRComment | detail/CodeTourPanel.tsx | |
| [ ] | RepoService.AddRepo | stores/repoStore.ts | |
| [ ] | RepoService.GetTrackedRepos | stores/repoStore.ts | |
| [ ] | RepoService.RemoveRepo | stores/repoStore.ts | |
| [ ] | SettingsService.AddExcludedRepo | stores/settingsStore.ts | |
| [ ] | SettingsService.AddReviewPriority | stores/settingsStore.ts | |
| [ ] | SettingsService.AddTrackedOrg | stores/settingsStore.ts | |
| [ ] | SettingsService.GetCachedRepoLabels | stores/settingsStore.ts | |
| [ ] | SettingsService.GetExcludedRepos | stores/settingsStore.ts | |
| [ ] | SettingsService.GetReviewPriorities | stores/settingsStore.ts | |
| [ ] | SettingsService.GetSetting / SetSetting (all keys) | stores/*, pages/MyPRsPage.tsx | |
| [ ] | SettingsService.GetTrackedOrgs | stores/settingsStore.ts | |
| [ ] | SettingsService.GetTrackedTeams | stores/settingsStore.ts | |
| [ ] | SettingsService.RemoveExcludedRepo | stores/settingsStore.ts | |
| [ ] | SettingsService.RemoveReviewPriority | stores/settingsStore.ts | |
| [ ] | SettingsService.RemoveTrackedOrg | stores/settingsStore.ts | |
| [ ] | SettingsService.SetTeamEnabled | stores/settingsStore.ts | |
| [ ] | SettingsService.UpdateReviewPriorityOrder | stores/settingsStore.ts | |
| [ ] | WorkspaceService.AppendCodeTourToDescription | detail/CodeTourPanel.tsx | |
| [ ] | WorkspaceService.ApplyPRDescription | pages/PRDetailPage.tsx | |
| [ ] | WorkspaceService.ApplyPRTitle | pages/PRDetailPage.tsx | |
| [ ] | WorkspaceService.CancelAIReview | pages/PRDetailPage.tsx | |
| [ ] | WorkspaceService.CancelAISummary | pages/PRDetailPage.tsx | |
| [ ] | WorkspaceService.CancelCodeTour | pages/PRDetailPage.tsx | |
| [ ] | WorkspaceService.CancelGenerateDescription | pages/PRDetailPage.tsx | |
| [ ] | WorkspaceService.CancelGenerateTitle | pages/PRDetailPage.tsx | |
| [ ] | WorkspaceService.CheckToolAvailability | pages/PRDetailPage.tsx | |
| [ ] | WorkspaceService.CheckoutPR | layout/CommandPalette.tsx, pages/PRDetailPage.tsx | |
| [ ] | WorkspaceService.DeleteAIReview | pages/PRDetailPage.tsx | |
| [ ] | WorkspaceService.GetAIReview | pages/PRDetailPage.tsx | |
| [ ] | WorkspaceService.GetAISummary | pages/PRDetailPage.tsx | |
| [ ] | WorkspaceService.GetCodeTour | pages/PRDetailPage.tsx | |
| [ ] | WorkspaceService.GetCurrentBranch | pages/PRDetailPage.tsx | |
| [ ] | WorkspaceService.GetDefaultDescriptionPrompt | pages/GlobalSettingsPage.tsx | |
| [ ] | WorkspaceService.GetDefaultReviewPrompt | pages/GlobalSettingsPage.tsx | |
| [ ] | WorkspaceService.GetDefaultTitlePrompt | pages/GlobalSettingsPage.tsx | |
| [ ] | WorkspaceService.OpenTerminal | layout/CommandPalette.tsx, pages/PRDetailPage.tsx | |
| [ ] | WorkspaceService.SetCodeTourCommentID | detail/CodeTourPanel.tsx | |
| [ ] | WorkspaceService.StartAIReview | pages/PRDetailPage.tsx | |
| [ ] | WorkspaceService.StartAISummary | pages/PRDetailPage.tsx | |
| [ ] | WorkspaceService.StartCodeTour | pages/PRDetailPage.tsx | |
| [ ] | WorkspaceService.StartGenerateDescription | pages/PRDetailPage.tsx | |
| [ ] | WorkspaceService.StartGenerateTitle | pages/PRDetailPage.tsx | |

## Backend behaviour with no direct frontend call

| Status | Behaviour | Source | Native |
|---|---|---|---|
| [ ] | PATH augmentation for Finder launches | main.go `ensurePATH` | |
| [ ] | Background poller: refreshes PR cache, metrics snapshots, prunes stale rows; started on launch, interval setting | internal/services/poller.go, app.go | |
| [ ] | Authenticated image proxy for markdown images and avatars | app.go `ImageProxyMiddleware` | |
| [ ] | Debug log events from the GitHub client (`debug:log`) to the debug panel | app.go `emitDebugLog`, layout/DebugPanel.tsx | |
| [ ] | AI task lifecycle events (`ai:*`, `description:*`, `title:*`, `tour:*`, `summary:*` started/result/error) | internal/services/workspace.go | |

## Global keys (hooks/useVimNavigation.ts)

| Status | Key | Action |
|---|---|---|
| [ ] | Cmd+K | Command palette |
| [ ] | Cmd+1..5 | Sidebar routes (TAB_ROUTES) |
| [ ] | 1..8 | Direct tab on current page |
| [ ] | Escape | Close overlay / onEscape |
| [ ] | ? | Shortcut overlay |
| [ ] | ` | Toggle debug panel |
| [ ] | j / k | Move down / up |
| [ ] | g g / G | Top / bottom |
| [ ] | Shift+D / Shift+H / Shift+E | Generate description / title / review |
| [ ] | Enter / l | Open |
| [ ] | o | Open in GitHub (selected PRs) |
| [ ] | n / N | Next / previous page |
| [ ] | / | Focus search |
| [ ] | R | Refresh |
| [ ] | r / u | Resolve / unresolve thread |
| [ ] | h | Previous tab |
| [ ] | Backspace | Go back |
| [ ] | a / b | Assign reviewer / label |
| [ ] | m | Merge |
| [ ] | A | Approve |
| [ ] | d | Request changes |
| [ ] | v | Visual select |
| [ ] | Space | Pick / expand file |
| [ ] | c | Copy |
| [ ] | x | Hide |
| [ ] | t / s / f | Toggle drafts / stacked / approved-by-me |
| [ ] | Shift+J / Shift+K | Smooth scroll |

Component-local keys (Enter to submit, Escape to cancel in comment boxes,
request-changes dialog, settings inputs, onboarding) are covered by the
component that owns them.

## Deliberate deviations

Places where the native app knowingly differs from the React app.

- **Error banner on every list failure.** The React list pages swallowed most fetch
  errors (their own fetch, page-change and auto-fill calls only cleared the loading flag;
  only the store's actions set `error`). The native list screens show the banner for any
  failed list fetch, page change, auto-fill or merge, so a failure is never silent.
- **Auto-fill pauses on error.** When table filters leave a page short, React's
  auto-fill would try again on the next render after a failed fetch.
  The native table stops auto-filling while the list error is set. Refresh, a page change
  or a page-size change clears the error, and auto-fill resumes.
