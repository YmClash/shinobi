import { afterEach, describe, it } from "node:test";
import assert from "node:assert/strict";
import { ApiError, getRepository, SHINOBI_JWT_KEY } from "./api";
import { listRefs } from "./explorer-api";
import {
  apiRequestInit,
  clearStoredUser,
  fetchMe,
  getStoredUser,
  isSessionInvalidError,
  logout,
  purgeLegacyJwt,
  setStoredUser,
  type AuthActor,
} from "./auth";

const SAMPLE_ACTOR: AuthActor = {
  id: "00000000-0000-0000-0000-000000000001",
  handle: "naruto",
  display_name: "Naruto-Dev",
  actor_type: "human",
  email: "naruto@jjshinobi.dev",
  avatar_url: null,
  created_at: "2026-01-01T00:00:00Z",
};

const originalFetch = globalThis.fetch;
const hadWindow = Object.prototype.hasOwnProperty.call(globalThis, "window");
const originalWindow = (globalThis as Record<string, unknown>).window;
const hadLocalStorage = Object.prototype.hasOwnProperty.call(globalThis, "localStorage");
const originalLocalStorage = (globalThis as Record<string, unknown>).localStorage;

function installFakeBrowserStorage() {
  const store = new Map<string, string>();
  const storage = {
    getItem: (k: string) => store.get(k) ?? null,
    setItem: (k: string, v: string) => {
      store.set(k, String(v));
    },
    removeItem: (k: string) => {
      store.delete(k);
    },
  };
  (globalThis as Record<string, unknown>).window = {};
  (globalThis as Record<string, unknown>).localStorage = storage;
  return store;
}

afterEach(() => {
  globalThis.fetch = originalFetch;
  if (hadWindow) {
    (globalThis as Record<string, unknown>).window = originalWindow;
  } else {
    delete (globalThis as Record<string, unknown>).window;
  }
  if (hadLocalStorage) {
    (globalThis as Record<string, unknown>).localStorage = originalLocalStorage;
  } else {
    delete (globalThis as Record<string, unknown>).localStorage;
  }
});

describe("Phase P6 — auth client & cookie HttpOnly helpers", () => {
  it("distingue 401/404 (session invalide) des erreurs 403/5xx/réseau", () => {
    assert.equal(isSessionInvalidError(new ApiError(401, "Unauthorized")), true);
    assert.equal(isSessionInvalidError(new ApiError(404, "Not found")), true);
    assert.equal(isSessionInvalidError(new ApiError(403, "Forbidden")), false);
    assert.equal(isSessionInvalidError(new ApiError(500, "Internal")), false);
    assert.equal(isSessionInvalidError(new ApiError(503, "Unavailable")), false);
    assert.equal(isSessionInvalidError(new TypeError("Failed to fetch")), false);
    assert.equal(isSessionInvalidError(new Error("boom")), false);
  });

  it("apiRequestInit impose credentials same-origin sans jamais injecter Authorization", () => {
    const init = apiRequestInit({ method: "POST", cache: "no-store" });
    assert.equal(init.credentials, "same-origin");
    assert.equal(init.method, "POST");
    assert.equal(init.cache, "no-store");
    const headers = init.headers as Record<string, string>;
    assert.equal(headers["Content-Type"], "application/json");
    assert.equal(headers["Authorization"], undefined);
  });

  it("purgeLegacyJwt retire uniquement shinobi_jwt et préserve le cache UX shinobi_user", () => {
    const store = installFakeBrowserStorage();
    store.set(SHINOBI_JWT_KEY, "legacy-jwt-value");
    setStoredUser(SAMPLE_ACTOR);

    purgeLegacyJwt();
    assert.equal(store.has(SHINOBI_JWT_KEY), false);
    assert.deepEqual(getStoredUser(), SAMPLE_ACTOR);

    clearStoredUser();
    assert.equal(store.has("shinobi_user"), false);
    assert.equal(getStoredUser(), null);
  });

  it("fetchMe et logout envoient credentials same-origin et propagent ApiError(status)", async () => {
    installFakeBrowserStorage();
    const calls: Array<{ url: string; init?: RequestInit }> = [];
    globalThis.fetch = (async (input: string | URL | Request, init?: RequestInit) => {
      calls.push({ url: String(input), init });
      if (calls.length === 1) return new Response("nope", { status: 401 });
      if (calls.length === 2) return new Response("down", { status: 503 });
      return new Response(JSON.stringify({ logged_out: true }), { status: 200 });
    }) as typeof fetch;

    await assert.rejects(
      () => fetchMe(),
      (err: unknown) => err instanceof ApiError && err.status === 401,
    );
    await assert.rejects(
      () => fetchMe(),
      (err: unknown) => err instanceof ApiError && err.status === 503,
    );
    await logout();

    assert.equal(calls[0].url, "/api/v1/auth/me");
    assert.equal(calls[0].init?.credentials, "same-origin");
    assert.equal((calls[0].init?.headers as Record<string, string>)["Authorization"], undefined);
    assert.equal(calls[2].url, "/api/v1/auth/logout");
    assert.equal(calls[2].init?.method, "POST");
    assert.equal(calls[2].init?.credentials, "same-origin");
  });

  it("n'attache Authorization Bearer que côté SSR (jamais côté navigateur)", async () => {
    const calls: Array<{ init?: RequestInit }> = [];
    globalThis.fetch = (async (_input: string | URL | Request, init?: RequestInit) => {
      calls.push({ init });
      return new Response(JSON.stringify({ branches: [], tags: [], total: 0 }), { status: 200 });
    }) as typeof fetch;

    // 1. SSR (window absent) → relaie serverToken
    await getRepository("naruto", "bankai", "ssr-jwt");
    await listRefs("naruto", "bankai", "ssr-jwt");
    assert.equal((calls[0].init?.headers as Record<string, string>)["Authorization"], "Bearer ssr-jwt");
    assert.equal((calls[1].init?.headers as Record<string, string>)["Authorization"], "Bearer ssr-jwt");

    // 2. Navigateur (window présent) → ignore même un token passé explicitement
    installFakeBrowserStorage();
    await getRepository("naruto", "bankai", "should-not-be-sent");
    await listRefs("naruto", "bankai", "should-not-be-sent");
    assert.equal(calls[2].init?.credentials, "same-origin");
    assert.equal((calls[2].init?.headers as Record<string, string>)["Authorization"], undefined);
    assert.equal(calls[3].init?.credentials, "same-origin");
    assert.equal((calls[3].init?.headers as Record<string, string>)["Authorization"], undefined);
  });
});

