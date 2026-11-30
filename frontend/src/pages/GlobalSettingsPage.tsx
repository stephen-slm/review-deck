import { useState, useEffect } from "react";
import { useAuthStore } from "@/stores/authStore";
import { useSettingsStore } from "@/stores/settingsStore";
import { registerActions, clearActions } from "@/stores/vimStore";

import { KeyRound, LogOut, CheckCircle, XCircle, Loader2, Timer, RefreshCw, Palette, Settings2, Sparkles, FileText, Type, Ruler, Bell, Globe } from "lucide-react";
import { DEFAULT_PR_SIZE_THRESHOLDS, PR_SIZE_BADGE_STYLES } from "@/lib/prSizes";
import { cn } from "@/lib/utils";
import { BrowserOpenURL } from "../../wailsjs/runtime/runtime";
import { SendNotification } from "../../wailsjs/go/main/App";
import { GetDefaultReviewPrompt, GetDefaultDescriptionPrompt, GetDefaultTitlePrompt } from "../../wailsjs/go/services/WorkspaceService";
import { useRepoStore } from "@/stores/repoStore";

type GlobalTab = "general" | "ai" | "advanced";

interface TabDef { key: GlobalTab; label: string; icon: typeof Settings2 }

const globalTabs: TabDef[] = [
  { key: "general", label: "General", icon: Settings2 },
  { key: "ai", label: "AI", icon: Sparkles },
  { key: "advanced", label: "Advanced", icon: Timer },
];

