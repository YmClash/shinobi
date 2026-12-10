// ═══════════════════════════════════════════════════════════════
// SHINOBI — Git Smart HTTP URL helpers (Proxy Git jjshinobi.dev) 🌐
//
// Défaut UI (Option 1B) : `https://api.jjshinobi.dev` — le trafic Git
// arrive directement sur Taijutsu (:3000) pour les gros pushs et le
// streaming side-band D2, tandis que `https://jjshinobi.dev` proxie
// aussi les 3 routes Git Smart HTTP via `next.config.ts` (`beforeFiles`).
//
// Pour basculer l'UI sur le domaine principal (ex. déploiement Hetzner
// avec reverse-proxy Caddy/Nginx routant Git vers :3000), définir :
//   NEXT_PUBLIC_GIT_URL=https://jjshinobi.dev
// ═══════════════════════════════════════════════════════════════

export const DEFAULT_GIT_BASE_URL = "https://api.jjshinobi.dev";

/**
 * Normalise l'URL de base Git via `new URL()` (jamais par concaténation brute) :
 * - ajoute `https://` uniquement si aucun schéma `http://` ou `https://` n'est présent ;
 * - supprime les `/` finaux du chemin ;
 * - replie sur `DEFAULT_GIT_BASE_URL` si la valeur est vide ou utilise un schéma non HTTP(S).
 */
export function normalizeGitBaseUrl(raw?: string | null): URL {
  const trimmed = (raw ?? "").trim();
  const candidate = trimmed.length > 0 ? trimmed : DEFAULT_GIT_BASE_URL;
  const withScheme = /^https?:\/\//i.test(candidate)
    ? candidate
    : `https://${candidate.replace(/^\/+/, "")}`;

  try {
    const parsed = new URL(withScheme);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      return new URL(DEFAULT_GIT_BASE_URL);
    }
    parsed.pathname = parsed.pathname.replace(/\/+$/, "");
    parsed.search = "";
    parsed.hash = "";
    return parsed;
  } catch {
    return new URL(DEFAULT_GIT_BASE_URL);
  }
}

/**
 * Retourne l'URL Git Smart HTTP pour `clone` / `push` (`{base}/{owner}/{repo}.git`).
 *
 * Configurable via `NEXT_PUBLIC_GIT_URL` (défaut : `https://api.jjshinobi.dev`).
 */
export function getGitCloneUrl(
  owner: string,
  repo: string,
  baseUrlOverride?: string | null,
): string {
  const url = normalizeGitBaseUrl(baseUrlOverride ?? process.env.NEXT_PUBLIC_GIT_URL);
  const basePath = url.pathname.replace(/\/+$/, "");
  const cleanRepo = repo.endsWith(".git") ? repo.slice(0, -4) : repo;
  url.pathname = `${basePath}/${encodeURIComponent(owner)}/${encodeURIComponent(cleanRepo)}.git`;
  return url.toString();
}

/**
 * Retourne l'URL Git Smart HTTP avec identifiants intégrés
 * (`https://{owner}:{pat}@{host}/{owner}/{repo}.git`) via `new URL()`.
 */
export function getGitCloneUrlWithAuth(
  owner: string,
  repo: string,
  patPlaceholder = "VOTRE_PAT",
  baseUrlOverride?: string | null,
): string {
  const url = new URL(getGitCloneUrl(owner, repo, baseUrlOverride));
  url.username = owner;
  url.password = patPlaceholder;
  return url.toString();
}

