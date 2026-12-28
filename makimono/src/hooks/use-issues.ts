"use client";

// ═══════════════════════════════════════════════════════════════
// SHINOBI — Makimono Issue Hooks (Phase 33)
// SWR cache hooks for Issues/Tickets
// ═══════════════════════════════════════════════════════════════

import {
  type IssueDetail, type IssueStatus, type IssueLabel,
  type IssueListResponse,
  listIssues, getIssue, listLabels,
} from "@/lib/issue-api";
import { CacheTTL, invalidateCacheByPrefix } from "@/lib/cache";
import { useCachedResource, type CachedResource } from "@/hooks/use-cached-resource";

// ── Generic SWR hook — Phase D3 : délègue à useCachedResource ─────
// La clé de cache sérialise tous les paramètres du fetcher (plus de tableau deps).

function useIssueApi<T>(
  cacheKey: string | null,
  fetcher: () => Promise<T>,
  ttlMs: number = CacheTTL.MEDIUM,
  autoRefreshMs?: number,
): CachedResource<T> {
  return useCachedResource(cacheKey, fetcher, { ttlMs, autoRefreshMs });
}

// ── Issue Hooks ──────────────────────────────────────────────

/** List issues with status filter — SHORT cache + auto-refresh 15s. */
export function useIssues(
  owner: string, repo: string,
  status?: IssueStatus, limit = 30, offset = 0,
) {
  const key = `issues:${owner}/${repo}:${status ?? "all"}:${limit}:${offset}`;
  return useIssueApi<IssueListResponse>(
    key,
    () => listIssues(owner, repo, status, limit, offset),
    CacheTTL.SHORT,
    15_000,
  );
}

/** Get issue detail — SHORT cache + auto-refresh 30s. */
export function useIssueDetail(owner: string, repo: string, number: number) {
  const key = `issue-detail:${owner}/${repo}:${number}`;
  return useIssueApi<IssueDetail>(
    key,
    () => getIssue(owner, repo, number),
    CacheTTL.SHORT,
    30_000,
  );
}

/** List labels — MEDIUM cache. */
export function useLabels(owner: string, repo: string) {
  const key = `labels:${owner}/${repo}`;
  return useIssueApi<{ labels: IssueLabel[] }>(
    key,
    () => listLabels(owner, repo),
    CacheTTL.MEDIUM,
  );
}

/** Emit an issue changed event to invalidate caches. */
export function emitIssueChanged(owner: string, repo: string) {
  invalidateCacheByPrefix(`issues:${owner}/${repo}`);
  invalidateCacheByPrefix(`issue-detail:${owner}/${repo}`);
}
