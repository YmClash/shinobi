"use client";

// ═══════════════════════════════════════════════════════════════
// SHINOBI — Makimono · useCachedResource (Phase D3 — Lint à 0) 🗃️
//
// Hook de chargement unique (stale-while-revalidate) qui remplace les
// 7 copies de `useApi` (use-api, use-mr, use-issues, use-pipelines,
// use-webhooks, use-federation, use-commit-status).
//
// Règles :
//   - La **clé de cache** identifie la ressource : elle DOIT sérialiser
//     tous les paramètres lus par le fetcher. `null` = fetch désactivé.
//   - Le fetcher est lu via `useEffectEvent` → pas de deps en spread.
//   - `loading` est **dérivé** de `{ key, data, error }` : aucun setState
//     synchrone dans l'effet, et jamais les données d'une autre clé
//     affichées pendant un changement de clé.
//   - `refetch()` et le polling **contournent** le cache mémoire.
//   - Garde anti-course : une réponse arrivée après le cleanup (clé
//     changée, démontage) est ignorée.
// ═══════════════════════════════════════════════════════════════

import { useCallback, useEffect, useEffectEvent, useRef, useState } from "react";
import {
  CacheTTL,
  dedupeInFlight,
  getCached,
  getCacheToken,
  getStale,
  setCacheIfFresh,
} from "@/lib/cache";

export interface CachedResource<T> {
  data: T | null;
  error: string | null;
  loading: boolean;
  /** Recharge depuis le réseau en ignorant le cache mémoire. */
  refetch: () => void;
}

export interface CachedResourceOptions<T = unknown> {
  /** Fraîcheur du cache (CacheTTL.*). `CacheTTL.NONE` = ni lecture ni écriture. */
  ttlMs?: number;
  /**
   * Polling (ms) — chaque tick recharge depuis le réseau. Peut être une
   * fonction des données courantes (« smart polling » : actif tant qu'un
   * pipeline tourne, `undefined` = arrêt).
   */
  autoRefreshMs?: number | ((data: T | null) => number | undefined);
  /** `false` = aucun fetch (les données déjà en cache restent visibles). */
  enabled?: boolean;
}

/** Résultat réseau associé à SA clé (jamais réutilisé pour une autre clé). */
interface Snapshot<T> {
  key: string | null;
  data: T | null;
  error: string | null;
  settled: boolean;
}

function errorMessage(err: unknown): string {
  return err instanceof Error ? err.message : "Unknown error";
}

export function useCachedResource<T>(
  cacheKey: string | null,
  fetcher: () => Promise<T>,
  { ttlMs = CacheTTL.MEDIUM, autoRefreshMs, enabled = true }: CachedResourceOptions<T> = {},
): CachedResource<T> {
  const useCache = ttlMs !== CacheTTL.NONE;
  const active = cacheKey !== null && enabled;

  const [snapshot, setSnapshot] = useState<Snapshot<T>>({
    key: null,
    data: null,
    error: null,
    settled: false,
  });
  // Incrémenté par refetch() ; l'effet compare avec la dernière valeur traitée.
  const [reloadTick, setReloadTick] = useState(0);
  const handledTickRef = useRef(0);
  // Garde-fou #4 (Session 8 Ch1) : séquence locale par instance de hook —
  // une ancienne requête lente ne peut jamais écraser l'état React après un refetch.
  const requestSeqRef = useRef(0);

  const runFetcher = useEffectEvent(() => fetcher());

  // ── Dérivation (aucun setState) ───────────────────────────────
  const own = snapshot.key === cacheKey ? snapshot : null;
  const cached = cacheKey !== null && useCache ? getStale<T>(cacheKey) : null;
  const data = own?.data ?? cached;
  const loading = active && data === null && !own?.settled;
  const pollMs = typeof autoRefreshMs === "function" ? autoRefreshMs(data) : autoRefreshMs;

  useEffect(() => {
    if (cacheKey === null || !enabled) return;

    const forced = reloadTick !== handledTickRef.current;
    handledTickRef.current = reloadTick;

    let cancelled = false;
    const load = (force: boolean) => {
      const seq = ++requestSeqRef.current;
      // Jamais d'annulation de la promesse partagée au démontage (StrictMode safe) :
      // on ignore uniquement les setState si `cancelled` ou si une requête plus récente existe.
      const promise = dedupeInFlight(cacheKey, () => runFetcher(), { force });
      const token = getCacheToken(cacheKey);
      promise.then(
        (result) => {
          if (useCache) setCacheIfFresh(cacheKey, result, token);
          if (!cancelled && seq === requestSeqRef.current) {
            setSnapshot({ key: cacheKey, data: result, error: null, settled: true });
          }
        },
        (err: unknown) => {
          if (cancelled || seq !== requestSeqRef.current) return;
          setSnapshot((prev) => ({
            key: cacheKey,
            // On garde les données précédentes SEULEMENT si elles sont de la même clé.
            data: prev.key === cacheKey ? prev.data : null,
            error: errorMessage(err),
            settled: true,
          }));
        },
      );
    };

    // Cache frais (et pas de refetch explicite) → aucun appel réseau initial.
    const fresh = !forced && useCache && getCached<T>(cacheKey, ttlMs) !== null;
    if (!fresh) load(forced);

    // Le polling passe par `dedupeInFlight(..., { force: false })` afin de coalescer
    // avec un fetch déjà en cours ou des composants frères sur la même clé.
    // Si un frère vient tout juste de rafraîchir le cache (< min(ttlMs, pollMs/2)),
    // on réutilise sa donnée fraîche sans dupliquer l'appel réseau.
    const poll = () => {
      if (useCache && pollMs && pollMs > 0) {
        const siblingWindowMs = Math.min(ttlMs, Math.floor(pollMs / 2));
        const recent = siblingWindowMs > 0 ? getCached<T>(cacheKey, siblingWindowMs) : null;
        if (recent !== null) {
          if (!cancelled) setSnapshot({ key: cacheKey, data: recent, error: null, settled: true });
          return;
        }
      }
      load(false);
    };
    const interval = pollMs && pollMs > 0 ? setInterval(poll, pollMs) : undefined;
    return () => {
      cancelled = true;
      if (interval) clearInterval(interval);
    };
  }, [cacheKey, enabled, useCache, ttlMs, pollMs, reloadTick]);

  const refetch = useCallback(() => setReloadTick((t) => t + 1), []);

  return { data, error: own?.error ?? null, loading, refetch };
}
