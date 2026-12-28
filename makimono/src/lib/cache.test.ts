import { afterEach, describe, it } from "node:test";
import assert from "node:assert/strict";
import {
  CacheTTL,
  clearCache,
  dedupeInFlight,
  getCached,
  getCacheToken,
  inFlightSize,
  invalidateCache,
  invalidateCacheByPrefix,
  setCacheIfFresh,
} from "./cache";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

afterEach(() => {
  clearCache();
});

describe("Session 8 Ch1 — déduplication inFlight & générations cache", () => {
  it("partage une unique promesse entre appels concurrents (StrictMode / frères) puis nettoie", async () => {
    let calls = 0;
    const gate = deferred<string>();
    const fetcher = () => {
      calls += 1;
      return gate.promise;
    };

    const p1 = dedupeInFlight("repos:naruto", fetcher);
    const p2 = dedupeInFlight("repos:naruto", fetcher);
    assert.strictEqual(p1, p2);
    assert.equal(calls, 1);
    assert.equal(inFlightSize(), 1);

    gate.resolve("ok-payload");
    const [r1, r2] = await Promise.all([p1, p2]);
    assert.equal(r1, "ok-payload");
    assert.equal(r2, "ok-payload");
    // Laisser tourner le microtask de nettoyage `.then(cleanup, cleanup)`
    await Promise.resolve();
    assert.equal(inFlightSize(), 0);
  });

  it("nettoie inFlight après une erreur et autorise une nouvelle tentative immédiate", async () => {
    let calls = 0;
    const failing = dedupeInFlight("issues:fail", async () => {
      calls += 1;
      throw new Error("boom");
    });

    await assert.rejects(() => failing, /boom/);
    await Promise.resolve();
    assert.equal(inFlightSize(), 0);

    const retry = await dedupeInFlight("issues:fail", async () => {
      calls += 1;
      return "recovered";
    });
    assert.equal(retry, "recovered");
    assert.equal(calls, 2);
  });

  it("force: true remplace inFlight et empêche une ancienne requête lente d'écraser le cache", async () => {
    const slow = deferred<string>();
    const fast = deferred<string>();

    // 1. Requête initiale lente
    const pSlow = dedupeInFlight("mr:16", () => slow.promise);
    const tokenSlow = getCacheToken("mr:16");

    // 2. Refetch forcé qui résout plus vite
    const pFast = dedupeInFlight("mr:16", () => fast.promise, { force: true });
    const tokenFast = getCacheToken("mr:16");
    assert.notStrictEqual(pSlow, pFast);

    fast.resolve("fresh-data");
    const fastRes = await pFast;
    assert.equal(setCacheIfFresh("mr:16", fastRes, tokenFast), true);
    assert.equal(getCached("mr:16", CacheTTL.MEDIUM), "fresh-data");

    // 3. L'ancienne requête lente résout ensuite → refusée par `setCacheIfFresh`
    slow.resolve("stale-data");
    await pSlow;
    assert.equal(setCacheIfFresh("mr:16", "stale-data", tokenSlow), false);
    assert.equal(getCached("mr:16", CacheTTL.MEDIUM), "fresh-data");
    await Promise.resolve();
    assert.equal(inFlightSize(), 0);
  });

  it("clearCache et invalidateCacheByPrefix bloquent toute réécriture tardive après logout ou mutation", async () => {
    const beforeLogout = deferred<string>();
    const pLogout = dedupeInFlight("repos:private", () => beforeLogout.promise);
    const tokenLogout = getCacheToken("repos:private");

    clearCache();
    assert.equal(inFlightSize(), 0);

    beforeLogout.resolve("leaked-private-repo");
    await pLogout;
    assert.equal(setCacheIfFresh("repos:private", "leaked-private-repo", tokenLogout), false);
    assert.equal(getCached("repos:private", CacheTTL.LONG), null);

    // Même garantie pour invalidateCache et invalidateCacheByPrefix sur une clé en vol
    const pendingIssue = deferred<string>();
    const pIssue = dedupeInFlight("issues:naruto/kunai-calc:open", () => pendingIssue.promise);
    const tokenIssue = getCacheToken("issues:naruto/kunai-calc:open");

    invalidateCacheByPrefix("issues:naruto/kunai-calc");
    assert.equal(inFlightSize(), 0);

    pendingIssue.resolve("old-issues");
    await pIssue;
    assert.equal(setCacheIfFresh("issues:naruto/kunai-calc:open", "old-issues", tokenIssue), false);
    assert.equal(getCached("issues:naruto/kunai-calc:open", CacheTTL.SHORT), null);

    // invalidateCache ciblé
    const pendingOne = deferred<string>();
    const pOne = dedupeInFlight("one:key", () => pendingOne.promise);
    const tokenOne = getCacheToken("one:key");
    invalidateCache("one:key");
    pendingOne.resolve("stale");
    await pOne;
    assert.equal(setCacheIfFresh("one:key", "stale", tokenOne), false);
  });
});

