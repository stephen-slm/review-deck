import { useState, useEffect, useCallback, useMemo } from "react";
import { usePRStore, type PageDirection } from "@/stores/prStore";
import { useAuthStore } from "@/stores/authStore";
import { useSettingsStore } from "@/stores/settingsStore";
import { PRTable } from "@/components/pr/PRTable";
import { LastRefreshed } from "@/components/ui/LastRefreshed";
import { RefreshCw, AlertCircle } from "lucide-react";
import {
  GetMyPRsAllReposPage,
  GetMyRecentMergedAllReposPage,
} from "../../wailsjs/go/services/PullRequestService";
import { SetSetting } from "../../wailsjs/go/services/SettingsService";
import { dlog } from "@/lib/debugLog";

type Tab = "open" | "merged";

export function MyPRsPage() {
  const { isAuthenticated } = useAuthStore();
  const { teamsByOrg, loadAllTeams, orgs } = useSettingsStore();

  const {
    pages,
    isLoading,
    lastFetchedAt,
    error,
    setPageSize,
    clearError,
    appendNextPage,
  } = usePRStore();

  const [activeTab, setActiveTabLocal] = useState<Tab>("open");
  const setActiveTab = useCallback((tab: Tab) => {
    setActiveTabLocal(tab);
    SetSetting("my_prs_active_tab", tab).catch(() => {});
  }, []);

  const pgOpen = pages.myPRs;
  const pgMerged = pages.myRecentMerged;
  const loadingOpen = isLoading.myPRs;
  const loadingMerged = isLoading.myRecentMerged;
  const loading = activeTab === "open" ? loadingOpen : loadingMerged;

  const fetchOpenRaw = useCallback(
    async (pageSize: number, cursor: string) => {
      dlog("myPRs:fetchOpenRaw", `pageSize=${pageSize} cursor="${cursor}"`);
      try {
        const result = await GetMyPRsAllReposPage(pageSize, cursor);
        dlog("myPRs:fetchOpenRaw", `OK prs=${(result.pullRequests||[]).length} total=${result.pageInfo.totalCount}`);
        return result;
      } catch (err) {
        dlog("myPRs:fetchOpenRaw", `ERROR: ${err}`);
        throw err;
      }
    },
    [],
  );

  const fetchMergedRaw = useCallback(
    async (pageSize: number, cursor: string) => {
      dlog("myPRs:fetchMergedRaw", `pageSize=${pageSize} cursor="${cursor}"`);
      try {
        const result = await GetMyRecentMergedAllReposPage(14, pageSize, cursor);
        dlog("myPRs:fetchMergedRaw", `OK prs=${(result.pullRequests||[]).length} total=${result.pageInfo.totalCount}`);
        return result;
      } catch (err) {
        dlog("myPRs:fetchMergedRaw", `ERROR: ${err}`);
        throw err;
      }
    },
    [],
  );

  const fetchOpenPage = useCallback(
    async (pageSize: number, cursor: string) => {
      dlog("myPRs:fetchOpenPage", `isAuthenticated=${isAuthenticated} pageSize=${pageSize} cursor="${cursor}"`);
      if (!isAuthenticated) return;
      const page = await fetchOpenRaw(pageSize, cursor);
      const prs = page.pullRequests || [];
      const info = page.pageInfo;
      const now = Date.now();
      dlog("myPRs:fetchOpenPage", `storing ${prs.length} PRs, totalCount=${info.totalCount}`);
      usePRStore.setState((s) => ({
        pages: {
          ...s.pages,
          myPRs: {
            ...s.pages.myPRs,
            items: prs,
            currentPage: 1,
            hasNextPage: info.hasNextPage,
            endCursor: info.endCursor,
            totalCount: info.totalCount,
            cursorStack: [""],
            pageCache: {
              1: { items: prs, pageInfo: info, fetchedAt: now },
            },
          },
        },
        isLoading: { ...s.isLoading, myPRs: false },
        lastFetchedAt: { ...s.lastFetchedAt, myPRs: now },
      }));
    },
    [fetchOpenRaw],
  );

  const fetchMergedPage = useCallback(
    async (pageSize: number, cursor: string) => {
      dlog("myPRs:fetchMergedPage", `pageSize=${pageSize} cursor="${cursor}"`);
      const page = await fetchMergedRaw(pageSize, cursor);
      const prs = page.pullRequests || [];
      const info = page.pageInfo;
      const now = Date.now();
      dlog("myPRs:fetchMergedPage", `storing ${prs.length} PRs, totalCount=${info.totalCount}`);
      usePRStore.setState((s) => ({
        pages: {
          ...s.pages,
          myRecentMerged: {
            ...s.pages.myRecentMerged,
            items: prs,
            currentPage: 1,
            hasNextPage: info.hasNextPage,
            endCursor: info.endCursor,
            totalCount: info.totalCount,
            cursorStack: [""],
            pageCache: {
              1: { items: prs, pageInfo: info, fetchedAt: now },
            },
          },
        },
        isLoading: { ...s.isLoading, myRecentMerged: false },
        lastFetchedAt: { ...s.lastFetchedAt, myRecentMerged: now },
      }));
    },
    [fetchMergedRaw],
  );

  const forceRefresh = useCallback(() => {
    clearError();
    const ps = usePRStore.getState().pages;
    if (activeTab === "open") {
      usePRStore.setState((s) => ({ isLoading: { ...s.isLoading, myPRs: true } }));
      fetchOpenPage(ps.myPRs.pageSize, "").catch(() =>
        usePRStore.setState((s) => ({ isLoading: { ...s.isLoading, myPRs: false } })),
      );
    } else {
      usePRStore.setState((s) => ({ isLoading: { ...s.isLoading, myRecentMerged: true } }));
      fetchMergedPage(ps.myRecentMerged.pageSize, "").catch(() =>
        usePRStore.setState((s) => ({ isLoading: { ...s.isLoading, myRecentMerged: false } })),
      );
    }
  }, [isAuthenticated, activeTab, fetchOpenPage, fetchMergedPage, clearError]);

  // Open tab pagination
  const handlePageChangeOpen = useCallback(
    (direction: PageDirection) => {
      if (!isAuthenticated) return;
      const pg = usePRStore.getState().pages.myPRs;
      const nav = resolveNav(pg, direction);
      if (!nav) return;
      usePRStore.setState((s) => ({ isLoading: { ...s.isLoading, myPRs: true } }));
      fetchOpenRaw(pg.pageSize, nav.cursor)
        .then((page) => {
          const prs = page.pullRequests || [];
          usePRStore.setState((s) => ({
            pages: {
              ...s.pages,
              myPRs: {
                ...s.pages.myPRs,
                items: prs,
                currentPage: nav.newPage,
                cursorStack: nav.newStack,
                hasNextPage: page.pageInfo.hasNextPage,
                endCursor: page.pageInfo.endCursor,
                totalCount: page.pageInfo.totalCount,
                pageCache: {
                  ...s.pages.myPRs.pageCache,
                  [nav.newPage]: { items: prs, pageInfo: page.pageInfo, fetchedAt: Date.now() },
                },
              },
            },
            isLoading: { ...s.isLoading, myPRs: false },
          }));
        })
        .catch(() =>
          usePRStore.setState((s) => ({ isLoading: { ...s.isLoading, myPRs: false } })),
        );
    },
    [isAuthenticated, fetchOpenRaw],
  );

  const handlePageSizeChangeOpen = useCallback(
    (size: number) => {
      setPageSize("myPRs", size, () => {
        if (!isAuthenticated) return Promise.resolve();
        usePRStore.setState((s) => ({ isLoading: { ...s.isLoading, myPRs: true } }));
        return fetchOpenPage(size, "");
      });
    },
    [isAuthenticated, fetchOpenPage, setPageSize],
  );

  // Merged tab pagination
  const handlePageChangeMerged = useCallback(
    (direction: PageDirection) => {
      if (!isAuthenticated) return;
      const pg = usePRStore.getState().pages.myRecentMerged;
      const nav = resolveNav(pg, direction);
      if (!nav) return;
      usePRStore.setState((s) => ({ isLoading: { ...s.isLoading, myRecentMerged: true } }));
      fetchMergedRaw(pg.pageSize, nav.cursor)
        .then((page) => {
          const prs = page.pullRequests || [];
          usePRStore.setState((s) => ({
            pages: {
              ...s.pages,
              myRecentMerged: {
                ...s.pages.myRecentMerged,
                items: prs,
                currentPage: nav.newPage,
                cursorStack: nav.newStack,
                hasNextPage: page.pageInfo.hasNextPage,
                endCursor: page.pageInfo.endCursor,
                totalCount: page.pageInfo.totalCount,
                pageCache: {
                  ...s.pages.myRecentMerged.pageCache,
                  [nav.newPage]: { items: prs, pageInfo: page.pageInfo, fetchedAt: Date.now() },
                },
              },
            },
            isLoading: { ...s.isLoading, myRecentMerged: false },
          }));
        })
        .catch(() =>
          usePRStore.setState((s) => ({ isLoading: { ...s.isLoading, myRecentMerged: false } })),
        );
    },
    [isAuthenticated, fetchMergedRaw],
  );

  const handlePageSizeChangeMerged = useCallback(
    (size: number) => {
      setPageSize("myRecentMerged", size, () => {
        if (!isAuthenticated) return Promise.resolve();
        usePRStore.setState((s) => ({ isLoading: { ...s.isLoading, myRecentMerged: true } }));
        return fetchMergedPage(size, "");
      });
    },
    [isAuthenticated, fetchMergedPage, setPageSize],
  );

  const handleFetchMoreOpen = useCallback(() => {
    if (!isAuthenticated) return;
    appendNextPage("myPRs", (pageSize, cursor) => fetchOpenRaw(pageSize, cursor));
  }, [isAuthenticated, fetchOpenRaw, appendNextPage]);

  const handleFetchMoreMerged = useCallback(() => {
    if (!isAuthenticated) return;
    appendNextPage("myRecentMerged", (pageSize, cursor) => fetchMergedRaw(pageSize, cursor));
  }, [isAuthenticated, fetchMergedRaw, appendNextPage]);

  const handleTabDirect = useCallback((index: number) => {
    const tabs: Tab[] = ["open", "merged"];
    if (index >= 0 && index < tabs.length) setActiveTab(tabs[index]);
  }, []);

  useEffect(() => { loadAllTeams(); }, [loadAllTeams]);
  const viewerTeams = useMemo(
    () => {
      // Collect teams from all orgs.
      const teams: { slug: string; name: string }[] = [];
      for (const org of orgs) {
        for (const t of (teamsByOrg[org] || [])) {
          teams.push({ slug: t.teamSlug, name: t.teamName });
        }
      }
      return teams;
    },
    [teamsByOrg, orgs],
  );

  // Fetch data when repo changes or tab switches
  useEffect(() => {
    dlog("myPRs:effect", `isAuth=${isAuthenticated} tab=${activeTab}`);
    if (!isAuthenticated || !isAuthenticated) {
      dlog("myPRs:effect", `SKIP: isAuthenticated=${isAuthenticated} isAuthenticated=${isAuthenticated}`);
      return;
    }
    if (activeTab === "open") {
      const { lastFetchedAt, cacheTTLMs } = usePRStore.getState();
      const age = Date.now() - lastFetchedAt.myPRs;
      dlog("myPRs:effect", `fetchIfStale myPRs: lastFetched=${lastFetchedAt.myPRs} age=${age}ms ttl=${cacheTTLMs}ms stale=${age >= cacheTTLMs}`);
      usePRStore.getState().fetchIfStale("myPRs", async () => {
        usePRStore.setState((s) => ({ isLoading: { ...s.isLoading, myPRs: true } }));
        await fetchOpenPage(usePRStore.getState().pages.myPRs.pageSize, "");
      }).catch((err) => {
        dlog("myPRs:effect", `fetchIfStale myPRs CATCH: ${err}`);
        usePRStore.setState((s) => ({ isLoading: { ...s.isLoading, myPRs: false } }));
      });
    } else {
      const { lastFetchedAt, cacheTTLMs } = usePRStore.getState();
      const age = Date.now() - lastFetchedAt.myRecentMerged;
      dlog("myPRs:effect", `fetchIfStale myRecentMerged: lastFetched=${lastFetchedAt.myRecentMerged} age=${age}ms ttl=${cacheTTLMs}ms stale=${age >= cacheTTLMs}`);
      usePRStore.getState().fetchIfStale("myRecentMerged", async () => {
        usePRStore.setState((s) => ({ isLoading: { ...s.isLoading, myRecentMerged: true } }));
        await fetchMergedPage(usePRStore.getState().pages.myRecentMerged.pageSize, "");
      }).catch((err) => {
        dlog("myPRs:effect", `fetchIfStale myRecentMerged CATCH: ${err}`);
        usePRStore.setState((s) => ({ isLoading: { ...s.isLoading, myRecentMerged: false } }));
      });
    }
  }, [isAuthenticated, activeTab, fetchOpenPage, fetchMergedPage]);

  if (!isAuthenticated) {
    return (
      <div className="flex h-full items-center justify-center">
        <div className="text-center">
          <AlertCircle className="mx-auto h-10 w-10 text-muted-foreground" />
          <p className="mt-3 text-sm text-muted-foreground">
            Connect your GitHub account in Settings to see your pull requests.
          </p>
        </div>
      </div>
    );
  }

  return (
    <div className="space-y-3">
      <div className="flex items-center justify-between">
        <div>
          <h2 className="text-2xl font-bold tracking-tight">My Pull Requests</h2>
          <p className="mt-1 text-sm text-muted-foreground">
            Pull requests you have authored across all repositories.
          </p>
        </div>
        <div className="flex items-center gap-3">
          <LastRefreshed timestamp={activeTab === "open" ? lastFetchedAt.myPRs : lastFetchedAt.myRecentMerged} />
          <button
            onClick={forceRefresh}
            disabled={loading}
            className="inline-flex items-center gap-1.5 rounded-md border border-border px-3 py-1.5 text-sm text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground disabled:opacity-50"
          >
            <RefreshCw className={`h-3.5 w-3.5 ${loading ? "animate-spin" : ""}`} />
            Refresh
          </button>
        </div>
      </div>

      {error && (
        <div className="flex items-center gap-2 rounded-md border border-destructive/50 bg-destructive/10 px-3 py-2 text-sm text-destructive">
          <AlertCircle className="h-4 w-4 shrink-0" />
          <span>{error}</span>
        </div>
      )}

      {/* Tabs */}
      <div className="flex gap-1 border-b border-border">
        <button
          onClick={() => setActiveTab("open")}
          className={`relative px-3 py-2 text-sm font-medium transition-colors ${
            activeTab === "open"
              ? "text-foreground"
              : "text-muted-foreground hover:text-foreground"
          }`}
        >
          Open
          {pgOpen.totalCount > 0 && (
            <span className="ml-1.5 rounded-full bg-secondary px-1.5 py-0.5 text-xs">
              {pgOpen.totalCount}
            </span>
          )}
          <kbd className="ml-1 rounded bg-muted px-1 py-0.5 font-mono text-[10px] text-muted-foreground/60">
            1
          </kbd>
          {activeTab === "open" && (
            <span className="absolute bottom-0 left-0 right-0 h-0.5 bg-foreground" />
          )}
        </button>
        <button
          onClick={() => setActiveTab("merged")}
          className={`relative px-3 py-2 text-sm font-medium transition-colors ${
            activeTab === "merged"
              ? "text-foreground"
              : "text-muted-foreground hover:text-foreground"
          }`}
        >
          Recently Merged
          {pgMerged.totalCount > 0 && (
            <span className="ml-1.5 rounded-full bg-secondary px-1.5 py-0.5 text-xs">
              {pgMerged.totalCount}
            </span>
          )}
          <kbd className="ml-1 rounded bg-muted px-1 py-0.5 font-mono text-[10px] text-muted-foreground/60">
            2
          </kbd>
          {activeTab === "merged" && (
            <span className="absolute bottom-0 left-0 right-0 h-0.5 bg-foreground" />
          )}
        </button>
      </div>

      {activeTab === "open" ? (
        <PRTable
          data={pgOpen.items}
          isLoading={loadingOpen}
          emptyMessage="No open pull requests found."
          onRefresh={forceRefresh}
          pagination={pgOpen}
          onPageChange={handlePageChangeOpen}
          onPageSizeChange={handlePageSizeChangeOpen}
          onFetchMore={handleFetchMoreOpen}
          onTabDirect={handleTabDirect}
          viewerTeams={viewerTeams}
          onMerge={async (nodeId) => { await usePRStore.getState().mergePR(nodeId, "SQUASH"); forceRefresh(); }}
          groupByRepo={true}
        />
      ) : (
        <PRTable
          data={pgMerged.items}
          isLoading={loadingMerged}
          emptyMessage="No recently merged pull requests."
          onRefresh={forceRefresh}
          pagination={pgMerged}
          onPageChange={handlePageChangeMerged}
          onPageSizeChange={handlePageSizeChangeMerged}
          onFetchMore={handleFetchMoreMerged}
          onTabDirect={handleTabDirect}
          timestampField="mergedAt"
          groupByRepo={true}
        />
      )}
    </div>
  );
}

// Minimal page navigation resolver (same logic as prStore's internal resolveNavigation).
import type { PaginationState } from "@/stores/prStore";

function resolveNav(
  pg: PaginationState,
  direction: PageDirection,
): { cursor: string; newPage: number; newStack: string[] } | null {
  switch (direction) {
    case "first":
      return { cursor: "", newPage: 1, newStack: [""] };
    case "next": {
      if (!pg.hasNextPage) return null;
      const newStack = [...pg.cursorStack, pg.endCursor];
      return { cursor: pg.endCursor, newPage: pg.currentPage + 1, newStack };
    }
    case "prev": {
      if (pg.currentPage <= 1) return null;
      const newStack = pg.cursorStack.slice(0, -1);
      const cursor = newStack[newStack.length - 1] ?? "";
      return { cursor, newPage: pg.currentPage - 1, newStack };
    }
  }
}
