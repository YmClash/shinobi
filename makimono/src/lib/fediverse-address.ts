// ═══════════════════════════════════════════════════════════════
// SHINOBI — Makimono · Fediverse Address Helpers (Session 8 Ch3) 🌐
//
// Découpe une adresse ActivityPub (`@handle@domain`) en deux segments
// distincts afin qu'aucune chaîne contiguë `user@domain` n'apparaisse
// dans le HTML SSR ni dans le payload RSC Flight (neutralisation de
// Cloudflare Email Address Obfuscation et zéro mismatch React 19).
// ═══════════════════════════════════════════════════════════════

export interface ParsedFediverseAddress {
  handle: string;
  domain: string | null;
}

/**
 * Extrait `{ handle, domain }` depuis une adresse Fediverse brute
 * (ex. `@naruto@jjshinobi.dev`, `naruto@jjshinobi.dev`, `@naruto`).
 */
export function parseFediverseAddress(
  raw: string | null | undefined,
  fallbackHandle: string,
): ParsedFediverseAddress {
  const cleanFallback = fallbackHandle.trim().replace(/^@+/, "");
  const trimmed = (raw ?? "").trim();
  if (!trimmed) {
    return { handle: cleanFallback, domain: null };
  }

  const withoutLeadingAt = trimmed.replace(/^@+/, "");
  const atIndex = withoutLeadingAt.indexOf("@");
  if (atIndex === -1) {
    return {
      handle: withoutLeadingAt || cleanFallback,
      domain: null,
    };
  }

  const handle = withoutLeadingAt.slice(0, atIndex).trim() || cleanFallback;
  const domain = withoutLeadingAt.slice(atIndex + 1).trim() || null;
  return { handle, domain };
}

/**
 * Reconstruit la chaîne complète (`@handle@domain` ou `@handle`) uniquement
 * côté client lors d'un clic sur « Copier » (jamais appelé dans le HTML SSR).
 */
export function formatFediverseAddress(handle: string, domain: string | null): string {
  return domain ? `@${handle}@${domain}` : `@${handle}`;
}
