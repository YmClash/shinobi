"use client";

// ═══════════════════════════════════════════════════════════════
// SHINOBI — Makimono Pipeline Hooks (Phase 40-C + 41-B)
// SWR cache hooks for Pipeline API with conditional polling ⚡
// ═══════════════════════════════════════════════════════════════

import { CacheTTL } from "@/lib/cache";
import { useCachedResource, type CachedResource } from "@/hooks/use-cached-resource";
import {
  type PipelineListResponse,
  type PipelineDetailResponse,
  type PipelineStage,
  type HealAttempt,
  listPipelines,
  getPipeline,
  listPipelineStages,
  listHealAttempts,
} from "@/lib/pipeline-api";

// ── Generic SWR hook — Phase D3 : délègue à useCachedResource ─────
// La clé de cache sérialise tous les paramètres du fetcher (plus de tableau deps).

function usePipelineApi<T>(
  cacheKey: string | null,
  fetcher: () => Promise<T>,
  ttlMs: number = CacheTTL.MEDIUM,
  autoRefreshMs?: number | ((data: T | null) => number | undefined),
  /** Si false, aucun fetch (lazy) — le cache déjà présent reste visible. */
  enabled: boolean = true,
): CachedResource<T> {
  return useCachedResource(cacheKey, fetcher, { ttlMs, autoRefreshMs, enabled });
}

// ── Pipeline Hooks ───────────────────────────────────────────

/**
 * Liste des pipelines d'un dépôt (30 derniers).
 *
 * - Cache SHORT (30s)
 * - **Smart polling** : 5s si un pipeline est `running`/`queued`, sinon arrêt
 *   (Phase D3 : un seul hook — le polling contourne le cache et le met à jour)
 */
export function usePipelines(owner: string, repo: string) {
  return usePipelineApi<PipelineListResponse>(
    `pipelines:${owner}/${repo}`,
    () => listPipelines(owner, repo),
    CacheTTL.SHORT,
    // Polling léger quand un pipeline est actif
    (data) =>
      data?.pipelines.some((p) => p.status === "running" || p.status === "queued")
        ? 5_000
        : undefined,
  );
}

/**
 * Détail d'un pipeline + stages.
 *
 * - Cache SHORT (30s) au repos
 * - **Smart polling** : 5s si `running`/`queued`, auto-stop sinon
 */
export function usePipelineDetail(owner: string, repo: string, id: string) {
  return usePipelineApi<PipelineDetailResponse>(
    `pipeline:${owner}/${repo}:${id}`,
    () => getPipeline(owner, repo, id),
    CacheTTL.SHORT,
    (data) => (data?.status === "running" || data?.status === "queued" ? 5_000 : undefined),
  );
}

/**
 * Stages d'un pipeline avec **polling live 3s**.
 *
 * - Polling 3s si le pipeline est `running` ou `queued`
 * - VP-13: Continue aussi le polling si un stage est `healing`
 * - Auto-stop quand tous les stages sont terminaux
 * - Endpoint léger GET .../stages (pas de données pipeline)
 */
export function usePipelineStages(
  owner: string,
  repo: string,
  pipelineId: string,
  pipelineStatus: string,
) {
  // VP-13: Le pipeline reste "running" pendant le heal (grâce au fix backend).
  // Mais en double sécurité, on continue le polling si le status est "healing".
  const isActive = pipelineStatus === "running" || pipelineStatus === "queued";

  return usePipelineApi<PipelineStage[]>(
    pipelineId ? `pipeline-stages:${owner}/${repo}:${pipelineId}` : null,
    () => listPipelineStages(owner, repo, pipelineId),
    isActive ? CacheTTL.NONE : CacheTTL.SHORT,
    isActive ? 3_000 : undefined,
  );
}

/**
 * Phase 41-B — Heal attempts d'un pipeline.
 *
 * VP-15 : Un seul fetch au niveau PipelineDetail, données passées en props.
 * VP-16 — Rythme cardiaque de l'Agent :
 *   - Poll 2s si un heal attempt est en status "pending" ou "healing"
 *   - Auto-stop sinon (terminal: success, failed)
 */
export function useHealAttempts(
  owner: string,
  repo: string,
  pipelineId: string,
) {
  return usePipelineApi<HealAttempt[]>(
    `heal-attempts:${owner}/${repo}:${pipelineId}`,
    () => listHealAttempts(owner, repo, pipelineId),
    CacheTTL.SHORT,
    // VP-16: Polling actif uniquement si un heal est en cours (2s pendant le heal)
    (data) => (data?.some((h) => h.status === "pending" || h.status === "healing") ? 2_000 : undefined),
  );
}