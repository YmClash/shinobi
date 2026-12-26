"use client";

// ═══════════════════════════════════════════════════════════════
// SHINOBI — Makimono Swarm Hook (Phase 43) 🐝⚖️
// Polling 3 s tant que le Tribunal délibère (queued | running)
// ═══════════════════════════════════════════════════════════════

import { useCallback, useEffect, useRef, useState } from "react";
import { dedupeInFlight } from "@/lib/cache";
import { getSwarmStatus, invokeSwarm, isActiveRun, type SwarmStatus } from "@/lib/swarm-api";

/** Intervalle de polling pendant une délibération. */
const POLL_MS = 3_000;
/** Fenêtre d'attente après « Invoquer » (le consumer Kafka est asynchrone). */
const AWAIT_CLAIM_MS = 30_000;

interface UseSwarmOptions {
  /** Appelé quand un run passe de « actif » à terminé (ex : refetch des reviews). */
  onSettled?: () => void;
}

export function useSwarm(owner: string, repo: string, number: number, options: UseSwarmOptions = {}) {
  const [status, setStatus] = useState<SwarmStatus | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [invoking, setInvoking] = useState(false);
  const [awaitingUntil, setAwaitingUntil] = useState(0);

  const mountedRef = useRef(true);
  const lastSeenRef = useRef<{ id: string; updated: string; active: boolean } | null>(null);
  const onSettledRef = useRef(options.onSettled);
  useEffect(() => {
    onSettledRef.current = options.onSettled;
  }, [options.onSettled]);

  /** Applique un statut reçu (transitions run actif → terminé, fenêtre d'attente). */
  const applyStatus = useCallback((next: SwarmStatus) => {
    setStatus(next);
    setError(null);

    const run = next.run;
    const prev = lastSeenRef.current;
    const active = isActiveRun(run);
    // Un run (re)démarré après l'invocation → fin de la fenêtre d'attente.
    if (run && active && (!prev || prev.id !== run.id || prev.updated !== run.updated_at)) {
      setAwaitingUntil(0);
    }
    // Transition actif → terminé : rafraîchir la conversation (3 reviews signées).
    if (prev?.active && run && !active) {
      setAwaitingUntil(0);
      onSettledRef.current?.();
    }
    lastSeenRef.current = run ? { id: run.id, updated: run.updated_at, active } : null;
  }, []);

  const swarmKey = `swarm:${owner}/${repo}:${number}`;

  const fetchStatus = useCallback(async (force = false) => {
    try {
      const next = await dedupeInFlight(
        swarmKey,
        () => getSwarmStatus(owner, repo, number),
        { force },
      );
      if (!mountedRef.current) return;
      applyStatus(next);
    } catch (err) {
      if (mountedRef.current) setError(err instanceof Error ? err.message : "Erreur inconnue");
    } finally {
      if (mountedRef.current) setLoading(false);
    }
  }, [swarmKey, owner, repo, number, applyStatus]);

  // Chargement initial — dédupliqué via `dedupeInFlight` (StrictMode safe, Phase S8-Ch1).
  useEffect(() => {
    mountedRef.current = true;
    let cancelled = false;
    dedupeInFlight(swarmKey, () => getSwarmStatus(owner, repo, number))
      .then((next) => {
        if (!cancelled) applyStatus(next);
      })
      .catch((err: unknown) => {
        if (!cancelled) setError(err instanceof Error ? err.message : "Erreur inconnue");
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
      mountedRef.current = false;
    };
  }, [swarmKey, owner, repo, number, applyStatus]);

  // Polling uniquement pendant une délibération ou juste après une invocation.
  const deliberating = isActiveRun(status?.run);
  const awaiting = awaitingUntil > 0; // remis à 0 par l'intervalle à expiration
  useEffect(() => {
    if (!deliberating && !awaiting) return;
    const id = setInterval(() => {
      if (awaitingUntil && Date.now() > awaitingUntil) setAwaitingUntil(0);
      fetchStatus();
    }, POLL_MS);
    return () => clearInterval(id);
  }, [deliberating, awaiting, awaitingUntil, fetchStatus]);

  const invoke = useCallback(async () => {
    setInvoking(true);
    setError(null);
    try {
      await invokeSwarm(owner, repo, number);
      if (!mountedRef.current) return;
      setAwaitingUntil(Date.now() + AWAIT_CLAIM_MS);
      await fetchStatus(true);
    } catch (err) {
      if (mountedRef.current) setError(err instanceof Error ? err.message : "Invocation impossible");
    } finally {
      if (mountedRef.current) setInvoking(false);
    }
  }, [owner, repo, number, fetchStatus]);

  return {
    status,
    run: status?.run ?? null,
    loading,
    error,
    invoking,
    /** Délibération en cours ou convocation en attente du consumer. */
    pending: deliberating || awaiting,
    invoke,
    refetch: fetchStatus,
  };
}
