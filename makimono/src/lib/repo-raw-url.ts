// ═══════════════════════════════════════════════════════════════
// Phase P5 — Résolution sécurisée d'URLs `raw` pour fichiers dépôt 🖼️🔒
//
// Réécrit les chemins relatifs d'images dans les aperçus Markdown
// (`README.md`, `docs/*.md`…) vers la route même origine Taijutsu :
//   `/api/v1/repos/{owner}/{repo}/raw/{revision}?path={encoded}`
//
// Sécurité :
// - Réservé exclusivement aux fichiers du dépôt (`CodeViewer` via
//   `ExplorerFileClient`), JAMAIS aux contenus générés par un LLM.
// - Refuse tout path traversal (`..` hors racine), encodage trompeur
//   (`%2e%2e`, `%252e%252e`, `%5c`, `%00`), backslashes `\`, chemins
//   internes VCS (`.jj`, `.git`), protocoles relatifs (`//hôte`) et
//   schémas dangereux (`javascript:`, `data:`, `vbscript:`, `file:`).
// - Encode `revision` segment par segment (préserve `/` dans
//   `feat/d6-test`, `kage-bunshin/…` sans produire de `%2F` qui casse
//   le proxy Next.js).
// ═══════════════════════════════════════════════════════════════

import { encodePathSegments } from "./explorer-api";

export interface RepoFileContext {
  owner: string;
  repo: string;
  revision: string;
  /** Chemin relatif au dépôt du fichier Markdown courant (ex: "README.md" ou "docs/guide/intro.md"). */
  currentFilePath: string;
}

const HTTP_SCHEME = /^https?:/i;
const ANY_SCHEME = /^[a-z][a-z0-9+.-]*:/i;
const CONTROL_CHARS = /[\u0000-\u001F\u007F]/;
const RASTER_IMAGE_EXT = /\.(png|jpe?g|gif|webp|avif|ico)$/i;
const SVG_IMAGE_EXT = /\.svg$/i;

