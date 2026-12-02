// ═══════════════════════════════════════════════════════════════
// SHINOBI — Makimono Merge Guards API Client (Phase 43-D) 🛡️
// GET /api/v1/repos/{o}/{r}/mrs/{n}/merge-guard
// Miroir de domain::entities::merge_guard (même source que le merge)
// ═══════════════════════════════════════════════════════════════

import { getBaseUrl, buildRepoPrefix } from "./api";
import { authHeaders } from "./auth";

export type GuardKind = "ci" | "swarm";
export type GuardState = "passing" | "pending" | "failing" | "absent" | "unavailable";

export interface MergeGuardRules {
  /** Phase D1 — mode de la protection CI. */
  ci_mode?: "off" | "green_if_present" | "green_required";
  /** @deprecated Phase D1 — `ci_mode !== "off"`. */
  require_ci_green: boolean;
  swarm_veto_blocks: boolean;
}

export interface GuardCheck {
  kind: GuardKind;
  state: GuardState;
  /** Cette vérification empêche-t-elle le merge ? */
  blocking: boolean;
  /** Contextes concernés (en échec / en cours, sinon tous). */
  contexts: string[];
  /** Motif lisible (identique au message 409 du serveur). */
  reason: string;
}

export interface MergeGuardReport {
  rules: MergeGuardRules;
  head_sha: string | null;
  checks: GuardCheck[];
  /** Le merge est-il bloqué ? */
  blocked: boolean;
  /** L'appelant est owner → « Merger quand même ». */
  can_bypass: boolean;
}

export const GUARD_LABELS: Record<GuardKind, string> = {
  ci: "CI",
  swarm: "Tribunal",
};

export function hasActiveRules(report: MergeGuardReport | null | undefined): boolean {
  if (!report) return false;
  const ciActive = report.rules.ci_mode ? report.rules.ci_mode !== "off" : report.rules.require_ci_green;
  return ciActive || report.rules.swarm_veto_blocks;
}

export function isPendingReport(report: MergeGuardReport | null | undefined): boolean {
  return !!report && report.checks.some((c) => c.state === "pending");
}

/** GET …/mrs/{n}/merge-guard — État des protections du merge. */
export async function getMergeGuard(owner: string, repo: string, number: number): Promise<MergeGuardReport> {
  const res = await fetch(`${getBaseUrl()}${buildRepoPrefix(owner, repo)}/mrs/${number}/merge-guard`, {
    headers: authHeaders(),
    cache: "no-store",
  });
  if (!res.ok) {
    const err = await res.json().catch(() => ({}));
    throw new Error(err?.error?.message ?? err?.message ?? `Erreur ${res.status}`);
  }
  return res.json();
}
