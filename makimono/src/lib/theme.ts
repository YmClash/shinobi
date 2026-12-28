// ═══════════════════════════════════════════════════════════════
// SHINOBI — Makimono · Thèmes (Phase D3 — SSR sans flash) 🎨
//
// Module partagé serveur/client (pas de "use client") : liste blanche des
// thèmes, clé localStorage et script constant d'initialisation exécuté
// avant l'hydratation (`next/script` strategy="beforeInteractive").
//
// ⚠️ Le script est une CONSTANTE du dépôt : aucun contenu utilisateur,
// LLM ou Markdown n'y est jamais interpolé.
// ═══════════════════════════════════════════════════════════════

/** Identifiants autorisés (le thème « Parchemin » a l'id `scroll`). */
export const THEME_IDS = ["ninja", "cyberpunk", "glass", "scroll"] as const;

export type Theme = (typeof THEME_IDS)[number];

export const DEFAULT_THEME: Theme = "ninja";

export const THEME_STORAGE_KEY = "shinobi-theme";

/** Valide une valeur lue (localStorage, événement `storage`…) contre la liste blanche. */
export function isTheme(value: unknown): value is Theme {
  return typeof value === "string" && (THEME_IDS as readonly string[]).includes(value);
}

/**
 * Pose `data-theme` sur `<html>` avant le premier rendu : pas de flash du
 * thème par défaut. `try/catch` : localStorage peut être indisponible
 * (navigation privée, cookies bloqués) → on garde le thème par défaut.
 */
export const THEME_INIT_SCRIPT = `(function(){try{var t=localStorage.getItem(${JSON.stringify(
  THEME_STORAGE_KEY,
)});if(${JSON.stringify(THEME_IDS)}.indexOf(t)!==-1){document.documentElement.setAttribute("data-theme",t);}}catch(e){}})();`;

