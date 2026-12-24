// ═══════════════════════════════════════════════════════════════
// SHINOBI — Makimono Auth Client (Phase 19A / P6)
// Authentification navigateur via cookie HttpOnly `shinobi_jwt`
// (zéro JWT dans localStorage ni dans document.cookie)
// ═══════════════════════════════════════════════════════════════

import { ApiError, getBaseUrl, SHINOBI_JWT_KEY } from "./api";

// ── Types ────────────────────────────────────────────────────

export interface AuthActor {
  id: string;
  handle: string;
  display_name: string;
  actor_type: string;
  email: string | null;
  avatar_url: string | null;
  bio?: string | null;
  github_id?: number | null;
  created_at: string;
}

export interface AuthResponse {
  token: string;
  actor: AuthActor;
}

export interface PatToken {
  token: string;
  label: string | null;
  warning?: string;
}

export interface PatInfo {
  id: string;
  label: string | null;
  created_at: string;
}

export interface PatListResponse {
  tokens: PatInfo[];
  count: number;
}

// ── Cache UX utilisateur (non secret) & purge legacy ─────────

const LEGACY_TOKEN_KEY = SHINOBI_JWT_KEY;
const USER_KEY = "shinobi_user";

/**
 * Supprime l'ancien JWT éventuellement stocké dans localStorage (migration Phase P6).
 * Ne touche pas au cookie : un éventuel ancien cookie JS reste valide jusqu'au
 * prochain login/register/OAuth (où le serveur le promeut en HttpOnly) ou logout.
 */
export function purgeLegacyJwt(): void {
  if (typeof window === "undefined") return;
  try {
    localStorage.removeItem(LEGACY_TOKEN_KEY);
  } catch {
    // localStorage indisponible (navigation privée / stockage bloqué)
  }
}

/** Persiste l'acteur (données non secrètes) dans localStorage (cache UX). */
export function setStoredUser(actor: AuthActor): void {
  if (typeof window === "undefined") return;
  try {
    localStorage.setItem(USER_KEY, JSON.stringify(actor));
  } catch {
    // Ignorer si stockage bloqué
  }
}

/** Récupère l'acteur caché pour hydratation instantanée. */
export function getStoredUser(): AuthActor | null {
  if (typeof window === "undefined") return null;
  try {
    const raw = localStorage.getItem(USER_KEY);
    if (!raw) return null;
    return JSON.parse(raw) as AuthActor;
  } catch {
    return null;
  }
}

/** Efface le cache UX utilisateur (et tout résidu JWT legacy). */
export function clearStoredUser(): void {
  if (typeof window === "undefined") return;
  try {
    localStorage.removeItem(USER_KEY);
    localStorage.removeItem(LEGACY_TOKEN_KEY);
  } catch {
    // Ignorer si stockage bloqué
  }
}

// ── Headers & options JSON ──────────────────────────────────

/** En-têtes JSON standard (l'authentification passe par le cookie HttpOnly same-origin). */
export function jsonHeaders(): Record<string, string> {
  return {
    "Content-Type": "application/json",
  };
}

/** Options `fetch` de base pour les requêtes API JSON authentifiées par cookie same-origin. */
export function apiRequestInit(init?: RequestInit): RequestInit {
  return {
    credentials: "same-origin",
    ...init,
    headers: {
      ...jsonHeaders(),
      ...(init?.headers as Record<string, string> | undefined),
    },
  };
}

// ── API Calls ───────────────────────────────────────────────

const base = () => getBaseUrl();

/** POST /api/v1/auth/register — Inscription (le serveur pose le cookie HttpOnly). */
export async function register(data: {
  handle: string;
  display_name: string;
  email: string;
  password: string;
}): Promise<AuthResponse> {
  const res = await fetch(
    `${base()}/api/v1/auth/register`,
    apiRequestInit({
      method: "POST",
      body: JSON.stringify(data),
    }),
  );
  if (!res.ok) {
    const err = await res.json().catch(() => ({}));
    throw new Error(err?.error?.message ?? `Erreur ${res.status}`);
  }
  return res.json();
}

