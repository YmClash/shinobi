// ═══════════════════════════════════════════════════════════════
// SHINOBI — Makimono MR API Client (Phase 26B + 37E-UI)
// Typed wrappers for Merge Request REST endpoints
// Cross-repo MR support: source_repo dispatches fork → parent
// ═══════════════════════════════════════════════════════════════

import { getBaseUrl, buildRepoPrefix } from "./api";
import { authHeaders } from "./auth";

// ── Types ────────────────────────────────────────────────────

export type MrStatus = "open" | "merged" | "closed";
export type MrVerdict = "approve" | "changes_requested";
export type MergeStrategy = "fast_forward" | "squash";

/** Référence vers un dépôt source (fork) pour les MR cross-repo (Phase 37E-UI). */
export interface SourceRepoRef {
  owner: string;
  name: string;
}

export interface MergeRequest {
  id: string;
  /** UUID du dépôt cible où vit la MR (Phase P3). */
  repository_id?: string;
  number: number;
  title: string;
  description: string | null;
  source_branch: string;
  target_branch: string;
  status: MrStatus;
  author_id: string;
  merged_by: string | null;
  merged_at: string | null;
  closed_at: string | null;
  created_at: string;
  updated_at: string;
  /** UUID du dépôt source si cross-repo (Phase 37E). */
  source_repository_id?: string | null;
  /** True si la MR est cross-repo (fork → parent). */
  cross_repo?: boolean;
  /** Owner du dépôt cible (Phase P3 ; null si parent privé inaccessible ou en corbeille). */
  target_owner?: string | null;
  /** Nom du dépôt cible (Phase P3 ; null si parent privé inaccessible ou en corbeille). */
  target_repo?: string | null;
  /** Owner du fork source (Phase P3 ; null si intra-repo ou fork privé inaccessible/supprimé). */
  source_owner?: string | null;
  /** Nom du fork source (Phase P3 ; null si intra-repo ou fork privé inaccessible/supprimé). */
  source_repo?: string | null;
}

export interface MrReview {
  id: string;
  mr_id?: string;
  reviewer_id: string;
  /** Handle lisible du reviewer (résolu côté backend). */
  reviewer_handle?: string;
  /** Phase 43 — `comment` est réservé aux juges du Swarm (mode advisory). */
  verdict: MrVerdict | "comment";
  body: string | null;
  /** Phase 43 — renseigné si la review est signée par un juge du Swarm. */
  swarm_run_id?: string | null;
  created_at: string;
}

export interface MrEvent {
  id: string;
  actor_id: string;
  actor_handle?: string;
  event_type: string;
  payload: Record<string, unknown> | null;
  created_at: string;
}

export interface MrDetail extends MergeRequest {
  has_conflicts: boolean;
  reviews: MrReview[];
  events: MrEvent[];
  /** Handle lisible de l'auteur (résolu côté backend). */
  author_handle?: string;
  /** Handles validés par le backend (AST-aware). P1 fix. */
  mentions?: string[];
}

export interface MrListResponse {
  /** UUID du dépôt consulté (Phase P3 — distingue MR locale vs sortante). */
  repository_id?: string;
  items: MergeRequest[];
  total: number;
}

export interface MrDiffResponse {
  files: import("./api").FileDiff[];
  total_files: number;
}

export interface MergeResult {
  merge_commit_id: string;
  status: string;
}

// ── Helpers ──────────────────────────────────────────────────

const base = () => getBaseUrl();

/** Builds the MR API prefix for a repo. */
function mrPrefix(owner: string, repo: string): string {
  return `${base()}${buildRepoPrefix(owner, repo)}/mrs`;
}

async function handleResponse<T>(res: Response): Promise<T> {
  if (!res.ok) {
    const err = await res.json().catch(() => ({}));
    throw new Error(
      err?.error?.message ?? err?.message ?? `Erreur ${res.status}`
    );
  }
  return res.json();
}

// ── API Functions ────────────────────────────────────────────

