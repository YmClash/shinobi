// ═══════════════════════════════════════════════════════════════
// SHINOBI — Makimono Repo Settings API Client (Phase 42-pre-Fix)
// PATCH /api/v1/repos/{owner}/{repo}/settings — Confidentialité IA
// Phase D1 — Mode CI des Merge Guards + détection de jutsu.yml
// ═══════════════════════════════════════════════════════════════

import {
  ApiError,
  getBaseUrl,
  buildRepoPrefix,
  type LlmRoute,
  type LlmTaskKey,
  type RepoLlmRoutes,
} from "./api";
import { apiRequestInit } from "./auth";
import { encodePathSegments } from "./explorer-api";

/** Phase D1 — Mode de la protection CI (miroir de `CiGuardMode`). */
export type CiGuardMode = "off" | "green_if_present" | "green_required";

/** Visibilité du dépôt (`public` ↔ `private`). */
export type RepoVisibility = "public" | "private";

export interface UpdateRepoSettingsRequest {
  /** Visibilité du dépôt (`public` ou `private`). */
  visibility?: RepoVisibility;
  /** Autorise l'envoi du code/logs à un fournisseur LLM externe. */
  allow_external_llm?: boolean;
  /** Phase D1 : mode de la protection CI (prioritaire sur `require_ci_green`). */
  ci_guard_mode?: CiGuardMode;
  /** Phase 43-D : bloque le merge si la CI est rouge ou en cours.
   *  @deprecated Phase D1 — utiliser `ci_guard_mode`. */
  require_ci_green?: boolean;
  /** Phase 43-D : bloque le merge si le Swarm (`jutsu/swarm`) a mis son veto. */
  swarm_veto_blocks?: boolean;
  /** Phase D2 : motifs de branches protégées (remplace la liste entière). */
  protected_branches?: string[];
  /** Phase D2 : l'owner peut pousser directement (contournement tracé). */
  protected_owner_can_push?: boolean;
  /** Phase 42-pre V2 : surcharges de routage LLM (remplace l'objet entier ; `{}` pour réinitialiser). */
  llm_routes?: RepoLlmRoutes;
}

export interface RepoSettingsResponse {
  repository_id: string;
  visibility: RepoVisibility;
  allow_external_llm: boolean;
  ci_guard_mode: CiGuardMode;
  /** @deprecated Phase D1 — `ci_guard_mode !== "off"`. */
  require_ci_green: boolean;
  swarm_veto_blocks: boolean;
  protected_branches: string[];
  protected_owner_can_push: boolean;
  llm_routes: RepoLlmRoutes;
}

/** Phase 42-pre V2 (Option 2A) — Identifiants logiques des fournisseurs LLM configurés. */
export interface LlmProvidersResponse {
  providers: LlmRoute[];
  defaults: Record<LlmTaskKey, LlmRoute>;
}

/** GET /api/v1/llm/providers — catalogue logique des fournisseurs actifs (authentifié). */
export async function fetchLlmProviders(): Promise<LlmProvidersResponse | null> {
  try {
    const res = await fetch(
      `${getBaseUrl()}/api/v1/llm/providers`,
      apiRequestInit({ cache: "no-store" }),
    );
    if (!res.ok) return null;
    return res.json();
  } catch {
    return null;
  }
}

/** PATCH /settings — réservé au owner du dépôt (403 sinon). */
export async function updateRepoSettings(
  owner: string,
  repo: string,
  data: UpdateRepoSettingsRequest
): Promise<RepoSettingsResponse> {
  const res = await fetch(
    `${getBaseUrl()}${buildRepoPrefix(owner, repo)}/settings`,
    apiRequestInit({ method: "PATCH", body: JSON.stringify(data) }),
  );
  if (!res.ok) {
    const err = await res.json().catch(() => ({}));
    throw new Error(
      err?.error?.message ?? err?.message ?? `Erreur ${res.status}`
    );
  }
  return res.json();
}

/** Session 8 Ch3 — Événement du journal d'audit d'un dépôt (`repo_audit_events`). */
export interface RepoAuditEventItem {
  id: string;
  actor_id: string;
  actor_handle: string;
  event_type: string;
  payload: Record<string, unknown>;
  created_at: string;
}

export interface RepoAuditEventsResponse {
  repository_id: string;
  items: RepoAuditEventItem[];
  total: number;
  limit: number;
  offset: number;
}

/**
 * GET /api/v1/repos/{owner}/{repo}/audit-events — Journal d'audit owner-only strict.
 * Lève `ApiError(status, message)` pour distinguer `403` (non-owner) et `404` (privé/inexistant).
 */
export async function fetchRepoAuditEvents(
  owner: string,
  repo: string,
  opts: { limit?: number; offset?: number; eventType?: string } = {},
): Promise<RepoAuditEventsResponse> {
  const params = new URLSearchParams();
  if (opts.limit !== undefined) params.set("limit", String(opts.limit));
  if (opts.offset !== undefined) params.set("offset", String(opts.offset));
  if (opts.eventType && opts.eventType.trim()) params.set("event_type", opts.eventType.trim());
  const qs = params.toString();
  const url = `${getBaseUrl()}${buildRepoPrefix(owner, repo)}/audit-events${qs ? `?${qs}` : ""}`;

  const res = await fetch(url, apiRequestInit({ cache: "no-store" }));
  if (!res.ok) {
    const err = await res.json().catch(() => ({}));
    const msg = err?.error?.message ?? err?.message ?? `Erreur ${res.status}`;
    throw new ApiError(res.status, msg);
  }
  return res.json();
}

/** Résultat de la détection du pipeline Jutsu natif. */
export type JutsuConfigPresence = "present" | "absent" | "empty" | "unknown";

/**
 * Phase D1 — Le dépôt a-t-il un `jutsu.yml` à la racine de sa branche par défaut ?
 *
 * - `empty`   : dépôt sans branche (aucun commit) → aucun appel `/tree` (pas de 404) ;
 * - `unknown` : erreur réseau / accès refusé → silencieux, pas d'avertissement.
 *
 * Ne lève jamais d'exception et n'écrit rien dans la console.
 */
export async function detectJutsuConfig(
  owner: string,
  repo: string,
  defaultBranch: string
): Promise<JutsuConfigPresence> {
  const prefix = `${getBaseUrl()}${buildRepoPrefix(owner, repo)}`;
  try {
    const refsRes = await fetch(`${prefix}/refs`, apiRequestInit({ cache: "no-store" }));
    if (!refsRes.ok) return "unknown";
    const refs: { branches?: { name: string }[] } = await refsRes.json();
    const branches = refs.branches ?? [];
    if (branches.length === 0) return "empty";
    if (!branches.some((b) => b.name === defaultBranch)) return "empty";

    const treeRes = await fetch(
      `${prefix}/tree/${encodePathSegments(defaultBranch)}`,
      apiRequestInit({ cache: "no-store" }),
    );
    if (!treeRes.ok) return "unknown";
    const tree: { kind?: string; entries?: { name: string; kind: string }[] } = await treeRes.json();
    if (tree.kind !== "directory") return "unknown";
    return (tree.entries ?? []).some((e) => e.kind === "file" && e.name === "jutsu.yml")
      ? "present"
      : "absent";
  } catch {
    return "unknown";
  }
}