/** POST /api/v1/auth/login — Connexion (le serveur pose le cookie HttpOnly). */
export async function login(data: {
  email: string;
  password: string;
}): Promise<AuthResponse> {
  const res = await fetch(
    `${base()}/api/v1/auth/login`,
    apiRequestInit({
      method: "POST",
      body: JSON.stringify(data),
    }),
  );
  if (!res.ok) {
    const err = await res.json().catch(() => ({}));
    throw new Error(err?.error?.message ?? `Identifiants invalides`);
  }
  return res.json();
}

/** POST /api/v1/auth/logout — Déconnexion (efface le cookie HttpOnly côté serveur). */
export async function logout(): Promise<void> {
  const res = await fetch(
    `${base()}/api/v1/auth/logout`,
    apiRequestInit({ method: "POST" }),
  );
  if (!res.ok) {
    const text = await res.text().catch(() => "");
    throw new ApiError(res.status, text || `Erreur déconnexion ${res.status}`);
  }
}

/** Indique si une erreur `fetchMe()` correspond à une session absente/invalide (401/404). */
export function isSessionInvalidError(err: unknown): boolean {
  return err instanceof ApiError && (err.status === 401 || err.status === 404);
}

/**
 * GET /api/v1/auth/me — Profil de l'acteur authentifié (cookie HttpOnly).
 * Lève `ApiError(status, message)` pour distinguer `401`/`404` (session invalide)
 * d'une erreur `5xx` ou réseau (ne pas déconnecter l'utilisateur).
 */
export async function fetchMe(): Promise<AuthActor> {
  const res = await fetch(
    `${base()}/api/v1/auth/me`,
    apiRequestInit({ cache: "no-store" }),
  );
  if (!res.ok) {
    const text = await res.text().catch(() => "");
    throw new ApiError(res.status, text || "Session expirée");
  }
  return res.json();
}

/** POST /api/v1/auth/tokens — Créer un PAT. */
export async function createPat(label?: string): Promise<PatToken> {
  const res = await fetch(
    `${base()}/api/v1/auth/tokens`,
    apiRequestInit({
      method: "POST",
      body: JSON.stringify({ label: label || null }),
    }),
  );
  if (!res.ok) {
    const err = await res.json().catch(() => ({}));
    throw new Error(err?.error?.message ?? `Erreur ${res.status}`);
  }
  return res.json();
}

/** GET /api/v1/auth/tokens — Lister les PAT. */
export async function listPats(): Promise<PatListResponse> {
  const res = await fetch(`${base()}/api/v1/auth/tokens`, apiRequestInit());
  if (!res.ok) {
    throw new Error("Impossible de charger les tokens");
  }
  return res.json();
}

// ── GitHub OAuth (Phase 20) ─────────────────────────────────

export interface GitHubOAuthResponse extends AuthResponse {
  is_new_account: boolean;
}

/** GET /api/v1/auth/github — Récupère l'URL d'autorisation GitHub (avec state anti-CSRF). */
export async function getGitHubAuthUrl(): Promise<string> {
  const res = await fetch(`${base()}/api/v1/auth/github`, {
    credentials: "same-origin",
  });
  if (!res.ok) {
    throw new Error("GitHub OAuth non disponible");
  }
  const data = await res.json();
  return data.url;
}

/** POST /api/v1/auth/github/callback — Échange le code OAuth (le serveur pose le cookie HttpOnly). */
export async function exchangeGitHubCode(
  code: string,
  state: string
): Promise<GitHubOAuthResponse> {
  const res = await fetch(
    `${base()}/api/v1/auth/github/callback`,
    apiRequestInit({
      method: "POST",
      body: JSON.stringify({ code, state }),
    }),
  );
  if (!res.ok) {
    const err = await res.json().catch(() => ({}));
    throw new Error(err?.error?.message ?? `Erreur GitHub OAuth ${res.status}`);
  }
  return res.json();
}

// ── Phase 20B — Le Clonage Massif ─────────────────────────