/** GET /api/v1/repos/{o}/{r}/mrs — List MRs with optional status filter. */
export async function listMergeRequests(
  owner: string,
  repo: string,
  status?: MrStatus,
  limit = 30,
  offset = 0
): Promise<MrListResponse> {
  const params = new URLSearchParams();
  if (status) params.set("status", status);
  params.set("limit", String(limit));
  params.set("offset", String(offset));

  const res = await fetch(`${mrPrefix(owner, repo)}?${params}`, {
    headers: authHeaders(),
  });
  return handleResponse(res);
}

/** GET /api/v1/repos/{o}/{r}/mrs/{n} — Get MR detail with reviews & events. */
export async function getMergeRequest(
  owner: string,
  repo: string,
  number: number
): Promise<MrDetail> {
  const res = await fetch(`${mrPrefix(owner, repo)}/${number}`, {
    headers: authHeaders(),
  });
  return handleResponse(res);
}

/**
 * POST /api/v1/repos/{o}/{r}/mrs — Create a new MR.
 *
 * Phase 37E-UI: If `source_repo` is provided, the backend dispatches
 * CreateCrossRepoMrCommand instead of CreateMrCommand.
 * The POST must target the PARENT repo, not the fork.
 */
export async function createMergeRequest(
  owner: string,
  repo: string,
  data: {
    title: string;
    description?: string;
    source_branch: string;
    target_branch: string;
    /** Phase 37E-UI — Référence au fork source pour une MR cross-repo. */
    source_repo?: SourceRepoRef;
  }
): Promise<MergeRequest> {
  const res = await fetch(mrPrefix(owner, repo), {
    method: "POST",
    headers: authHeaders(),
    body: JSON.stringify(data),
  });
  return handleResponse(res);
}

/** POST /api/v1/repos/{o}/{r}/mrs/{n}/reviews — Submit a review. */
export async function reviewMergeRequest(
  owner: string,
  repo: string,
  number: number,
  data: { verdict: MrVerdict; body?: string }
): Promise<MrReview> {
  const res = await fetch(`${mrPrefix(owner, repo)}/${number}/reviews`, {
    method: "POST",
    headers: authHeaders(),
    body: JSON.stringify(data),
  });
  return handleResponse(res);
}

/** POST /api/v1/repos/{o}/{r}/mrs/{n}/merge — Merge the MR.
 *  Phase 43-D — `bypassGuards` : « Merger quand même » (owner, tracé). */
export async function mergeMergeRequest(
  owner: string,
  repo: string,
  number: number,
  strategy: MergeStrategy = "fast_forward",
  bypassGuards = false
): Promise<MergeResult> {
  const res = await fetch(`${mrPrefix(owner, repo)}/${number}/merge`, {
    method: "POST",
    headers: authHeaders(),
    body: JSON.stringify({ strategy, bypass_guards: bypassGuards }),
  });
  return handleResponse(res);
}

/** POST /api/v1/repos/{o}/{r}/mrs/{n}/close — Close the MR without merging. */
export async function closeMergeRequest(
  owner: string,
  repo: string,
  number: number
): Promise<{ status: string }> {
  const res = await fetch(`${mrPrefix(owner, repo)}/${number}/close`, {
    method: "POST",
    headers: authHeaders(),
  });
  return handleResponse(res);
}

/** GET /api/v1/repos/{o}/{r}/mrs/{n}/diff — Get MR diff (merge-base aware). */
export async function getMergeRequestDiff(
  owner: string,
  repo: string,
  number: number
): Promise<MrDiffResponse> {
  const res = await fetch(`${mrPrefix(owner, repo)}/${number}/diff`, {
    headers: authHeaders(),
  });
  return handleResponse(res);
}

/** GET /api/v1/repos/{o}/{r}/diff-between?source=X&target=Y — Pre-diff for MR creation. */
export async function getDiffBetween(
  owner: string,
  repo: string,
  source: string,
  target: string
): Promise<MrDiffResponse> {
  const params = new URLSearchParams({ source, target });
  const res = await fetch(
    `${base()}${buildRepoPrefix(owner, repo)}/diff-between?${params}`,
    { headers: authHeaders() }
  );
  return handleResponse(res);
}
