"use client";

// ═══════════════════════════════════════════════════════════════
// SHINOBI — Makimono MR Hooks (Phase 26B)
// SWR cache hooks + React 19 useOptimistic for instant UI
// ═══════════════════════════════════════════════════════════════

import {
  useCallback,
  useEffect,
  useOptimistic,
  useState,
  useTransition,
} from "react";
import {
  type MrDetail,
  type MrStatus,
  type MrVerdict,
  type MergeStrategy,
  type MrDiffResponse,
  listMergeRequests,
  getMergeRequest,
  reviewMergeRequest,
  mergeMergeRequest,
  closeMergeRequest,
  getMergeRequestDiff,
} from "@/lib/mr-api";
import { CacheTTL, invalidateCacheByPrefix } from "@/lib/cache";
import { useCachedResource, type CachedResource } from "@/hooks/use-cached-resource";

// ── Generic SWR hook — Phase D3 : délègue à useCachedResource ─────
// La clé de cache sérialise tous les paramètres du fetcher (plus de tableau deps).

function useMrApi<T>(
  cacheKey: string | null,
  fetcher: () => Promise<T>,
  ttlMs: number = CacheTTL.MEDIUM,
  autoRefreshMs?: number,
): CachedResource<T> {
  return useCachedResource(cacheKey, fetcher, { ttlMs, autoRefreshMs });
}

// ── Specialized MR Hooks ─────────────────────────────────────

/** List MRs with status filter — SHORT cache + auto-refresh 15s. */
export function useMergeRequests(
  owner: string,
  repo: string,
  status?: MrStatus,
  limit = 30,
  offset = 0,
) {
  const state = useMrApi(
    `mrs:${owner}:${repo}:${status ?? "all"}:${limit}:${offset}`,
    () => listMergeRequests(owner, repo, status, limit, offset),
    CacheTTL.SHORT,
    15_000,
  );
  const { refetch } = state;

  // Refetch on custom event (after MR creation/mutation)
  useEffect(() => {
    const onMrChanged = () => {
      invalidateCacheByPrefix(`mrs:${owner}:${repo}:`);
      refetch();
    };
    window.addEventListener("shinobi:mr-changed", onMrChanged);
    return () => window.removeEventListener("shinobi:mr-changed", onMrChanged);
  }, [refetch, owner, repo]);

  return state;
}

/** Emit event to trigger MR list refetch globally. */
export function emitMrChanged() {
  window.dispatchEvent(new CustomEvent("shinobi:mr-changed"));
}

/** MR Detail — SHORT cache + polling 30s for conflict detection. */
export function useMergeRequestDetail(owner: string, repo: string, number: number) {
  return useMrApi<MrDetail>(
    `mr:${owner}:${repo}:${number}`,
    () => getMergeRequest(owner, repo, number),
    CacheTTL.SHORT,
    30_000,
  );
}

/** MR Diff — LONG cache (immutable once fetched). */
export function useMergeRequestDiff(owner: string, repo: string, number: number) {
  return useMrApi<MrDiffResponse>(
    `mr-diff:${owner}:${repo}:${number}`,
    () => getMergeRequestDiff(owner, repo, number),
    CacheTTL.LONG,
  );
}

// ── Optimistic MR Actions (React 19) ─────────────────────────

type OptimisticAction =
  | { type: "merge" }
  | { type: "close" }
  | { type: "review"; verdict: MrVerdict; reviewerId: string };

function optimisticReducer(
  state: MrDetail,
  action: OptimisticAction,
): MrDetail {
  const now = new Date().toISOString();
  switch (action.type) {
    case "merge":
      return {
        ...state,
        status: "merged" as MrStatus,
        merged_at: now,
        updated_at: now,
      };
    case "close":
      return {
        ...state,
        status: "closed" as MrStatus,
        closed_at: now,
        updated_at: now,
      };
    case "review":
      return {
        ...state,
        reviews: [
          ...state.reviews,
          {
            id: `optimistic-${Date.now()}`,
            reviewer_id: action.reviewerId,
            verdict: action.verdict,
            body: null,
            created_at: now,
          },
        ],
        updated_at: now,
      };
  }
}

