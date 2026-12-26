"use client";

import { useCallback, useEffect, useState } from "react";
import {
  getHealth,
  getStatus,
  getOperation,
  getChunksByOperation,
  getOperationDiff,
  getDiffContent,
  getIpfsContent,
  getOperationReviews,
  getScoreHistory,
  listOperations,
  listRepositories,
  getRepository,
  semanticSearch,
  type HealthResponse,
  type SystemStatus,
  type Operation,
  type ChunksResponse,
  type DiffResponse,
  type DiffContentResponse,
  type IpfsContentResponse,
  type OperationsResponse,
  type ReviewsResponse,
  type ScoreHistoryResponse,
  type SemanticSearchResponse,
  type RepositoriesResponse,
  type Repository,
} from "@/lib/api";
import { CacheTTL, invalidateCacheByPrefix } from "@/lib/cache";
import { useCachedResource, type CachedResource } from "@/hooks/use-cached-resource";

// ── Generic async hook with SWR cache ────────────────────────

type UseApiState<T> = CachedResource<T>;

/**
 * Hook générique avec cache stale-while-revalidate.
 *
 * - Si les données sont en cache et fraîches (< ttlMs) → retour immédiat, pas de fetch
 * - Si les données sont stale (> ttlMs) → retour immédiat + fetch en arrière-plan
 * - Si aucun cache → fetch normal avec loading=true
 *
 * Phase D3 : délègue à `useCachedResource` — la clé de cache DOIT sérialiser
 * tous les paramètres du fetcher (plus de tableau `deps`) ; `null` désactive.
 *
 * @param cacheKey   Clé unique pour le cache (ex: "/api/v1/repos/system/momo/operations")
 * @param fetcher    Fonction async qui retourne les données
 * @param ttlMs      Durée de fraîcheur du cache en ms (CacheTTL.SHORT, MEDIUM, LONG, NONE)
 * @param autoRefreshMs  Optionnel — polling interval en ms
 */
function useApi<T>(
  cacheKey: string | null,
  fetcher: () => Promise<T>,
  ttlMs: number = CacheTTL.MEDIUM,
  autoRefreshMs?: number,
): UseApiState<T> {
  return useCachedResource(cacheKey, fetcher, { ttlMs, autoRefreshMs });
}

// ── Specialized hooks ────────────────────────────────────────

/** Auto-refreshes every 10 seconds — court TTL 5 s pour coalescer Header + Sidebar */
export function useHealth() {
  return useApi<HealthResponse>("health", () => getHealth(), 5_000, 10_000);
}

/** Auto-refreshes every 10 seconds — no cache (real-time) */
export function useStatus() {
  return useApi<SystemStatus>("status", () => getStatus(), CacheTTL.NONE, 10_000);
}

/** Fetches operations list for a specific repo — SHORT cache */
export function useOperations(repoPrefix: string, limit = 5) {
  return useApi<OperationsResponse>(
    `ops:${repoPrefix}:${limit}`,
    () => listOperations(repoPrefix, limit),
    CacheTTL.SHORT,
  );
}

/** Semantic search with debounce — no cache (query-dependent) */
export function useSemanticSearch(
  query: string,
  limit = 10,
  threshold = 0.3,
) {
  // Phase D3 — état dérivé : le résultat est associé à SA requête.
  const searchKey = query && query.trim().length >= 2 ? `${query}\u0000${limit}\u0000${threshold}` : null;
  const [result, setResult] = useState<{
    key: string;
    data: SemanticSearchResponse | null;
    error: string | null;
  } | null>(null);
  const [clearedKey, setClearedKey] = useState<string | null>(null);

  useEffect(() => {
    if (searchKey === null) return;
    let cancelled = false;
    const timeout = setTimeout(() => {
      semanticSearch(query, limit, threshold).then(
        (data) => {
          if (!cancelled) setResult({ key: searchKey, data, error: null });
        },
        (err: unknown) => {
          if (!cancelled) {
            setResult((prev) => ({
              key: searchKey,
              data: prev?.data ?? null,
              error: err instanceof Error ? err.message : "Search failed",
            }));
          }
        },
      );
    }, 400);

    return () => {
      cancelled = true;
      clearTimeout(timeout);
    };
  }, [searchKey, query, limit, threshold]);

  const clear = useCallback(() => setClearedKey(searchKey), [searchKey]);

  const visible = searchKey !== null && searchKey !== clearedKey;
  // Les derniers résultats restent affichés pendant la frappe (debounce).
  const data = visible ? (result?.data ?? null) : null;
  const error = visible && result?.key === searchKey ? result.error : null;
  const loading = visible && result?.key !== searchKey;

  return { data, error, loading, clear };
}
/** Fetches a single operation by ID — LONG cache (immutable) */
export function useOperation(repoPrefix: string, id: string) {
  return useApi<Operation>(
    `op:${repoPrefix}:${id}`,
    () => getOperation(repoPrefix, id),
    CacheTTL.LONG,
  );
}

