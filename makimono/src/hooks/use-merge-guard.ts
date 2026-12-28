"use client";

// ═══════════════════════════════════════════════════════════════
// SHINOBI — Makimono Merge Guards Hook (Phase 43-D) 🛡️
// Polling 5 s tant qu'une vérification est `pending` (CI / Tribunal)
// ═══════════════════════════════════════════════════════════════

import { useCallback, useEffect, useRef, useState } from "react";
import { getMergeGuard, isPendingReport, type MergeGuardReport } from "@/lib/merge-guard-api";

const POLL_MS = 5_000;

export function useMergeGuard(owner: string, repo: string, number: number, enabled = true) {
  const [report, setReport] = useState<MergeGuardReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const mountedRef = useRef(true);

  const fetchReport = useCallback(async () => {
    try {
      const next = await getMergeGuard(owner, repo, number);
      if (!mountedRef.current) return;
      setReport(next);
      setError(null);
    } catch (err) {
      if (mountedRef.current) setError(err instanceof Error ? err.message : "Erreur inconnue");
    }
  }, [owner, repo, number]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  // Chargement initial — setState uniquement dans le callback asynchrone.
  useEffect(() => {
    if (!enabled) return;
    let cancelled = false;
    getMergeGuard(owner, repo, number)
      .then((next) => {
        if (cancelled) return;
        setReport(next);
        setError(null);
      })
      .catch((err) => {
        if (!cancelled) setError(err instanceof Error ? err.message : "Erreur inconnue");
      });
    return () => {
      cancelled = true;
    };
  }, [enabled, owner, repo, number]);

  // Déblocage automatique : on repasse tant qu'une vérification est en cours.
  const pending = isPendingReport(report);
  useEffect(() => {
    if (!enabled || !pending) return;
    const id = setInterval(fetchReport, POLL_MS);
    return () => clearInterval(id);
  }, [enabled, pending, fetchReport]);

  return { report, error, refetch: fetchReport };
}
