import { useEffect } from "react";
import { BrowserRouter, Routes, Route, Navigate } from "react-router-dom";
import { Sidebar } from "./components/layout/Sidebar";
import { ToastProvider } from "./components/ui/Toast";
import { MyPRsPage } from "./pages/MyPRsPage";
import { ReviewRequestsPage } from "./pages/ReviewRequestsPage";
import { GlobalSettingsPage } from "./pages/GlobalSettingsPage";
import { FlaggedPRsPage } from "./pages/FlaggedPRsPage";
import { PRDetailPage } from "./pages/PRDetailPage";
import { OnboardingPage } from "./pages/OnboardingPage";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { ShortcutHintBar } from "./components/layout/ShortcutHintBar";
import { CommandPalette } from "./components/layout/CommandPalette";
import { DebugPanel } from "./components/layout/DebugPanel";
import { usePollerEvents } from "./hooks/usePollerEvents";
import { useVimNavigation } from "./hooks/useVimNavigation";
import { useWindowFocus } from "./hooks/useWindowFocus";
import { usePRStore } from "./stores/prStore";
import { useSettingsStore } from "./stores/settingsStore";
import { useFlagStore } from "./stores/flagStore";
import { useRepoStore } from "./stores/repoStore";
import { useAuthStore } from "./stores/authStore";


function AppContent() {
  const { isAuthenticated } = useAuthStore();
  // Listen for backend debug log events.
  usePollerEvents();
  // Global VIM-style keyboard navigation.
  useVimNavigation();
  // Re-focus webview content when the native window regains focus (fixes
  // vim keys breaking after Cmd+Tab in production Wails builds on macOS).
  useWindowFocus();

  // Hydrate persisted settings and cache timestamps on startup.
  useEffect(() => {
    usePRStore.getState().loadCacheTimestamps();
    usePRStore.getState().loadHiddenPRs();
    useSettingsStore.getState().loadPRRefreshInterval();
    useSettingsStore.getState().loadPRSizeThresholds();
    useSettingsStore.getState().loadReviewTemplates();
    useSettingsStore.getState().loadPRPageSize();
    // Load global filter settings.
    useSettingsStore.getState().loadFilterBots();
    useSettingsStore.getState().loadHideStackedPRs();
    useSettingsStore.getState().loadHideDraftPRs();
    useSettingsStore.getState().loadReviewsJustMe();
    useSettingsStore.getState().loadFilteredCommentUsers();
    useSettingsStore.getState().loadFilteredReviewUsers();
    // Load repos for onboarding check.
    useRepoStore.getState().loadRepos();
    // Load global flag rules.
    useFlagStore.getState().loadRules("");
    // Load orgs then teams + priorities so PR grouping and priority sorting work on initial load.
    useSettingsStore.getState().loadOrgs().then(() => {
      useSettingsStore.getState().loadAllTeams();
      useSettingsStore.getState().loadAllPriorities();
    });
  }, []);

  const showOnboarding = !isAuthenticated;

  return (
    <div className="flex h-screen w-screen overflow-hidden bg-background">
      <Sidebar />
      <main className="flex flex-1 flex-col overflow-hidden">
        {/* macOS titlebar spacer — drag region */}
        <div className="wails-drag h-[38px] shrink-0" />
        <div id="scroll-region" className="flex-1 overflow-auto p-4">
          <Routes>
            <Route
              path="/"
              element={
                <Navigate to={showOnboarding ? "/onboarding" : "/my-prs"} replace />
              }
            />
            <Route path="/onboarding" element={<OnboardingPage />} />
            <Route path="/my-prs" element={<MyPRsPage />} />
            <Route
              path="/review-requests"
              element={<ReviewRequestsPage />}
            />
            <Route path="/reviewed" element={<Navigate to="/review-requests" replace />} />
            <Route path="/flagged" element={<FlaggedPRsPage />} />
            <Route path="/settings" element={<Navigate to="/global-settings" replace />} />
            <Route path="/global-settings" element={<GlobalSettingsPage />} />
            <Route path="/pr/:nodeId" element={<ErrorBoundary label="PR Detail"><PRDetailPage /></ErrorBoundary>} />
          </Routes>
        </div>
        <ShortcutHintBar />
        <CommandPalette />
        <DebugPanel />
        {/* Persistent hint indicator */}
        <div className="flex shrink-0 items-center justify-between border-t border-border px-3 py-1">
          <span className="font-mono text-[10px] text-muted-foreground/40">{__COMMIT_HASH__}</span>
          <div className="flex items-center gap-3">
            <span className="text-[10px] text-muted-foreground/50">
              <kbd className="rounded bg-muted px-1 py-0.5 font-mono text-[10px] text-muted-foreground/60">{navigator.platform.includes("Mac") ? "\u2318" : "Ctrl+"}K</kbd> command palette
            </span>
            <span className="text-[10px] text-muted-foreground/50">
              <kbd className="rounded bg-muted px-1 py-0.5 font-mono text-[10px] text-muted-foreground/60">?</kbd> shortcuts
            </span>
          </div>
        </div>
      </main>
    </div>
  );
}

export default function App() {
  return (
    <ToastProvider>
      {/* Disable React Router v7's default startTransition wrapping for route
          changes.  With transitions enabled, deferred Zustand store writes
          (setTimeout(0) from poller/vim hooks) are treated as "urgent" updates
          that interrupt the in-progress transition.  Each interruption forces a
          synchronous re-render via useSyncExternalStore tearing detection,
          cascading past React's 50-nested-update limit (error #185) when
          navigating to a PR from a different repo than the selected one. */}
      <BrowserRouter unstable_useTransitions={false}>
        <AppContent />
      </BrowserRouter>
    </ToastProvider>
  );
}
