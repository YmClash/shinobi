// ═══════════════════════════════════════════════════════════════
// SHINOBI — Client-side Cache (Phase 18 / Session 8 Ch1)
//
// Cache en mémoire avec TTL (stale-while-revalidate) + déduplication
// `inFlight` des promesses concurrentes (anti-doublon StrictMode &
// composants frères) avec générations anti-contamination.
//
// Architecture :
//   Map<cacheKey, { data, timestamp }> + TTL configurable
//   Map<cacheKey, Promise<unknown>>    + déduplication `inFlight`
//   - Cache HIT : retourne immédiatement les données (stale)
//   - Background revalidation : lance le fetch en arrière-plan
//   - Cache MISS : fetch normal avec loading state
//   - InFlight HIT : partage la promesse active sans relancer de fetch
// ═══════════════════════════════════════════════════════════════

interface CacheEntry<T> {
  data: T;
  timestamp: number;
}

/** Jeton de fraîcheur capturé au départ d'une requête (anti-écrasement tardif). */
export interface CacheToken {
  clearEpoch: number;
  keyEpoch: number;
}

/** Cache global en mémoire — partagé entre tous les hooks */
const cache = new Map<string, CacheEntry<unknown>>();

/** Promesses réseau actuellement en vol — dédupliquées par clé de cache. */
const inFlight = new Map<string, Promise<unknown>>();

/** Générations d'invalidation globale (`clearCache`) et par clé (`invalidate*` / `force`). */
let clearEpoch = 0;
let opSeq = 0;
const keyEpochs = new Map<string, number>();

/** Durées TTL par défaut (ms). */
export const CacheTTL = {
  /** Données rarement modifiées (repos, refs). */
  LONG: 5 * 60 * 1000, // 5 minutes
  /** Données de contenu (tree, file, diff). */
  MEDIUM: 2 * 60 * 1000, // 2 minutes
  /** Données fréquemment modifiées (operations list, reviews). */
  SHORT: 30 * 1000, // 30 seconds
  /** Pas de cache. */
  NONE: 0,
} as const;

/** Capture le jeton de génération courant d'une clé. */
export function getCacheToken(key: string): CacheToken {
  return {
    clearEpoch,
    keyEpoch: keyEpochs.get(key) ?? 0,
  };
}

/**
 * Retourne l'entrée en cache si elle existe et n'a pas expiré.
 * Retourne null si miss ou expiré.
 */
export function getCached<T>(key: string, ttlMs: number): T | null {
  const entry = cache.get(key) as CacheEntry<T> | undefined;
  if (!entry) return null;

  const age = Date.now() - entry.timestamp;
  if (age > ttlMs) {
    // Expiré — on le garde quand même pour le stale-while-revalidate
    // mais on retourne null pour forcer un refetch
    return null;
  }

  return entry.data;
}

/**
 * Retourne l'entrée stale (même expirée) pour un affichage immédiat
 * pendant le refetch en arrière-plan.
 */
export function getStale<T>(key: string): T | null {
  const entry = cache.get(key) as CacheEntry<T> | undefined;
  return entry?.data ?? null;
}

/** Met en cache une donnée avec le timestamp actuel. */
export function setCache<T>(key: string, data: T): void {
  cache.set(key, { data, timestamp: Date.now() });
}

/**
 * Écrit dans le cache uniquement si aucune invalidation (`clearCache`,
 * `invalidateCache*` ou `force: true`) n'est survenue depuis `token`.
 */
export function setCacheIfFresh<T>(key: string, data: T, token: CacheToken): boolean {
  if (token.clearEpoch !== clearEpoch) return false;
  if ((keyEpochs.get(key) ?? 0) !== token.keyEpoch) return false;
  setCache(key, data);
  return true;
}

/**
 * Déduplique les requêtes réseau concurrentes pour une même `key` (Session 8 Ch1).
 *
 * - `!force` : réutilise la promesse déjà en vol si elle existe (StrictMode,
 *   composants frères, ticks de polling lents). La promesse partagée n'est
 *   jamais annulée au démontage d'un abonné.
 * - `force: true` (`refetch()`) : incrémente la génération de la clé pour
 *   invalider les anciennes requêtes lentes, puis lance une requête fraîche
 *   qui remplace l'entrée `inFlight`.
 * - Nettoyage identitaire (`inFlight.get(key) === promise`) afin qu'une
 *   promesse lente ne supprime jamais une promesse plus récente.
 */
export function dedupeInFlight<T>(
  key: string,
  fetcher: () => Promise<T>,
  options?: { force?: boolean },
): Promise<T> {
  const force = options?.force ?? false;
  if (!force) {
    const existing = inFlight.get(key);
    if (existing) return existing as Promise<T>;
  } else {
    keyEpochs.set(key, ++opSeq);
  }

  let promise: Promise<T>;
  try {
    promise = Promise.resolve(fetcher());
  } catch (err) {
    promise = Promise.reject(err);
  }
  inFlight.set(key, promise);

  const cleanup = () => {
    if (inFlight.get(key) === promise) {
      inFlight.delete(key);
    }
  };
  // Attacher onFulfilled + onRejected évite toute UnhandledPromiseRejection.
  promise.then(cleanup, cleanup);

  return promise;
}

/** Invalide une clé spécifique (cache + promesse en vol). */
export function invalidateCache(key: string): void {
  cache.delete(key);
  inFlight.delete(key);
  keyEpochs.set(key, ++opSeq);
}

/** Invalide toutes les clés qui commencent par le préfixe donné (cache + promesses en vol). */
export function invalidateCacheByPrefix(prefix: string): void {
  const touched = new Set<string>();
  for (const key of cache.keys()) {
    if (key.startsWith(prefix)) {
      cache.delete(key);
      touched.add(key);
    }
  }
  for (const key of inFlight.keys()) {
    if (key.startsWith(prefix)) {
      inFlight.delete(key);
      touched.add(key);
    }
  }
  for (const key of keyEpochs.keys()) {
    if (key.startsWith(prefix)) {
      touched.add(key);
    }
  }
  if (touched.size > 0) {
    const nextEpoch = ++opSeq;
    for (const key of touched) {
      keyEpochs.set(key, nextEpoch);
    }
  }
}

/** Vide tout le cache et détache les promesses en vol (ex. login/logout/push). */
export function clearCache(): void {
  clearEpoch += 1;
  cache.clear();
  inFlight.clear();
  keyEpochs.clear();
}

/** Retourne le nombre d'entrées en cache (debug). */
export function cacheSize(): number {
  return cache.size;
}

/** Retourne le nombre de requêtes actuellement dédupliquées en vol (debug/tests). */
export function inFlightSize(): number {
  return inFlight.size;
}
