// ═══════════════════════════════════════════════════════════════
// SHINOBI — Makimono Swarm API Client (Phase 43) 🐝⚖️
// Tribunal de Revue Multi-Agents : Sannin · Oracle · Ronin
// ═══════════════════════════════════════════════════════════════

import { getBaseUrl, buildRepoPrefix } from "./api";
import { authHeaders } from "./auth";

// ── Types (miroir de domain::entities::swarm) ────────────────

export type SwarmAgentId = "sannin" | "oracle" | "ronin";
export type SwarmRunStatus = "queued" | "running" | "completed" | "failed" | "skipped";
export type SwarmFinalVerdict = "approved" | "changes_requested" | "commented";
export type SwarmAgentVerdict = "approve" | "request_changes" | "comment";
export type SwarmAgentStatus = "responded" | "failed" | "skipped";
export type SwarmSeverity = "critical" | "warning" | "suggestion";
export type SwarmConsensus = "strict" | "majority" | "advisory";
export type SwarmTrigger = "mr_opened" | "push" | "after_stages" | "manual";

export interface SwarmFinding {
  severity: SwarmSeverity;
  file_path: string;
  line: number | null;
  message: string;
  /** `true` si le fichier ne fait pas partie du diff de la MR. */
  out_of_scope: boolean;
}

export interface SwarmAgentReport {
  verdict: SwarmAgentVerdict;
  /** Note sur 10 (bornée côté serveur). */
  score: number;
  summary: string;
  findings: SwarmFinding[];
}

export interface SwarmAgentResult {
  agent: SwarmAgentId;
  status: SwarmAgentStatus;
  model: string | null;
  provider: string | null;
  /** `local` | `external_allowed` | `local_fallback`. */
  privacy_mode: string | null;
  duration_ms: number;
  verdict: SwarmAgentVerdict | null;
  report: SwarmAgentReport | null;
  error: string | null;
}

export interface SwarmRun {
  id: string;
  mr_id: string;
  commit_sha: string;
  trigger_event: SwarmTrigger;
  status: SwarmRunStatus;
  consensus_rule: SwarmConsensus;
  final_verdict: SwarmFinalVerdict | null;
  final_verdict_label: string | null;
  combined_score: number | null;
  agent_results: SwarmAgentResult[];
  error: string | null;
  started_at: string | null;
  completed_at: string | null;
  created_at: string;
  updated_at: string;
}

export interface SwarmStatus {
  /** Swarm actif côté serveur (SWARM_ENABLED + juges routés + Kafka). */
  enabled: boolean;
  /** Owner ou collaborateur — RBAC anti Denial-of-Wallet calculé serveur. */
  can_invoke: boolean;
  run: SwarmRun | null;
}

// ── Métadonnées d'affichage des juges ─────────────────────────

export interface SwarmJudgeMeta {
  id: SwarmAgentId;
  name: string;
  emoji: string;
  specialty: string;
  handle: string;
}

export const SWARM_JUDGES: SwarmJudgeMeta[] = [
  { id: "sannin", name: "Sannin", emoji: "📜", specialty: "Architecture & Clean Code", handle: "shinobi-sannin-bot" },
  { id: "oracle", name: "Oracle", emoji: "🔍", specialty: "Sécurité & Robustesse", handle: "shinobi-oracle-bot" },
  { id: "ronin", name: "Ronin", emoji: "😈", specialty: "Tests, Chaos & Edge-Cases", handle: "shinobi-ronin-bot" },
];

/** Juge correspondant à un handle de bot (badge des reviews). */
export function judgeByHandle(handle?: string | null): SwarmJudgeMeta | undefined {
  return handle ? SWARM_JUDGES.find((j) => j.handle === handle) : undefined;
}

export function isActiveRun(run: SwarmRun | null | undefined): boolean {
  return !!run && (run.status === "queued" || run.status === "running");
}

// ── Helpers ──────────────────────────────────────────────────

function swarmPrefix(owner: string, repo: string, number: number): string {
  return `${getBaseUrl()}${buildRepoPrefix(owner, repo)}/mrs/${number}/swarm`;
}

async function handleResponse<T>(res: Response): Promise<T> {
  if (!res.ok) {
    const err = await res.json().catch(() => ({}));
    const msg =
      typeof err?.error === "string"
        ? err.error
        : err?.error?.message ?? err?.message ?? `Erreur ${res.status}`;
    throw new Error(msg);
  }
  return res.json();
}

// ── API Functions ────────────────────────────────────────────

/** GET …/mrs/{n}/swarm — Dernier run + droits d'invocation. */
export async function getSwarmStatus(owner: string, repo: string, number: number): Promise<SwarmStatus> {
  const res = await fetch(swarmPrefix(owner, repo, number), { headers: authHeaders() });
  return handleResponse(res);
}

/** GET …/mrs/{n}/swarm/runs — Historique des délibérations. */
export async function listSwarmRuns(owner: string, repo: string, number: number, limit = 10): Promise<SwarmRun[]> {
  const res = await fetch(`${swarmPrefix(owner, repo, number)}/runs?limit=${limit}`, {
    headers: authHeaders(),
  });
  return handleResponse(res);
}

/** POST …/mrs/{n}/swarm — « 🐝 Invoquer le Swarm » (relance forcée). */
export async function invokeSwarm(
  owner: string,
  repo: string,
  number: number,
): Promise<{ status: string; mr_id: string; message: string }> {
  const res = await fetch(swarmPrefix(owner, repo, number), {
    method: "POST",
    headers: authHeaders(),
  });
  return handleResponse(res);
}
