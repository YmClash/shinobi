"use client";

// ═══════════════════════════════════════════════════════════════
// SHINOBI — Federation Hooks (Phase 31)
// SWR-cached hooks for federation data with asymmetric TTLs
// ═══════════════════════════════════════════════════════════════

import {
  getFederationOutbox,
  getFederationFollowers,
  getInboxActivities,
  getNodeInfo,
  type APOrderedCollection,
  type InboxActivitiesResponse,
  type NodeInfoResponse,
} from "@/lib/federation-api";
import { CacheTTL } from "@/lib/cache";
import { useCachedResource, type CachedResource } from "@/hooks/use-cached-resource";
import { useAuth } from "@/hooks/use-auth";
import { getToken } from "@/lib/auth";

// ── Generic SWR hook — Phase D3 : délègue à useCachedResource ─────
// La clé de cache sérialise tous les paramètres du fetcher (plus de tableau deps).

function useFedApi<T>(
  cacheKey: string | null,
  fetcher: () => Promise<T>,
  ttlMs: number = CacheTTL.MEDIUM,
  autoRefreshMs?: number,
): CachedResource<T> {
  return useCachedResource(cacheKey, fetcher, { ttlMs, autoRefreshMs });
}

// ── Federation-specific hooks ────────────────────────────────

/**
 * Outbox ActivityPub — SHORT cache, auto-refresh 30s.
 * Public endpoint, no auth needed.
 */
export function useFederationOutbox(handle: string | null) {
  return useFedApi<APOrderedCollection>(
    handle ? `fed:outbox:${handle}` : null,
    () => getFederationOutbox(handle ?? ""),
    CacheTTL.SHORT,
    30_000,
  );
}

/**
 * Followers ActivityPub — MEDIUM cache, auto-refresh 60s.
 * Public endpoint, no auth needed.
 */
export function useFederationFollowers(handle: string | null) {
  return useFedApi<APOrderedCollection>(
    handle ? `fed:followers:${handle}` : null,
    () => getFederationFollowers(handle ?? ""),
    CacheTTL.MEDIUM,
    60_000,
  );
}

/**
 * Inbox Activities — SHORT cache, auto-refresh 15s.
 * 🔒 Private: requires JWT. Returns null data if no token.
 */
export function useInboxActivities(handle: string | null, limit = 50) {
  const { user } = useAuth();
  const token = getToken();
  const hasAuth = !!user && !!token;

  return useFedApi<InboxActivitiesResponse>(
    // La clé inclut le handle et la limite ; null = pas d'auth → aucun fetch.
    hasAuth && handle
      ? `fed:inbox:${handle}:${limit}`
      : null,
    () => getInboxActivities(handle ?? "", token ?? "", limit),
    CacheTTL.SHORT,
    15_000,
  );
}

/**
 * NodeInfo 2.1 — LONG cache (instance metadata changes very rarely).
 */
export function useNodeInfo() {
  return useFedApi<NodeInfoResponse>(
    "fed:nodeinfo",
    () => getNodeInfo(),
    CacheTTL.LONG,
  );
}

/**
 * Aggregated federation stats for the overview cards.
 */
export interface FederationStats {
  outboxCount: number;
  inboxCount: number;
  followersCount: number;
  softwareVersion: string;
  protocols: string[];
}

export function useFederationStats(handle: string | null): {
  stats: FederationStats;
  loading: boolean;
} {
  const { data: outbox, loading: outLoading } = useFederationOutbox(handle);
  const { data: followers, loading: folLoading } =
    useFederationFollowers(handle);
  const { data: inbox, loading: inLoading } = useInboxActivities(handle);
  const { data: nodeInfo, loading: niLoading } = useNodeInfo();

  const stats: FederationStats = {
    outboxCount: outbox?.totalItems ?? 0,
    inboxCount: inbox?.totalItems ?? 0,
    followersCount: followers?.totalItems ?? 0,
    softwareVersion: nodeInfo?.software?.version ?? "—",
    protocols: nodeInfo?.protocols ?? [],
  };

  return {
    stats,
    loading: outLoading || folLoading || inLoading || niLoading,
  };
}
