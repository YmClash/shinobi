"use client";

// ═══════════════════════════════════════════════════════════════
// SHINOBI — Auth Hook (Phase 19A / P6)
// React context + hook for auth state management (cookie HttpOnly)
// ═══════════════════════════════════════════════════════════════

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import {
  type AuthActor,
  getStoredUser,
  setStoredUser,
  clearStoredUser,
  purgeLegacyJwt,
  isSessionInvalidError,
  fetchMe,
  login as apiLogin,
  logout as apiLogout,
  register as apiRegister,
} from "@/lib/auth";
import { clearCache } from "@/lib/cache";

// ── Context ──────────────────────────────────────────────────

interface AuthContextValue {
  /** Current authenticated user (null = anonymous). */
  user: AuthActor | null;
  /** True while hydrating auth state from storage/API. */
  loading: boolean;
  /** Login with email/password (le serveur pose le cookie HttpOnly). */
  login: (email: string, password: string) => Promise<void>;
  /** Register a new account (le serveur pose le cookie HttpOnly). */
  register: (data: {
    handle: string;
    display_name: string;
    email: string;
    password: string;
  }) => Promise<void>;
  /** Logout — appelle POST /api/v1/auth/logout puis purge le cache local. */
  logout: () => Promise<void>;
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
  // Compteur anti-race : ignore tout `/me` parti avant un login/logout/auth-change.
  const authSeqRef = useRef(0);

  // Instant display from cache UX non secret (localStorage), lu une fois après hydratation.
  const cachedUser = useMemo(() => (hydrated ? getStoredUser() : null), [hydrated]);

  // Bootstrap via GET /api/v1/auth/me (le cookie HttpOnly est invisible côté JS).
  useEffect(() => {
    purgeLegacyJwt();
    const seq = ++authSeqRef.current;
    let cancelled = false;
    fetchMe()
      .then((actor) => {
        if (cancelled || authSeqRef.current !== seq) return;
        setStoredUser(actor);
        setResolved({ user: actor });
      })
      .catch((err: unknown) => {
        if (cancelled || authSeqRef.current !== seq) return;
        if (isSessionInvalidError(err)) {
          // 401/404 : session absente, expirée ou acteur supprimé.
          clearStoredUser();
          setResolved({ user: null });
        } else {
          // 5xx / erreur réseau transitoire : conserver le cache UX sans déconnecter.
          setResolved((prev) => prev ?? { user: getStoredUser() });
        }
      });
    return () => {
      cancelled = true;
    };
  }, []);

  // Connexion hors provider (callback OAuth GitHub) : la page émet `auth-change`
  // après que le serveur a posé le cookie HttpOnly et que le cache UX est mis à jour.
  useEffect(() => {
    const onAuthChange = () => {
      authSeqRef.current += 1;
      purgeLegacyJwt();
      clearCache();
      setResolved({ user: getStoredUser() });
    };
    window.addEventListener("auth-change", onAuthChange);
    return () => window.removeEventListener("auth-change", onAuthChange);
  }, []);

  // ── Dérivation ──────────────────────────────────────────────
  const user = resolved ? resolved.user : cachedUser;
  const loading = !hydrated || resolved === null;

  const login = useCallback(async (email: string, password: string) => {
    const result = await apiLogin({ email, password });
    authSeqRef.current += 1;
    purgeLegacyJwt();
    setStoredUser(result.actor);
    clearCache();
    setResolved({ user: result.actor });
  }, []);

  const register = useCallback(
    async (data: {
      handle: string;
      display_name: string;
      email: string;
      password: string;
    }) => {
      const result = await apiRegister(data);
      authSeqRef.current += 1;
      purgeLegacyJwt();
      setStoredUser(result.actor);
      clearCache();
      setResolved({ user: result.actor });
    },
    [],
  );

  const logout = useCallback(async () => {
    authSeqRef.current += 1;
    try {
      await apiLogout();
    } catch {
      // Réseau/5xx : on purge tout de même l'état UI local ; `/me` réconciliera ensuite.
    } finally {
      clearStoredUser();
      clearCache();
      setResolved({ user: null });
    }
  }, []);

  const refresh = useCallback(async () => {
    const seq = ++authSeqRef.current;
    try {
      const actor = await fetchMe();
      if (authSeqRef.current !== seq) return;
      setStoredUser(actor);
      setResolved({ user: actor });
    } catch (err: unknown) {
      if (authSeqRef.current !== seq) return;
      if (isSessionInvalidError(err)) {
        clearStoredUser();
        setResolved({ user: null });
      } else {
        setResolved((prev) => prev ?? { user: getStoredUser() });
      }
    }
  }, []);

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
