"use client";

// ═══════════════════════════════════════════════════════════════
// SHINOBI — Makimono Webhook Hooks (Phase 34-V4)
// SWR cache hooks for Webhooks + lazy delivery polling
// ═══════════════════════════════════════════════════════════════

import {
  type Webhook, type WebhookDelivery,
  listWebhooks, listDeliveries,
} from "@/lib/webhook-api";
import { CacheTTL, invalidateCacheByPrefix } from "@/lib/cache";
import { useCachedResource, type CachedResource } from "@/hooks/use-cached-resource";

// ── Generic SWR hook — Phase D3 : délègue à useCachedResource ─────
// La clé de cache sérialise tous les paramètres du fetcher (plus de tableau deps).

function useWebhookApi<T>(
  cacheKey: string | null,
  fetcher: () => Promise<T>,
  ttlMs: number = CacheTTL.MEDIUM,
  autoRefreshMs?: number,
  /** Si false, aucun fetch (lazy) — le cache déjà présent reste visible. */
  enabled: boolean = true,
): CachedResource<T> {
  return useCachedResource(cacheKey, fetcher, { ttlMs, autoRefreshMs, enabled });
}

// ── Webhook Hooks ────────────────────────────────────────────

/** List webhooks — SHORT cache + auto-refresh 15s. */
export function useWebhooks(owner: string, repo: string) {
  const key = `webhooks:${owner}/${repo}`;
  return useWebhookApi<Webhook[]>(
    key,
    () => listWebhooks(owner, repo),
    CacheTTL.SHORT,
    15_000,
  );
}

/**
 * List deliveries for a specific webhook — SHORT cache + auto-refresh 10s.
 *
 * **Lazy polling** : le polling ne s'active QUE si `enabled` est true.
 * Cela évite de bombarder l'API pour les webhooks dont le panneau
 * de livraisons n'est pas ouvert.
 */
export function useWebhookDeliveries(
  owner: string, repo: string, webhookId: string,
  enabled: boolean = true,
) {
  const key = `webhook-deliveries:${owner}/${repo}:${webhookId}`;
  return useWebhookApi<WebhookDelivery[]>(
    key,
    () => listDeliveries(owner, repo, webhookId),
    CacheTTL.SHORT,
    10_000,
    enabled,
  );
}

/** Invalidate webhook caches after mutation (create/update/delete). */
export function emitWebhookChanged(owner: string, repo: string) {
  invalidateCacheByPrefix(`webhooks:${owner}/${repo}`);
  invalidateCacheByPrefix(`webhook-deliveries:${owner}/${repo}`);
}
