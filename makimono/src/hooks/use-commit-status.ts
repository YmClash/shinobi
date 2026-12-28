"use client";

// ═══════════════════════════════════════════════════════════════
// SHINOBI — Makimono Commit Status Hooks (Phase 39)
// SWR cache hooks for Commit Status API with lazy polling
// ═══════════════════════════════════════════════════════════════

import {
  type CombinedStatus,
  getCombinedStatus,
} from "@/lib/commit-status-api";
import { CacheTTL } from "@/lib/cache";
import { useCachedResource, type CachedResource } from "@/hooks/use-cached-resource";

// ── Generic SWR hook — Phase D3 : délègue à useCachedResource ─────
// La clé de cache sérialise tous les paramètres du fetcher (plus de tableau deps).

function useCommitStatusApi<T>(
  cacheKey: string | null,
  fetcher: () => Promise<T>,
  ttlMs: number = CacheTTL.MEDIUM,
  autoRefreshMs?: number | ((data: T | null) => number | undefined),
  /** Si false, aucun fetch (lazy) — le cache déjà présent reste visible. */
  enabled: boolean = true,
): CachedResource<T> {
  return useCachedResource(cacheKey, fetcher, { ttlMs, autoRefreshMs, enabled });
}

// ── Commit Status Hooks ──────────────────────────────────────

/**
 * Récupère le statut combiné d'un commit avec **lazy polling**.
 *
 * - Polling actif (10s) UNIQUEMENT quand `state === "pending"`
 * - Pas de polling si le build est déjà vert/rouge (éco-conception)
 * - Le hook ne s'active que si `enabled` est true (lazy — quand le
 *   composant badge est visible dans le viewport)
 *
 * @param owner - Handle du propriétaire du dépôt
 * @param repo - Nom du dépôt
 * @param commitId - SHA du commit
 * @param enabled - Activation du hook (lazy visibility)
 */
export function useCombinedStatus(
  owner: string,
  repo: string,
  commitId: string,
  enabled: boolean = true,
) {
  return useCommitStatusApi<CombinedStatus>(
    `commit-status:${owner}/${repo}:${commitId}`,
    () => getCombinedStatus(owner, repo, commitId),
    CacheTTL.SHORT,
    // Polling intelligent (10s) uniquement si au moins un statut existe ET
    // l'état combiné est "pending" (total_count === 0 renvoie "pending" sans CI).
    (data) => (data && data.total_count > 0 && data.state === "pending" ? 10_000 : undefined),
    enabled,
  );
}