export interface GitHubRepoWithStatus {
  full_name: string;
  name: string;
  description: string | null;
  clone_url: string;
  default_branch: string;
  stars: number;
  forks: number;
  language: string | null;
  license: string | null;
  is_private: boolean;
  already_imported: boolean;
}

export interface GitHubReposResponse {
  repos: GitHubRepoWithStatus[];
  count: number;
}

export interface BulkImportItemStatus {
  github_url: string;
  shinobi_name: string | null;
  status: "imported" | "skipped" | "error";
  message: string | null;
}

export interface BulkImportResult {
  results: BulkImportItemStatus[];
  imported: number;
  skipped: number;
  failed: number;
  total: number;
}

/** GET /api/v1/github/my-repos — Liste les repos GitHub de l'utilisateur connecté. */
export async function fetchGitHubRepos(): Promise<GitHubReposResponse> {
  const res = await fetch(`${base()}/api/v1/github/my-repos`, apiRequestInit());
  if (!res.ok) {
    const err = await res.json().catch(() => ({}));
    throw new Error(err?.error?.message ?? `Erreur ${res.status}`);
  }
  return res.json();
}

/** POST /api/v1/github/bulk-import — Import massif de repos GitHub. */
export async function bulkImportGitHub(
  repoUrls: string[]
): Promise<BulkImportResult> {
  const res = await fetch(
    `${base()}/api/v1/github/bulk-import`,
    apiRequestInit({
      method: "POST",
      body: JSON.stringify({ repo_urls: repoUrls }),
    }),
  );
  if (!res.ok) {
    const err = await res.json().catch(() => ({}));
    throw new Error(err?.error?.message ?? `Erreur ${res.status}`);
  }
  return res.json();
}

// ── Phase 25 — Service Accounts (L'Acte de Naissance) ─────────

export interface ServiceAccount {
  id: string;
  handle: string;
  display_name: string;
  actor_type: string;
  parent_id: string;
  avatar_url: string | null;
  created_at: string;
}

export interface CreateServiceAccountResponse {
  actor: ServiceAccount;
  token: string;
  warning: string;
}

export interface ServiceAccountsListResponse {
  service_accounts: ServiceAccount[];
  count: number;
}

export interface DeleteServiceAccountResponse {
  deleted: boolean;
  id: string;
}

/** POST /api/v1/auth/service-accounts — Créer un Service Account (bot IA). */
export async function createServiceAccount(data: {
  handle: string;
  display_name: string;
  label?: string;
}): Promise<CreateServiceAccountResponse> {
  const res = await fetch(
    `${base()}/api/v1/auth/service-accounts`,
    apiRequestInit({
      method: "POST",
      body: JSON.stringify(data),
    }),
  );
  if (!res.ok) {
    const err = await res.json().catch(() => ({}));
    throw new Error(err?.error?.message ?? `Erreur ${res.status}`);
  }
  return res.json();
}

/** GET /api/v1/auth/service-accounts — Lister mes bots. */
export async function listServiceAccounts(): Promise<ServiceAccountsListResponse> {
  const res = await fetch(
    `${base()}/api/v1/auth/service-accounts`,
    apiRequestInit(),
  );
  if (!res.ok) {
    throw new Error("Impossible de charger les Service Accounts");
  }
  return res.json();
}

/** DELETE /api/v1/auth/service-accounts/{id} — Supprimer un bot. */
export async function deleteServiceAccount(
  botId: string
): Promise<DeleteServiceAccountResponse> {
  const res = await fetch(
    `${base()}/api/v1/auth/service-accounts/${encodeURIComponent(botId)}`,
    apiRequestInit({ method: "DELETE" }),
  );
  if (!res.ok) {
    const err = await res.json().catch(() => ({}));
    throw new Error(err?.error?.message ?? `Erreur ${res.status}`);
  }
  return res.json();
}

// ── Phase 25B → Phase 37A — Profil Public Acteur ──────────────────────────
// Redirigé vers api.ts pour éviter la duplication (Phase 37A).
// L'ancien type ActorProfile est remplacé par la version enrichie dans api.ts.

export type { ActorProfile } from "./api";
export { getActorProfile } from "./api";
