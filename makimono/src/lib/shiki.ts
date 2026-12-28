// ═══════════════════════════════════════════════════════════════
// SHINOBI — Makimono · Shiki Singleton Highlighter (Phase P4)
// Dual-theme CSS variables (`defaultColor: false`) :
//   - Thèmes sombres (Ninja / Cyberpunk / Glass) → --shiki-dark (vitesse-dark)
//   - Thème clair (Parchemin / Scroll)           → --shiki-light (github-light)
// ═══════════════════════════════════════════════════════════════

import type { BundledLanguage, Highlighter } from "shiki";

/** Source unique des thèmes Shiki (partagée avec `search/code-viewer.tsx`). */
export const SHIKI_THEMES = {
  dark: "vitesse-dark",
  light: "github-light",
} as const;

/** Liste des thèmes à précharger dans `createHighlighter`. */
export const SHIKI_BUNDLED_THEMES = [
  SHIKI_THEMES.dark,
  SHIKI_THEMES.light,
] as const;

/**
 * Options `codeToHtml` dual-theme : `defaultColor: false` émet uniquement
 * `--shiki-dark` / `--shiki-light` (et `*-bg`), pilotés par `globals.css`.
 */
export const SHIKI_DUAL_THEME_OPTIONS = {
  themes: SHIKI_THEMES,
  defaultColor: false,
} as const;

// ── Singleton pattern ────────────────────────────────────────
// Prevents re-initialising the highlighter on every request.
// Next.js module-scope caching keeps one instance across hot reloads.
// Dynamic `import("shiki")` keeps Shiki code-split when constants/helpers
// are imported from client components.

let highlighterPromise: Promise<Highlighter> | null = null;

/**
 * Languages pre-loaded by the highlighter.
 * Shiki lazy-loads grammars — only these are bundled up-front.
 */
const PRELOADED_LANGS: BundledLanguage[] = [
  "rust",
  "typescript",
  "tsx",
  "css",
  "python",
  "json",
  "toml",
  "yaml",
  "markdown",
  "bash",
  "sql",
  "html",
  "javascript",
  "jsx",
  "diff",
];

function getHighlighter(): Promise<Highlighter> {
  if (!highlighterPromise) {
    highlighterPromise = import("shiki").then(({ createHighlighter }) =>
      createHighlighter({
        themes: [...SHIKI_BUNDLED_THEMES],
        langs: PRELOADED_LANGS,
      }),
    );
  }
  return highlighterPromise;
}

/**
 * Maps file extensions / language identifiers to Shiki BundledLanguage.
 * Falls back to "text" for unknown languages.
 */
export function normalizeShikiLanguage(lang: string): BundledLanguage {
  const map: Record<string, BundledLanguage> = {
    rust: "rust",
    rs: "rust",
    typescript: "typescript",
    ts: "typescript",
    tsx: "tsx",
    javascript: "javascript",
    js: "javascript",
    jsx: "jsx",
    css: "css",
    python: "python",
    py: "python",
    json: "json",
    toml: "toml",
    yaml: "yaml",
    yml: "yaml",
    markdown: "markdown",
    md: "markdown",
    bash: "bash",
    sh: "bash",
    sql: "sql",
    html: "html",
    diff: "diff",
  };
  return map[lang.toLowerCase()] ?? ("text" as BundledLanguage);
}

/**
 * Highlights source code via Shiki.
 *
 * Uses dual themes (vitesse-dark / github-light) with `defaultColor: false`
 * so CSS custom properties (`--shiki-dark` / `--shiki-light`) adapt cleanly
 * across all 4 Makimono themes.
 *
 * @returns HTML string with `<pre class="shiki">` wrapper.
 */
export async function highlightCode(
  code: string,
  language: string,
): Promise<string> {
  const hl = await getHighlighter();
  const lang = normalizeShikiLanguage(language);

  return hl.codeToHtml(code, {
    lang,
    ...SHIKI_DUAL_THEME_OPTIONS,
  });
}