export interface OptimisticMrActions {
  /** Current MR state (possibly optimistic). */
  optimisticDetail: MrDetail;
  /** Whether a mutation is in flight. */
  isPending: boolean;
  /** Merge the MR (instant UI update + server call).
   *  Phase 43-D — `bypass` : contourner les protections (owner). */
  doMerge: (strategy: MergeStrategy, bypass?: boolean) => Promise<boolean>;
  /** Close the MR (instant UI update + server call). */
  doClose: () => Promise<boolean>;
  /** Submit a review (instant UI update + server call). */
  doReview: (verdict: MrVerdict, body?: string) => Promise<boolean>;
  /** Error message from last failed action, if any. */
  lastError: string | null;
}

/**
 * React 19 `useOptimistic` hook for MR mutations.
 *
 * - Updates UI INSTANTLY on merge/close/review
 * - Disables all action buttons while mutation is in-flight (anti-double-click)
 * - Rolls back automatically if the server call fails
 * - Shows toast-style error on failure
 */
export function useOptimisticMrActions(
  owner: string,
  repo: string,
  detail: MrDetail | null,
  onMutated: () => void,
): OptimisticMrActions {
  const [isPending, startTransition] = useTransition();
  const [lastError, setLastError] = useState<string | null>(null);

  // Fallback detail for when data isn't loaded yet
  const safeDetail = detail ?? {
    id: "",
    number: 0,
    title: "",
    description: null,
    source_branch: "",
    target_branch: "",
    status: "open" as MrStatus,
    author_id: "",
    merged_by: null,
    merged_at: null,
    closed_at: null,
    created_at: "",
    updated_at: "",
    has_conflicts: false,
    reviews: [],
    events: [],
  };

  const [optimisticDetail, addOptimistic] = useOptimistic<MrDetail, OptimisticAction>(
    safeDetail,
    optimisticReducer,
  );

  const doMerge = useCallback(
    async (strategy: MergeStrategy, bypass = false): Promise<boolean> => {
      setLastError(null);
      let success = false;
      startTransition(async () => {
        addOptimistic({ type: "merge" });
        try {
          await mergeMergeRequest(owner, repo, safeDetail.number, strategy, bypass);
          success = true;
          // Invalidate cache + refetch real data
          invalidateCacheByPrefix(`mr:${owner}:${repo}:`);
          invalidateCacheByPrefix(`mrs:${owner}:${repo}:`);
          emitMrChanged();
          onMutated();
        } catch (err) {
          setLastError(
            err instanceof Error ? err.message : "Merge échoué — veuillez réessayer"
          );
        }
      });
      return success;
    },
    [owner, repo, safeDetail.number, addOptimistic, onMutated],
  );

  const doClose = useCallback(async (): Promise<boolean> => {
    setLastError(null);
    let success = false;
    startTransition(async () => {
      addOptimistic({ type: "close" });
      try {
        await closeMergeRequest(owner, repo, safeDetail.number);
        success = true;
        invalidateCacheByPrefix(`mr:${owner}:${repo}:`);
        invalidateCacheByPrefix(`mrs:${owner}:${repo}:`);
        emitMrChanged();
        onMutated();
      } catch (err) {
        setLastError(
          err instanceof Error ? err.message : "Fermeture échouée — veuillez réessayer"
        );
      }
    });
    return success;
  }, [owner, repo, safeDetail.number, addOptimistic, onMutated]);

  const doReview = useCallback(
    async (verdict: MrVerdict, body?: string): Promise<boolean> => {
      setLastError(null);
      let success = false;
      startTransition(async () => {
        addOptimistic({ type: "review", verdict, reviewerId: "pending" });
        try {
          await reviewMergeRequest(owner, repo, safeDetail.number, { verdict, body });
          success = true;
          invalidateCacheByPrefix(`mr:${owner}:${repo}:`);
          onMutated();
        } catch (err) {
          setLastError(
            err instanceof Error ? err.message : "Review échouée — veuillez réessayer"
          );
        }
      });
      return success;
    },
    [owner, repo, safeDetail.number, addOptimistic, onMutated],
  );

  return { optimisticDetail, isPending, doMerge, doClose, doReview, lastError };
}