export function GlobalSettingsPage() {
  const { isAuthenticated, user, error, login, logout, clearError } = useAuthStore();
  const { theme, loadTheme, setTheme, cacheTTLMinutes, loadCacheTTL, setCacheTTL, pollIntervalMinutes, loadPollInterval, setPollInterval, prRefreshIntervalSeconds, loadPRRefreshInterval, setPRRefreshInterval, aiReviewPrompt, loadAiReviewPrompt, setAiReviewPrompt, aiReviewTimeoutMinutes, loadAiReviewTimeout, setAiReviewTimeout, aiDescriptionPrompt, loadAiDescriptionPrompt, setAiDescriptionPrompt, aiTitlePrompt, loadAiTitlePrompt, setAiTitlePrompt, prSizeThresholds, loadPRSizeThresholds, setPRSizeThresholds, prPageSize, loadPRPageSize, setPRPageSize } = useSettingsStore();
  const { loadRepos } = useRepoStore();
  const { reviewsJustMe, setReviewsJustMe } = useSettingsStore();

  const [activeTab, setActiveTab] = useState<GlobalTab>("general");
  const [token, setToken] = useState("");
  const [isSubmitting, setIsSubmitting] = useState(false);

  // Load global settings on mount.
  useEffect(() => {
    loadTheme();
    loadCacheTTL();
    loadPollInterval();
    loadPRRefreshInterval();
    loadAiReviewPrompt();
    loadAiReviewTimeout();
    loadAiDescriptionPrompt();
    loadAiTitlePrompt();
    loadPRSizeThresholds();
    loadPRPageSize();
    loadRepos();
  }, [loadTheme, loadCacheTTL, loadPollInterval, loadPRRefreshInterval, loadAiReviewPrompt, loadAiReviewTimeout, loadAiDescriptionPrompt, loadAiTitlePrompt, loadPRSizeThresholds, loadPRPageSize, loadRepos]);

  // Register vim keybindings: j/k scroll, h/l and 1-3 switch tabs.
  useEffect(() => {
    const scrollEl = document.getElementById("scroll-region");
    const tabKeys: GlobalTab[] = globalTabs.map((t) => t.key);
    const currentIdx = tabKeys.indexOf(activeTab);

    registerActions({
      onMoveDown: () => scrollEl?.scrollBy(0, 150),
      onMoveUp: () => scrollEl?.scrollBy(0, -150),
      onTabNext: () => setActiveTab(tabKeys[(currentIdx + 1) % tabKeys.length]),
      onTabPrev: () => setActiveTab(tabKeys[(currentIdx - 1 + tabKeys.length) % tabKeys.length]),
      onTabDirect: (idx: number) => {
        if (idx >= 0 && idx < tabKeys.length) setActiveTab(tabKeys[idx]);
      },
    });
    return () => clearActions();
  }); // no deps — re-registers each render with fresh closures for activeTab

  const handleLogin = async () => {
    if (!token.trim()) return;
    setIsSubmitting(true);
    clearError();
    try {
      await login(token.trim());
      setToken("");
    } catch {
      // error is set in the store
    } finally {
      setIsSubmitting(false);
    }
  };

  const handleLogout = async () => {
    await logout();
    setToken("");
  };

  const handleKeyDown = (e: React.KeyboardEvent, action: () => void) => {
    if (e.key === "Enter") action();
  };

  return (
    <div className="max-w-3xl space-y-4">
      <div>
        <h2 className="text-2xl font-bold tracking-tight">Global Settings</h2>
        <p className="mt-1 text-sm text-muted-foreground">
          Configure application-wide preferences.
        </p>
      </div>

      {/* Tabs */}
      <div className="flex items-end gap-0.5 border-b border-border overflow-x-auto">
        <div className="flex gap-0.5">
          {globalTabs.map((tab, ti) => (
            <button
              key={tab.key}
              onClick={() => setActiveTab(tab.key)}
              className={`relative inline-flex shrink-0 items-center gap-1 px-2.5 py-2 text-sm font-medium transition-colors ${
                activeTab === tab.key
                  ? "text-foreground"
                  : "text-muted-foreground hover:text-foreground"
              }`}
            >
              <tab.icon className="h-3.5 w-3.5" />
              {tab.label}
              <kbd className="ml-0.5 rounded bg-muted px-1 py-0.5 font-mono text-[10px] text-muted-foreground/60">
                {ti + 1}
              </kbd>
              {activeTab === tab.key && (
                <span className="absolute bottom-0 left-0 right-0 h-0.5 bg-foreground" />
              )}
            </button>
          ))}
        </div>
      </div>

      {/* Tab content */}
      <div className="space-y-6">
        {activeTab === "general" && (
          <>
            {/* Authentication Section */}
            <section className="space-y-4">
              <div className="flex items-center gap-2">
                <KeyRound className="h-5 w-5 text-muted-foreground" />
                <h3 className="text-lg font-semibold">GitHub Authentication</h3>
              </div>

              {isAuthenticated && user ? (
                <div className="rounded-lg border border-border bg-card p-3">
                  <div className="flex items-center justify-between">
                    <div className="flex items-center gap-3">
                      {user.avatarUrl ? (
                        <img
                          src={user.avatarUrl}
                          alt={user.login}
                          className="h-10 w-10 rounded-full"
                        />
                      ) : (
                        <div className="flex h-10 w-10 items-center justify-center rounded-full bg-accent">
                          <span className="text-sm font-medium">{user.login[0]?.toUpperCase()}</span>
                        </div>
                      )}
                      <div>
                        <p className="font-medium text-foreground">{user.name || user.login}</p>
                        <p className="text-sm text-muted-foreground">@{user.login}</p>
                      </div>
                    </div>
                    <div className="flex items-center gap-3">
                      <span className="flex items-center gap-1 text-sm text-green-500">
                        <CheckCircle className="h-4 w-4" />
                        Connected
                      </span>
                      <button
                        onClick={handleLogout}
                        className="flex items-center gap-1.5 rounded-md border border-border px-3 py-1.5 text-sm text-muted-foreground transition-colors hover:bg-destructive hover:text-destructive-foreground"
                      >
                        <LogOut className="h-3.5 w-3.5" />
                        Disconnect
                      </button>
                    </div>
                  </div>
                </div>
              ) : (
                <div className="space-y-3">
                  <p className="text-sm text-muted-foreground">
                    Enter a GitHub Personal Access Token with{" "}
                    <code className="rounded bg-muted px-1 py-0.5 text-xs">repo</code>,{" "}
                    <code className="rounded bg-muted px-1 py-0.5 text-xs">read:org</code>, and{" "}
                    <code className="rounded bg-muted px-1 py-0.5 text-xs">read:user</code> scopes.
                  </p>
                  <div className="flex gap-2">
                    <input
                      type="password"
                      value={token}
                      onChange={(e) => setToken(e.target.value)}
                      onKeyDown={(e) => handleKeyDown(e, handleLogin)}
                      placeholder="ghp_xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"
                      disabled={isSubmitting}
                      className="flex-1 rounded-md border border-input bg-background px-3 py-2 text-sm text-foreground placeholder:text-muted-foreground focus:outline-none focus:ring-2 focus:ring-ring disabled:opacity-50"
                    />
                    <button
                      onClick={handleLogin}
                      disabled={isSubmitting || !token.trim()}
                      className="inline-flex items-center gap-1.5 rounded-md bg-primary px-4 py-2 text-sm font-medium text-primary-foreground transition-colors hover:bg-primary/90 disabled:opacity-50"
                    >
                      {isSubmitting ? (
                        <Loader2 className="h-4 w-4 animate-spin" />
                      ) : (
                        <KeyRound className="h-4 w-4" />
                      )}
                      Connect
                    </button>
                  </div>

                  {error && (
                    <div className="flex items-center gap-2 rounded-md border border-destructive/50 bg-destructive/10 px-3 py-2 text-sm text-destructive">
                      <XCircle className="h-4 w-4 shrink-0" />
                      <span>{error}</span>
                    </div>
                  )}

                  <button
                    onClick={() => BrowserOpenURL("https://github.com/settings/tokens/new?scopes=repo,read:org,read:user&description=Review+Deck")}
                    className="text-sm text-muted-foreground underline underline-offset-4 hover:text-foreground"
                  >
                    Generate a new token on GitHub
                  </button>
                </div>
              )}
            </section>

            {/* Appearance Section */}
            <section className="space-y-4">
              <div className="flex items-center gap-2">
                <Palette className="h-5 w-5 text-muted-foreground" />
                <h3 className="text-lg font-semibold">Appearance</h3>
              </div>
              <p className="text-sm text-muted-foreground">Choose a color theme for the app.</p>

              <div className="grid gap-2 sm:grid-cols-3">
                {([
                  { key: "system" as const, label: "System", desc: "Follows OS preference", bg: "linear-gradient(135deg, #F7F9FB 50%, #2E3440 50%)" },
                  { key: "light" as const, label: "Light", desc: "Default light theme", bg: "#F7F9FB" },
                  { key: "dark" as const, label: "Dark", desc: "Default dark theme", bg: "#2E3440" },
                ] as const).map((opt) => {
                  const selected = theme === opt.key;
                  return (
                    <button
                      key={opt.key}
                      onClick={() => setTheme(opt.key)}
                      className={`flex w-full items-center gap-3 rounded-lg border bg-card p-3 text-left transition-colors ${
                        selected ? "border-primary ring-2 ring-ring" : "border-border hover:border-accent"
                      }`}
                      aria-pressed={selected}
                    >
                      <div
                        className="h-8 w-10 shrink-0 rounded-md border border-border shadow-sm"
                        style={{ background: opt.bg }}
                      />
                      <div className="min-w-0 flex-1">
                        <p className="text-sm font-medium text-foreground">{opt.label}</p>
                        <p className="text-xs text-muted-foreground">{opt.desc}</p>
                      </div>
                    </button>
                  );
                })}
              </div>
            </section>

            {/* Notifications Section */}
            <section className="space-y-4">
              <div className="flex items-center gap-2">
                <Bell className="h-5 w-5 text-muted-foreground" />
                <h3 className="text-lg font-semibold">Notifications</h3>
              </div>
              <p className="text-sm text-muted-foreground">
                When the app is not in focus, notifications are delivered as native macOS
                notifications. Use the button below to verify they are working.
              </p>

              <div className="rounded-lg border border-border bg-card p-3">
                <div className="flex items-center justify-between">
                  <div>
                    <p className="text-sm font-medium text-foreground">
                      Test notification
                    </p>
                    <p className="mt-0.5 text-xs text-muted-foreground">
                      Sends a sample native macOS notification.
                    </p>
                  </div>
                  <button
                    onClick={() => SendNotification("Review Deck", "This is a test notification.")}
                    className="inline-flex items-center gap-1.5 rounded-md bg-secondary px-3 py-2 text-sm font-medium text-secondary-foreground transition-colors hover:bg-secondary/80"
                  >
                    <Bell className="h-3.5 w-3.5" />
                    Send test
                  </button>
                </div>
              </div>
            </section>

            {/* Pull Requests Section */}
            <section className="space-y-4">
              <div className="flex items-center gap-2">
                <Globe className="h-5 w-5 text-muted-foreground" />
                <h3 className="text-lg font-semibold">Pull Requests</h3>
              </div>

              <div className="rounded-lg border border-border bg-card p-3 space-y-4">
                <div className="flex items-center justify-between gap-4">
                  <div>
                    <p id="reviews-just-me-label" className="text-sm font-medium text-foreground">
                      Reviews: Just me
                    </p>
                    <p id="reviews-just-me-description" className="mt-0.5 text-xs text-muted-foreground">
                      Only show pull requests explicitly requesting your review across all
                      repositories. Excludes team-only requests and PRs you have already
                      reviewed unless your review is requested again.
                    </p>
                  </div>
                  <button
                    role="switch"
                    aria-checked={reviewsJustMe}
                    aria-labelledby="reviews-just-me-label"
                    aria-describedby="reviews-just-me-description"
                    onClick={() => setReviewsJustMe(!reviewsJustMe)}
                    className={`relative inline-flex h-5 w-9 shrink-0 cursor-pointer items-center rounded-full transition-colors focus:outline-none focus:ring-2 focus:ring-ring focus:ring-offset-2 focus:ring-offset-background ${
                      reviewsJustMe ? "bg-primary" : "bg-muted"
                    }`}
                  >
                    <span
                      className={`pointer-events-none inline-block h-4 w-4 transform rounded-full bg-background shadow-sm ring-0 transition-transform ${
                        reviewsJustMe ? "translate-x-4" : "translate-x-0.5"
                      }`}
                    />
                  </button>
                </div>

                <div className="flex items-center justify-between border-t border-border pt-4">
                  <div>
                    <p className="text-sm font-medium text-foreground">
                      Page size
                    </p>
                    <p className="mt-0.5 text-xs text-muted-foreground">
                      Number of pull requests to fetch per page from GitHub. Lower values
                      reduce the chance of API timeouts on large organisations.
                    </p>
                  </div>
                  <div className="flex items-center gap-2">
                    <input
                      type="number"
                      min={5}
                      max={100}
                      value={prPageSize}
                      onChange={(e) => {
                        const val = parseInt(e.target.value, 10);
                        if (!isNaN(val)) setPRPageSize(val);
                      }}
                      className="w-16 rounded-md border border-input bg-background px-2 py-1 text-right text-sm text-foreground focus:outline-none focus:ring-2 focus:ring-ring"
                    />
                    <span className="text-sm text-muted-foreground">PRs</span>
                  </div>
                </div>
              </div>
            </section>

            {/* PR Size Thresholds Section */}
            <section className="space-y-4">
              <div className="flex items-center gap-2">
                <Ruler className="h-5 w-5 text-muted-foreground" />
                <h3 className="text-lg font-semibold">PR Size Thresholds</h3>
              </div>
              <p className="text-sm text-muted-foreground">
                Define line-count boundaries (additions + deletions) for each PR size label.
                A PR is labelled with the largest size whose threshold it falls below.
              </p>

              <div className="rounded-lg border border-border bg-card p-3 space-y-3">
                {([
                  { key: "xs" as const, label: "XS" as const, desc: "Extra Small" },
                  { key: "s" as const, label: "S" as const, desc: "Small" },
                  { key: "m" as const, label: "M" as const, desc: "Medium" },
                  { key: "l" as const, label: "L" as const, desc: "Large" },
                  { key: "xl" as const, label: "XL" as const, desc: "Extra Large" },
                ]).map((bucket, i) => (
                  <div
                    key={bucket.key}
                    className={cn(
                      "flex items-center justify-between",
                      i > 0 && "border-t border-border pt-3",
                    )}
                  >
                    <div className="flex items-center gap-2">
                      <span
                        className={cn(
                          "inline-flex items-center rounded px-1.5 py-0.5 text-xs font-semibold",
                          PR_SIZE_BADGE_STYLES[bucket.label],
                        )}
                      >
                        {bucket.label}
                      </span>
                      <div>
                        <p className="text-sm font-medium text-foreground">{bucket.desc}</p>
                        <p className="mt-0.5 text-xs text-muted-foreground">
                          &lt; {prSizeThresholds[bucket.key]} lines
                        </p>
                      </div>
                    </div>
                    <div className="flex items-center gap-2">
                      <span className="text-xs text-muted-foreground">&lt;</span>
                      <input
                        type="number"
                        min={1}
                        value={prSizeThresholds[bucket.key]}
                        onChange={(e) => {
                          const val = parseInt(e.target.value, 10);
                          if (!isNaN(val) && val >= 1) {
                            setPRSizeThresholds({ ...prSizeThresholds, [bucket.key]: val });
                          }
                        }}
                        className="w-20 rounded-md border border-input bg-background px-2 py-1 text-right text-sm text-foreground focus:outline-none focus:ring-2 focus:ring-ring"
                      />
                      <span className="text-xs text-muted-foreground">lines</span>
                    </div>
                  </div>
                ))}

                {/* XXL indicator (not editable — everything above XL threshold) */}
                <div className="flex items-center justify-between border-t border-border pt-3">
                  <div className="flex items-center gap-2">
                    <span
                      className={cn(
                        "inline-flex items-center rounded px-1.5 py-0.5 text-xs font-semibold",
                        PR_SIZE_BADGE_STYLES["XXL"],
                      )}
                    >
                      XXL
                    </span>
                    <div>
                      <p className="text-sm font-medium text-foreground">Extra Extra Large</p>
                      <p className="mt-0.5 text-xs text-muted-foreground">
                        &ge; {prSizeThresholds.xl} lines
                      </p>
                    </div>
                  </div>
                </div>

                {/* Reset to defaults */}
                <div className="border-t border-border pt-3">
                  <button
                    onClick={() => setPRSizeThresholds(DEFAULT_PR_SIZE_THRESHOLDS)}
                    className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                  >
                    <RefreshCw className="h-3 w-3" />
                    Reset to defaults
                  </button>
                </div>
              </div>
            </section>

          </>
        )}

        {activeTab === "ai" && (
          <>
            {/* AI Review Prompt */}
            <section className="space-y-4">
              <div className="flex items-center gap-2">
                <Sparkles className="h-5 w-5 text-muted-foreground" />
                <h3 className="text-lg font-semibold">AI Review</h3>
              </div>
              <p className="text-sm text-muted-foreground">
                Configure the AI-powered code review. The prompt is sent as a system instruction
                when reviewing PR diffs.
              </p>

              <div className="rounded-lg border border-border bg-card p-3 space-y-4">
                <div className="flex items-center justify-between gap-4">
                  <div>
                    <label htmlFor="ai-review-timeout" className="text-sm font-medium text-foreground">
                      Review timeout
                    </label>
                    <p id="ai-review-timeout-help" className="mt-0.5 text-xs text-muted-foreground">
                      Maximum review time, from 1 to 60 minutes. Default: 5 minutes.
                      Changes apply to the next review.
                    </p>
                  </div>
                  <div className="flex shrink-0 items-center gap-2">
                    <input
                      id="ai-review-timeout"
                      type="number"
                      min={1}
                      max={60}
                      step={1}
                      key={aiReviewTimeoutMinutes}
                      defaultValue={aiReviewTimeoutMinutes}
                      aria-describedby="ai-review-timeout-help"
                      onBlur={(e) => {
                        const minutes = e.currentTarget.valueAsNumber;
                        if (Number.isInteger(minutes) && minutes >= 1 && minutes <= 60) {
                          setAiReviewTimeout(minutes);
                        } else {
                          e.currentTarget.value = String(aiReviewTimeoutMinutes);
                        }
                      }}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") e.currentTarget.blur();
                      }}
                      className="w-20 rounded-md border border-input bg-background px-3 py-2 text-sm text-foreground focus:outline-none focus:ring-2 focus:ring-ring"
                    />
                    <span className="text-xs text-muted-foreground">minutes</span>
                  </div>
                </div>

                {/* Prompt textarea */}
                <div className="space-y-2">
                  <div className="flex items-center justify-between">
                    <label className="text-sm font-medium text-foreground">
                      Review prompt
                    </label>
                    <button
                      onClick={async () => {
                        try {
                          const defaultPrompt = await GetDefaultReviewPrompt();
                          setAiReviewPrompt(defaultPrompt);
                        } catch {
                          setAiReviewPrompt("");
                        }
                      }}
                      className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                    >
                      <RefreshCw className="h-3 w-3" />
                      Reset to default
                    </button>
                  </div>
                  <textarea
                    value={aiReviewPrompt}
                    onChange={(e) => setAiReviewPrompt(e.target.value)}
                    placeholder="Leave empty to use the default prompt. The prompt instructs the AI how to review PR diffs."
                    rows={10}
                    className="w-full rounded-md border border-input bg-background px-3 py-2 font-mono text-sm text-foreground placeholder:text-muted-foreground focus:outline-none focus:ring-2 focus:ring-ring"
                  />
                  <p className="text-xs text-muted-foreground">
                    Leave empty to use the built-in default prompt. Changes apply to the next review.
                  </p>
                </div>

              </div>
            </section>

            {/* AI Description Prompt */}
            <section className="space-y-4">
              <div className="flex items-center gap-2">
                <FileText className="h-5 w-5 text-muted-foreground" />
                <h3 className="text-lg font-semibold">PR Description Generation</h3>
              </div>
              <p className="text-sm text-muted-foreground">
                Configure the AI-powered PR description generator. This prompt instructs the AI how to
                write PR descriptions from the diff.
              </p>

              <div className="rounded-lg border border-border bg-card p-3 space-y-4">
                <div className="space-y-2">
                  <div className="flex items-center justify-between">
                    <label className="text-sm font-medium text-foreground">
                      Description prompt
                    </label>
                    <button
                      onClick={async () => {
                        try {
                          const defaultPrompt = await GetDefaultDescriptionPrompt();
                          setAiDescriptionPrompt(defaultPrompt);
                        } catch {
                          setAiDescriptionPrompt("");
                        }
                      }}
                      className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                    >
                      <RefreshCw className="h-3 w-3" />
                      Reset to default
                    </button>
                  </div>
                  <textarea
                    value={aiDescriptionPrompt}
                    onChange={(e) => setAiDescriptionPrompt(e.target.value)}
                    placeholder="Leave empty to use the default prompt. The prompt instructs the AI how to write PR descriptions."
                    rows={8}
                    className="w-full rounded-md border border-input bg-background px-3 py-2 font-mono text-sm text-foreground placeholder:text-muted-foreground focus:outline-none focus:ring-2 focus:ring-ring"
                  />
                  <p className="text-xs text-muted-foreground">
                    Leave empty to use the built-in default prompt. Changes apply to the next description generation.
                  </p>
                </div>

              </div>
            </section>

            {/* AI Title Prompt */}
            <section className="space-y-4">
              <div className="flex items-center gap-2">
                <Type className="h-5 w-5 text-muted-foreground" />
                <h3 className="text-lg font-semibold">PR Title Generation</h3>
              </div>
              <p className="text-sm text-muted-foreground">
                Configure the AI-powered PR title generator. If the branch name contains a
                ticket prefix (e.g. JIRA-123), it will be automatically prepended to the generated title.
              </p>

              <div className="rounded-lg border border-border bg-card p-3 space-y-4">
                <div className="space-y-2">
                  <div className="flex items-center justify-between">
                    <label className="text-sm font-medium text-foreground">
                      Title prompt
                    </label>
                    <button
                      onClick={async () => {
                        try {
                          const defaultPrompt = await GetDefaultTitlePrompt();
                          setAiTitlePrompt(defaultPrompt);
                        } catch {
                          setAiTitlePrompt("");
                        }
                      }}
                      className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                    >
                      <RefreshCw className="h-3 w-3" />
                      Reset to default
                    </button>
                  </div>
                  <textarea
                    value={aiTitlePrompt}
                    onChange={(e) => setAiTitlePrompt(e.target.value)}
                    placeholder="Leave empty to use the default prompt. The prompt instructs the AI how to generate PR titles."
                    rows={6}
                    className="w-full rounded-md border border-input bg-background px-3 py-2 font-mono text-sm text-foreground placeholder:text-muted-foreground focus:outline-none focus:ring-2 focus:ring-ring"
                  />
                  <p className="text-xs text-muted-foreground">
                    Leave empty to use the built-in default prompt. Changes apply to the next title generation.
                  </p>
                </div>
              </div>
            </section>

            {/* Codex CLI configuration */}
            <section className="space-y-4">
              <div className="flex items-center gap-2">
                <Sparkles className="h-5 w-5 text-muted-foreground" />
                <h3 className="text-lg font-semibold">Codex CLI</h3>
              </div>
              <div className="rounded-lg border border-border bg-card p-3">
                <div className="flex items-center justify-between">
                  <div>
                    <p className="text-sm font-medium text-foreground">
                      Default execution profile
                    </p>
                    <p className="mt-0.5 text-xs text-muted-foreground">
                      AI tasks run with GPT-5.6 Sol at high reasoning effort in an ephemeral, read-only session.
                    </p>
                  </div>
                  <code className="rounded bg-muted px-2 py-1 text-xs text-foreground">
                    SOL · HIGH
                  </code>
                </div>
              </div>
            </section>
          </>
        )}

        {activeTab === "advanced" && (
          <>
            {/* Cache Section */}
            <section className="space-y-4">
              <div className="flex items-center gap-2">
                <Timer className="h-5 w-5 text-muted-foreground" />
                <h3 className="text-lg font-semibold">Cache & Refresh</h3>
              </div>

              <div className="rounded-lg border border-border bg-card p-3 space-y-4">
                <div className="flex items-center justify-between">
                  <div>
                    <p className="text-sm font-medium text-foreground">
                      Cache expiry
                    </p>
                    <p className="mt-0.5 text-xs text-muted-foreground">
                      Data is served from cache unless you click Refresh. Pages will
                      re-fetch from GitHub after this period.
                    </p>
                  </div>
                  <div className="flex items-center gap-2">
                    <input
                      type="number"
                      min={1}
                      max={60}
                      value={cacheTTLMinutes}
                      onChange={(e) => {
                        const val = parseInt(e.target.value, 10);
                        if (!isNaN(val)) setCacheTTL(val);
                      }}
                      className="w-16 rounded-md border border-input bg-background px-2 py-1 text-right text-sm text-foreground focus:outline-none focus:ring-2 focus:ring-ring"
                    />
                    <span className="text-sm text-muted-foreground">min</span>
                  </div>
                </div>

                <div className="flex items-center justify-between border-t border-border pt-4">
                  <div>
                    <p className="text-sm font-medium text-foreground">
                      PR detail refresh interval
                    </p>
                    <p className="mt-0.5 text-xs text-muted-foreground">
                      How often the PR detail page auto-refreshes data from GitHub.
                    </p>
                  </div>
                  <div className="flex items-center gap-2">
                    <input
                      type="number"
                      min={10}
                      max={300}
                      value={prRefreshIntervalSeconds}
                      onChange={(e) => {
                        const val = parseInt(e.target.value, 10);
                        if (!isNaN(val)) setPRRefreshInterval(val);
                      }}
                      className="w-16 rounded-md border border-input bg-background px-2 py-1 text-right text-sm text-foreground focus:outline-none focus:ring-2 focus:ring-ring"
                    />
                    <span className="text-sm text-muted-foreground">sec</span>
                  </div>
                </div>

                <div className="flex items-center justify-between border-t border-border pt-4">
                  <div>
                    <p className="text-sm font-medium text-foreground">
                      Poll interval
                    </p>
                    <p className="mt-0.5 text-xs text-muted-foreground">
                      How often the background poller fetches new data from GitHub.
                    </p>
                  </div>
                  <div className="flex items-center gap-2">
                    <input
                      type="number"
                      min={1}
                      max={60}
                      value={pollIntervalMinutes}
                      onChange={(e) => {
                        const val = parseInt(e.target.value, 10);
                        if (!isNaN(val)) setPollInterval(val);
                      }}
                      className="w-16 rounded-md border border-input bg-background px-2 py-1 text-right text-sm text-foreground focus:outline-none focus:ring-2 focus:ring-ring"
                    />
                    <span className="text-sm text-muted-foreground">min</span>
                  </div>
                </div>
              </div>
            </section>
          </>
        )}
      </div>
    </div>
  );
}