/** Fetches chunks for an operation — LONG cache (immutable after indexing) */
export function useOperationChunks(repoPrefix: string, id: string) {
  return useApi<ChunksResponse>(
    `chunks:${repoPrefix}:${id}`,
    () => getChunksByOperation(repoPrefix, id),
    CacheTTL.LONG,
  );
}

/** Fetches diff for an operation — LONG cache (immutable) */
export function useOperationDiff(repoPrefix: string, id: string) {
  return useApi<DiffResponse>(
    `diff:${repoPrefix}:${id}`,
    () => getOperationDiff(repoPrefix, id),
    CacheTTL.LONG,
  );
}

/** Fetches diff content (line-by-line) for a commit — LONG cache (immutable) */
export function useCommitDiff(repoPrefix: string, id: string) {
  return useApi<DiffContentResponse>(
    `diff-content:${repoPrefix}:${id}`,
    () => getDiffContent(repoPrefix, id),
    CacheTTL.LONG,
  );
}

/** Fetches IPFS content for an operation — LONG cache (immutable via CID) */
export function useIpfsContent(repoPrefix: string, id: string) {
  return useApi<IpfsContentResponse>(
    `ipfs:${repoPrefix}:${id}`,
    () => getIpfsContent(repoPrefix, id),
    CacheTTL.LONG,
  );
}

/** Fetches Oracle reviews for an operation — SHORT cache + auto-poll 5s */
export function useOperationReviews(repoPrefix: string, id: string) {
  return useApi<ReviewsResponse>(
    `reviews:${repoPrefix}:${id}`,
    () => getOperationReviews(repoPrefix, id),
    CacheTTL.SHORT,
    5_000,
  );
}

/** Fetches score history for the sparkline — SHORT cache + auto-refresh 15s */
export function useScoreHistory(limit = 10) {
  return useApi<ScoreHistoryResponse>(
    `scores:${limit}`,
    () => getScoreHistory(limit),
    CacheTTL.SHORT,
    15_000,
  );
}

// ── Repository hooks (Phase 5 — Forge Sociale) ──────────────

/**
 * Fetches repositories owned by an actor handle.
 * - MEDIUM cache (2 min)
 * - Auto-refresh toutes les 30 secondes
 * - Refetch sur visibilitychange (retour onglet)
 * - Refetch sur l'événement custom 'shinobi:repo-created'
 */
export function useRepositories(handle: string | null) {
  const state = useApi<RepositoriesResponse>(
    handle ? `repos:${handle}` : null,
    () => listRepositories(handle ?? ""),
    CacheTTL.MEDIUM,
    30_000, // Auto-refresh 30s
  );
  const { refetch } = state;

  useEffect(() => {
    // Refetch quand l'utilisateur revient sur l'onglet
    const onVisible = () => {
      if (document.visibilityState === "visible") {
        refetch();
      }
    };

    // Refetch quand un nouveau dépôt est créé (depuis n'importe quel composant)
    const onRepoCreated = () => {
      // Invalider le cache repos avant de refetch
      invalidateCacheByPrefix("repos:");
      refetch();
    };

    document.addEventListener("visibilitychange", onVisible);
    window.addEventListener("shinobi:repo-created", onRepoCreated);
    return () => {
      document.removeEventListener("visibilitychange", onVisible);
      window.removeEventListener("shinobi:repo-created", onRepoCreated);
    };
  }, [refetch]);

  return state;
}

/**
 * Émet l'événement 'shinobi:repo-created' pour notifier tous les
 * composants qui écoutent (sidebar, forge page, etc.) de refetch.
 */
export function emitRepoCreated() {
  window.dispatchEvent(new CustomEvent("shinobi:repo-created"));
}

/** Fetches a single repository by owner/name — LONG cache */
export function useRepository(owner: string, repo: string) {
  return useApi<Repository>(
    `repo:${owner}:${repo}`,
    () => getRepository(owner, repo),
    CacheTTL.LONG,
  );
}
