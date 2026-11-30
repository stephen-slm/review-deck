import { useEffect, useMemo } from "react";
import { NavLink } from "react-router-dom";
import {
  GitPullRequest,
  Eye,
  AlertTriangle,
  Settings,
} from "lucide-react";
import { WindowToggleMaximise } from "../../../wailsjs/runtime/runtime";
import { cn } from "@/lib/utils";
import { useAuthStore } from "@/stores/authStore";
import { usePRStore } from "@/stores/prStore";
import { useFlagStore } from "@/stores/flagStore";
import { useSettingsStore } from "@/stores/settingsStore";
import { isDirectReviewRequest } from "@/lib/reviewRequests";

interface NavItem {
  to: string;
  label: string;
  icon: typeof GitPullRequest;
  badgeKey?: "myPRs" | "reviews" | "flagged";
}

const navItems: NavItem[] = [
  { to: "/my-prs", label: "My PRs", icon: GitPullRequest, badgeKey: "myPRs" },
  {
    to: "/review-requests",
    label: "Reviews",
    icon: Eye,
    badgeKey: "reviews",
  },
  { to: "/flagged", label: "Flagged", icon: AlertTriangle, badgeKey: "flagged" },
  { to: "/global-settings", label: "Settings", icon: Settings },
];

export function Sidebar() {
  // Narrow selectors — only re-render when the specific value changes.
  const isAuthenticated = useAuthStore((s) => s.isAuthenticated);
  const user = useAuthStore((s) => s.user);
  const myPRsCount = usePRStore((s) => s.pages.myPRs.totalCount || s.pages.myPRs.items.length);
  const reviewRequestItems = usePRStore((s) => s.pages.reviewRequests.items);
  const directReviewRequestItems = usePRStore((s) => s.pages.directReviewRequests.items);
  const reviewedByMeItems = usePRStore((s) => s.pages.reviewedByMe.items);
  const reviewsJustMe = useSettingsStore((s) => s.reviewsJustMe);

  const isFlagged = useFlagStore((s) => s.isFlagged);
  const flagRules = useFlagStore((s) => s.rules);
  const flaggedCount = useMemo(() => {
    const seen = new Set<string>();
    const merged = [...reviewRequestItems, ...directReviewRequestItems, ...(reviewedByMeItems || [])];
    let count = 0;
    for (const pr of merged) {
      if (seen.has(pr.nodeId)) continue;
      seen.add(pr.nodeId);
      if (isFlagged(pr)) count++;
    }
    return count;
  }, [reviewRequestItems, directReviewRequestItems, reviewedByMeItems, isFlagged, flagRules]);

  const reviewsCount = useMemo(() => {
    const seen = new Set<string>();
    const login = user?.login;
    let count = 0;
    for (const pr of (reviewsJustMe ? directReviewRequestItems : reviewRequestItems)) {
      if (reviewsJustMe && !isDirectReviewRequest(pr, login)) continue;
      if (!seen.has(pr.nodeId)) { seen.add(pr.nodeId); count++; }
    }
    for (const pr of (reviewsJustMe ? [] : reviewedByMeItems)) {
      if (seen.has(pr.nodeId)) continue;
      if (login && pr.author === login) continue;
      if (reviewsJustMe && !isDirectReviewRequest(pr, login)) continue;
      seen.add(pr.nodeId);
      count++;
    }
    return count;
  }, [reviewRequestItems, directReviewRequestItems, reviewedByMeItems, user?.login, reviewsJustMe]);

  const badgeCounts: Record<string, number> = {
    myPRs: myPRsCount,
    reviews: reviewsCount,
    flagged: flaggedCount,
  };

  useEffect(() => {
    const { checkAuth } = useAuthStore.getState();
    checkAuth();
  }, []);

  return (
    <aside className="flex h-full w-56 flex-col border-r border-border bg-card">
      {/* macOS titlebar spacer — drag region that sits behind the traffic lights */}
      <div className="wails-drag h-[38px] shrink-0" />
      <div
        className="flex h-10 shrink-0 items-center border-b border-border px-4"
        onDoubleClick={() => WindowToggleMaximise()}
      >
        <h1 className="text-lg font-semibold text-foreground">Review Deck</h1>
      </div>

      <nav className="flex-1 space-y-1 p-1.5">
        {navItems.map((item, idx) => {
          const count = item.badgeKey ? badgeCounts[item.badgeKey] : 0;
          return (
            <NavLink
              key={item.to}
              to={item.to}
              className={({ isActive }) =>
                cn(
                  "flex items-center gap-2 rounded-md px-2.5 py-1.5 text-sm font-medium transition-colors",
                  isActive
                    ? "bg-accent text-accent-foreground"
                    : "text-muted-foreground hover:bg-accent hover:text-accent-foreground"
                )
              }
            >
              <item.icon className="h-4 w-4" />
              <span className="flex-1">{item.label}</span>
              {isAuthenticated && count > 0 && (
                <span
                  className={cn(
                    "rounded-full px-1.5 py-0.5 text-[10px] font-semibold leading-none",
                    item.badgeKey === "flagged"
                      ? "bg-red-100 text-red-700 dark:bg-red-500/20 dark:text-red-400"
                      : item.badgeKey === "reviews"
                        ? "bg-amber-100 text-amber-700 dark:bg-amber-500/20 dark:text-amber-400"
                        : "bg-secondary text-secondary-foreground"
                  )}
                >
                  {count}
                </span>
              )}
              <kbd className="rounded bg-muted px-1 py-0.5 font-mono text-[10px] text-muted-foreground/60">
                {"\u2318"}{idx + 1}
              </kbd>
            </NavLink>
          );
        })}
      </nav>
      <div className="border-t border-border p-2">
        {isAuthenticated && user ? (
          <div className="flex items-center gap-2">
            {user.avatarUrl ? (
              <img
                src={user.avatarUrl}
                alt={user.login}
                className="h-6 w-6 rounded-full"
              />
            ) : (
              <div className="flex h-6 w-6 items-center justify-center rounded-full bg-accent text-xs font-medium">
                {user.login[0]?.toUpperCase()}
              </div>
            )}
            <span className="flex-1 truncate text-xs text-muted-foreground">
              {user.login}
            </span>
            <NavLink
              to="/global-settings"
              className={({ isActive }) =>
                `rounded-md p-1 transition-colors ${
                  isActive
                    ? "bg-accent text-accent-foreground"
                    : "text-muted-foreground hover:bg-accent hover:text-accent-foreground"
                }`
              }
              title="Global Settings"
            >
              <Settings className="h-4 w-4" />
            </NavLink>
          </div>
        ) : (
          <p className="text-xs text-muted-foreground">Not connected</p>
        )}
      </div>
    </aside>
  );
}