/** Vrai si le chemin correspond à une image raster affichable via `<img>`. */
export function isRasterImagePath(path: string): boolean {
  const clean = path.split(/[?#]/, 1)[0] ?? "";
  return RASTER_IMAGE_EXT.test(clean);
}

/** Vrai si le chemin correspond à un fichier SVG. */
export function isSvgPath(path: string): boolean {
  const clean = path.split(/[?#]/, 1)[0] ?? "";
  return SVG_IMAGE_EXT.test(clean);
}

/**
 * Construit l'URL same-origin vers l'endpoint Taijutsu `raw` pour un chemin
 * déjà normalisé relatif à la racine du dépôt.
 *
 * `revision` est encodé segment par segment (ex. `feat/d6-test` conserve `/`).
 */
export function buildRepoRawUrl(
  owner: string,
  repo: string,
  revision: string,
  repoRelativePath: string,
): string {
  const cleanPath = repoRelativePath.replace(/^\/+/, "");
  if (!owner || !repo || !revision || !cleanPath) return "";
  const revSegments = encodePathSegments(revision);
  return `/api/v1/repos/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/raw/${revSegments}?path=${encodeURIComponent(cleanPath)}`;
}

/**
 * Vérifie si un chemin contient des séquences percent-encodées qui introduisent
 * des traversées (`..`), séparateurs (`\`, `/`) ou caractères de contrôle après
 * décodage itératif (ex. `%2e%2e`, `%252e%252e`, `%5c`, `%00`).
 */
function hasSuspiciousPercentEncoding(rawPath: string): boolean {
  // 1) Vérifier si un segment brut différent de ".." se décode en ".." ou contient `/` ou `\`
  for (const rawSeg of rawPath.split("/")) {
    let cur = rawSeg;
    for (let pass = 0; pass < 3; pass++) {
      let next: string;
      try {
        next = decodeURIComponent(cur);
      } catch {
        // Premier passage invalide → séquence `%` malformée : refuser.
        // Passages suivants : un `%` littéral légitime (ex. `100%25.png` → `100%.png`)
        // ne doit pas être bloqué.
        if (pass === 0) return true;
        break;
      }
      if (CONTROL_CHARS.test(next) || next.includes("\\")) {
        return true;
      }
      if (next !== rawSeg && (next === ".." || next.includes("/") || next.includes(".."))) {
        return true;
      }
      const lower = next.toLowerCase();
      if (lower === ".jj" || lower === ".git") {
        return true;
      }
      if (next === cur) break;
      cur = next;
    }
  }
  return false;
}

/**
 * Résout une source d'image Markdown (`src`) dans le contexte d'un fichier du dépôt.
 *
 * - URL `http://` ou `https://` : renvoyée telle quelle.
 * - Chemin relatif (`docs/a.png`, `./a.png`, `../img/a.png`) ou racine dépôt (`/docs/a.png`) :
 *   normalisé et réécrit vers `/api/v1/repos/{owner}/{repo}/raw/{revision}?path=…`.
 * - Toute tentative de traversal, chemin VCS (`.jj`, `.git`), protocole implicite (`//…`)
 *   ou schéma non autorisé (`javascript:`, `data:`, `mailto:`…) renvoie `""` (neutralisé).
 */
export function resolveRepoRawImageUrl(src: string, ctx: RepoFileContext): string {
  const trimmed = src.trim();
  if (!trimmed || CONTROL_CHARS.test(trimmed)) return "";

  // URL externe HTTP(S) conservée intacte
  if (HTTP_SCHEME.test(trimmed)) return trimmed;

  // Ancres, protocole relatif `//hôte` ou schémas non-HTTP rejetés
  if (trimmed.startsWith("#") || trimmed.startsWith("//") || ANY_SCHEME.test(trimmed)) {
    return "";
  }

  // Retirer éventuels `?query` (ex: `?raw=true`) et `#fragment` (ex: `#gh-dark-mode-only`)
  const pathPart = trimmed.split(/[?#]/, 1)[0] ?? "";
  if (!pathPart || pathPart.includes("\\") || CONTROL_CHARS.test(pathPart)) {
    return "";
  }

  // Défense en profondeur contre `%2e%2e`, `%252e%252e`, `%5c`, `%00`, `.jj`, `.git`
  if (hasSuspiciousPercentEncoding(pathPart)) {
    return "";
  }

  // Décodage prudent du chemin (ex. `%20` → espace réel dans le dépôt)
  let decodedPath: string;
  try {
    decodedPath = decodeURIComponent(pathPart);
  } catch {
    return "";
  }

  if (
    !decodedPath ||
    decodedPath.startsWith("//") ||
    decodedPath.includes("\\") ||
    CONTROL_CHARS.test(decodedPath)
  ) {
    return "";
  }

  // Point de départ : racine du dépôt si chemin `/…`, sinon répertoire du fichier courant
  const stack: string[] = [];
  if (!decodedPath.startsWith("/")) {
    const fileParts = ctx.currentFilePath
      .replace(/^\/+/, "")
      .split("/")
      .filter((s) => s.length > 0 && s !== ".");
    // Retirer le nom du fichier courant pour garder son dossier parent
    fileParts.pop();
    for (const part of fileParts) {
      const lower = part.toLowerCase();
      if (part === ".." || part.includes("\\") || lower === ".jj" || lower === ".git") {
        return "";
      }
      stack.push(part);
    }
  }

  // Résolution des segments avec garde-fou anti-échappement
  for (const seg of decodedPath.split("/")) {
    if (seg === "" || seg === ".") continue;
    if (seg === "..") {
      if (stack.length === 0) {
        return "";
      }
      stack.pop();
      continue;
    }
    const lower = seg.toLowerCase();
    if (lower === ".jj" || lower === ".git") {
      return "";
    }
    stack.push(seg);
  }

  if (stack.length === 0) return "";

  return buildRepoRawUrl(ctx.owner, ctx.repo, ctx.revision, stack.join("/"));
}

