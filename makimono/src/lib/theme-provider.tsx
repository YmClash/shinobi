"use client";

// ═══════════════════════════════════════════════════════════════
// SHINOBI — Makimono · ThemeProvider (Phase D3 — SSR sans flash) 🎨
//
// - Le thème est un « store externe » (localStorage) lu via
//   `useSyncExternalStore` : rendu serveur = thème par défaut, client =
//   valeur stockée, sans mismatch d'hydratation ni contenu masqué.
// - `data-theme` est déjà posé avant l'hydratation par THEME_INIT_SCRIPT
//   (layout.tsx) ; l'effet ne fait que le resynchroniser.
// - L'événement natif `storage` ne se déclenche QUE dans les autres
//   onglets → bus d'écouteurs interne notifié par `setTheme`.
// ═══════════════════════════════════════════════════════════════

import { createContext, useContext, useEffect, useSyncExternalStore, type ReactNode } from "react";
import { DEFAULT_THEME, THEME_STORAGE_KEY, isTheme, type Theme } from "@/lib/theme";

export type { Theme } from "@/lib/theme";

export const THEMES: { id: Theme; label: string; icon: string; description: string }[] = [
  { id: "ninja", label: "Ninja", icon: "🥷", description: "Noir profond, accents rouge sang" },
  { id: "cyberpunk", label: "Cyberpunk", icon: "⚡", description: "Néons violet/cyan sur fond sombre" },
  { id: "glass", label: "Glassmorphism", icon: "💎", description: "Surfaces floues semi-transparentes" },
  { id: "scroll", label: "Parchemin", icon: "📜", description: "Tons sépia, texture papier ancien" },
];

// ── Store externe (localStorage + bus interne) ───────────────────

const listeners = new Set<() => void>();
/** Repli mémoire si localStorage est indisponible (écriture refusée). */
let memoryTheme: Theme | null = null;

function readStoredTheme(): Theme {
  try {
    const saved = localStorage.getItem(THEME_STORAGE_KEY);
    if (isTheme(saved)) return saved;
  } catch {
    // localStorage indisponible (navigation privée, stockage bloqué)
  }
  return memoryTheme ?? DEFAULT_THEME;
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  // Autres onglets : événement natif (valeur validée à la lecture).
  const onStorage = (e: StorageEvent) => {
    if (e.key === null || e.key === THEME_STORAGE_KEY) listener();
  };
  window.addEventListener("storage", onStorage);
  return () => {
    listeners.delete(listener);
    window.removeEventListener("storage", onStorage);
  };
}

function writeTheme(theme: Theme): void {
  memoryTheme = theme;
  try {
    localStorage.setItem(THEME_STORAGE_KEY, theme);
  } catch {
    // Stockage refusé : le repli mémoire garde le choix pour cette session.
  }
  // Onglet courant : l'événement `storage` ne se déclenche pas → bus interne.
  listeners.forEach((l) => l());
}

const getServerSnapshot = (): Theme => DEFAULT_THEME;

// ── Contexte ─────────────────────────────────────────────────────

interface ThemeContextType {
  theme: Theme;
  setTheme: (theme: Theme) => void;
}

const ThemeContext = createContext<ThemeContextType | undefined>(undefined);

export function ThemeProvider({ children }: { children: ReactNode }) {
  const theme = useSyncExternalStore(subscribe, readStoredTheme, getServerSnapshot);

  // Synchronisation DOM (aucun setState) : déjà posé avant hydratation par le script.
  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
  }, [theme]);

  return (
    <ThemeContext.Provider value={{ theme, setTheme: writeTheme }}>
      {children}
    </ThemeContext.Provider>
  );
}

export function useTheme() {
  const context = useContext(ThemeContext);
  if (!context) {
    // Safe fallback for SSR / static generation
    return { theme: DEFAULT_THEME, setTheme: () => {} };
  }
  return context;
}
