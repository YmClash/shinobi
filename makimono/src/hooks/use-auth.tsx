"use client";

// ═══════════════════════════════════════════════════════════════
// SHINOBI — Auth Hook (Phase 19A)
// React context + hook for auth state management
// ═══════════════════════════════════════════════════════════════

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import {
  type AuthActor,
  getToken,
  getStoredUser,
  setToken,
  setStoredUser,
  clearToken,
  fetchMe,
  login as apiLogin,
  register as apiRegister,
} from "@/lib/auth";
import { invalidateCacheByPrefix } from "@/lib/cache";

// ── Context ──────────────────────────────────────────────────

interface AuthContextValue {
  /** Current authenticated user (null = anonymous). */
  user: AuthActor | null;
  /** True while hydrating auth state from storage/API. */
  loading: boolean;
  /** Login with email/password. */
  login: (email: string, password: string) => Promise<void>;
  /** Register a new account. */
  register: (data: {
    handle: string;
    display_name: string;
    email: string;
    password: string;
  }) => Promise<void>;
  /** Logout — clears token and user. */
  logout: () => void;
  /** Refresh user data from /me endpoint. */
  refresh: () => Promise<void>;
}

const AuthContext = createContext<AuthContextValue | null>(null);

// Phase D3 — « hydraté » : false au rendu serveur et à l'hydratation, true ensuite.
const noopSubscribe = () => () => { };

/** État confirmé (API /me, login, logout…) ; `null` = pas encore résolu. */
type ResolvedAuth = { user: AuthActor | null } | null;

// ── Provider ─────────────────────────────────────────────────

export function AuthProvider({ children }: { children: ReactNode }) {
  const hydrated = useSyncExternalStore(noopSubscribe, () => true, () => false);
  const [resolved, setResolved] = useState<ResolvedAuth>(null);

  // Instant display from cache (localStorage), lu une fois après hydratation.
  const storage = useMemo(
    () => (hydrated ? { hasToken: !!getToken(), cached: getStoredUser() } : null),
    [hydrated],
  );

  // Validate token against API — setState uniquement dans les callbacks asynchrones.
  useEffect(() => {
    const existingToken = getToken();
    if (!existingToken) return;
    // Synchronise le cookie SSR pour les sessions déjà connectées (dépôts privés).
    setToken(existingToken);
    let cancelled = false;
    fetchMe()
      .then((actor) => {
        setStoredUser(actor);
        if (!cancelled) setResolved({ user: actor });
      })
      .catch(() => {
        // Token expired or invalid
        clearToken();
        if (!cancelled) setResolved({ user: null });
      });
    return () => {
      cancelled = true;
    };
  }, []);

  // Connexion hors provider (callback OAuth GitHub) : la page émet `auth-change`
  // après avoir stocké le JWT → on relit le stockage (Phase D3, aucun écouteur avant).
  useEffect(() => {
    const onAuthChange = () => {
      invalidateCacheByPrefix("repos:");
      invalidateCacheByPrefix("repo:");
      setResolved({ user: getToken() ? getStoredUser() : null });
    };
    window.addEventListener("auth-change", onAuthChange);
    return () => window.removeEventListener("auth-change", onAuthChange);
  }, []);

  // ── Dérivation ──────────────────────────────────────────────
  const user = resolved ? resolved.user : storage?.hasToken ? storage.cached : null;
  const loading = !storage || (storage.hasToken && resolved === null);
  const setUser = useCallback((u: AuthActor | null) => setResolved({ user: u }), []);

  const login = useCallback(async (email: string, password: string) => {
    const result = await apiLogin({ email, password });
    setToken(result.token);
    setStoredUser(result.actor);
    invalidateCacheByPrefix("repos:");
    invalidateCacheByPrefix("repo:");
    setUser(result.actor);
  }, [setUser]);

  const register = useCallback(
    async (data: {
      handle: string;
      display_name: string;
      email: string;
      password: string;
    }) => {
      const result = await apiRegister(data);
      setToken(result.token);
      setStoredUser(result.actor);
      invalidateCacheByPrefix("repos:");
      invalidateCacheByPrefix("repo:");
      setUser(result.actor);
    },
    [setUser]
  );

  const logout = useCallback(() => {
    clearToken();
    invalidateCacheByPrefix("repos:");
    invalidateCacheByPrefix("repo:");
    setUser(null);
  }, [setUser]);

  const refresh = useCallback(async () => {
    try {
      const actor = await fetchMe();
      setUser(actor);
      setStoredUser(actor);
    } catch {
      clearToken();
      setUser(null);
    }
  }, [setUser]);

  return (
    <AuthContext.Provider value={{ user, loading, login, register, logout, refresh }}>
      {children}
    </AuthContext.Provider>
  );
}

// ── Hook ─────────────────────────────────────────────────────

/** Access auth state and actions from any component. */
export function useAuth(): AuthContextValue {
  const ctx = useContext(AuthContext);
  if (!ctx) {
    throw new Error("useAuth must be used within an AuthProvider");
  }
  return ctx;
}
