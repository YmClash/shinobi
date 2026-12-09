// ═══════════════════════════════════════════════════════════════
// SHINOBI — Explorer API (Phase 6)
// Types and fetch helpers for the Code Explorer routes
// ═══════════════════════════════════════════════════════════════

import { buildRepoPrefix, getBaseUrl, readClientToken } from "./api";

// ── Types ────────────────────────────────────────────────────

export interface TreeEntryItem {
  name: string;
  path: string;
  kind: "file" | "directory";
  size: number | null;
}

export interface HeadCommitMeta {
  sha: string;
  description: string;
}

/** Response discriminante de l'API /tree/{revision} */
export type ExplorerResponse =
  | {
      kind: "directory";
      revision: string;
      path: string;
      entries: TreeEntryItem[];
      count: number;
      /** Phase D6-fix2 : métadonnées du commit pointé par `revision` (VCS). */
      head_commit?: HeadCommitMeta | null;
    }
  | {
      kind: "file";
      revision: string;
      path: string;
      size: number;
      is_text: boolean;
      language: string | null;
      content_b64: string;
    };

export interface RefItem {
  name: string;
  target: string;
}

export interface RefsResponse {
  branches: RefItem[];
  tags: RefItem[];
  total: number;
}

// ── Decode base64 → string (UTF-8) ───────────────────────────

export function decodeBase64(b64: string): string {
  try {
    return decodeURIComponent(
      atob(b64)
        .split("")
        .map((c) => "%" + c.charCodeAt(0).toString(16).padStart(2, "0"))
        .join("")
    );
  } catch {
    return atob(b64);
  }
}

// ── API Functions ────────────────────────────────────────────

/**
 * GET /api/v1/repos/{owner}/{repo}/tree/{revision}?path={path}
 *
 * Retourne soit une liste de répertoire (kind="directory") soit
 * le contenu d'un fichier (kind="file") — un seul appel suffit.
 */
export async function exploreTree(
  owner: string,
  repo: string,
  revision: string,
  path: string = "",
  token?: string | null,
): Promise<ExplorerResponse> {
  const prefix = buildRepoPrefix(owner, repo);
  const pathParam = path ? `?path=${encodeURIComponent(path)}` : "";
  const url = `${getBaseUrl()}${prefix}/tree/${encodePathSegments(revision)}${pathParam}`;
  const effectiveToken = token !== undefined ? token : readClientToken();
  const headers: Record<string, string> = {};
  if (effectiveToken) headers["Authorization"] = `Bearer ${effectiveToken}`;

  const res = await fetch(url, {
    headers,
    cache: "no-store",
  });
  if (!res.ok) {
    const text = await res.text().catch(() => "Unknown error");
    throw new Error(`Explorer API error ${res.status}: ${text}`);
  }
  return res.json() as Promise<ExplorerResponse>;
}

/**
 * GET /api/v1/repos/{owner}/{repo}/refs
 */
export async function listRefs(
  owner: string,
  repo: string,
  token?: string | null,
): Promise<RefsResponse> {
  const prefix = buildRepoPrefix(owner, repo);
  const url = `${getBaseUrl()}${prefix}/refs`;
  const effectiveToken = token !== undefined ? token : readClientToken();
  const headers: Record<string, string> = {};
  if (effectiveToken) headers["Authorization"] = `Bearer ${effectiveToken}`;

  const res = await fetch(url, {
    headers,
    cache: "no-store",
  });
  if (!res.ok) {
    const text = await res.text().catch(() => "Unknown error");
    throw new Error(`Refs API error ${res.status}: ${text}`);
  }
  return res.json() as Promise<RefsResponse>;
}


// ── Helpers ──────────────────────────────────────────────────

/** Encode chaque segment séparé par `/` sans encoder les slashes eux-mêmes. */
export function encodePathSegments(value: string): string {
  return value
    .split("/")
    .map((seg) => encodeURIComponent(seg))
    .join("/");
}

/**
 * Résout la revision (branche/tag) et le chemin fichier à partir
 * des segments bruts du catch-all `[...tree]`.
 *
 * Algorithme : normalise les segments (décodage `%2F` éventuel d'URLs
 * legacy) puis teste les segments cumulés du plus long au plus court
 * contre la liste des refs connues. Le premier match est la branche,
 * le reste est le chemin fichier.
 *
 * Exemple :
 *   segments = ["feature", "login", "src", "main.rs"]
 *   knownRefs = ["main", "feature/login"]
 *   → { revision: "feature/login", path: "src/main.rs" }
 */
export function resolveRevisionAndPath(
  treeSegments: string[],
  knownRefs: string[]
): { revision: string; path: string } {
  // Normaliser les segments (ex. URL contenant `%2F` comme `feat%2Fd6-test`)
  const normalizedSegments = treeSegments.flatMap((seg) => {
    let decoded = seg;
    try {
      decoded = decodeURIComponent(seg);
    } catch {
      // Conserver tel quel si séquence `%` invalide
    }
    return decoded.split("/").filter(Boolean);
  });
  const segments =
    normalizedSegments.length > 0 ? normalizedSegments : treeSegments;

  // Tester du plus long au plus court pour matcher la ref la plus spécifique
  for (let i = segments.length; i >= 1; i--) {
    const candidate = segments.slice(0, i).join("/");
    if (knownRefs.includes(candidate)) {
      return {
        revision: candidate,
        path: segments.slice(i).join("/"),
      };
    }
  }
  // Fallback : premier segment = revision (comportement original)
  return {
    revision: segments[0],
    path: segments.slice(1).join("/"),
  };
}

/** Construit l'URL de navigation vers un chemin dans le dépôt.
 *  Les slashes dans `revision` sont conservés (catch-all `[...tree]`). */
export function buildTreeUrl(
  owner: string,
  repo: string,
  revision: string,
  path: string = ""
): string {
  const base = `/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/tree/${encodePathSegments(revision)}`;
  const pathSuffix = path ? `/${encodePathSegments(path)}` : "";
  return base + pathSuffix;
}

/** Construit les segments du breadcrumb depuis un chemin complet. */
export function buildBreadcrumbs(
  owner: string,
  repo: string,
  revision: string,
  path: string
): Array<{ label: string; href: string }> {
  const crumbs: Array<{ label: string; href: string }> = [
    { label: owner, href: `/${owner}` },
    { label: repo, href: `/${owner}/${repo}` },
    { label: revision, href: buildTreeUrl(owner, repo, revision) },
  ];

  if (!path) return crumbs;

  const parts = path.split("/").filter(Boolean);
  let accumulated = "";
  for (const part of parts) {
    accumulated = accumulated ? `${accumulated}/${part}` : part;
    crumbs.push({
      label: part,
      href: buildTreeUrl(owner, repo, revision, accumulated),
    });
  }

  return crumbs;
}

