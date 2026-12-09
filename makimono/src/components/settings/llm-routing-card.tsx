"use client";

// ═══════════════════════════════════════════════════════════════
// LLM Routing Card — Phase 42-pre V2 🧠🔌
// Settings → General : surcharge du routage LLM par dépôt et par tâche
// + cohérence visuelle immédiate avec AI Privacy (`allow_external_llm`).
// ═══════════════════════════════════════════════════════════════

import { useEffect, useState } from "react";
import type { LlmRoute, LlmTaskKey, RepoLlmRoutes, Repository } from "@/lib/api";
import {
  fetchLlmProviders,
  updateRepoSettings,
  type LlmProvidersResponse,
} from "@/lib/repo-settings-api";

interface LlmRoutingCardProps {
  owner: string;
  repo: string;
  repository: Repository;
  isOwner: boolean;
  onUpdated: (patch: Pick<Repository, "llm_routes">) => void;
}

const REMOTE_ROUTES: LlmRoute[] = ["gemini", "openai", "deepseek", "vllm"];

const ROUTE_LABELS: Record<LlmRoute, string> = {
  ollama: "Ollama (local)",
  auto: "Auto (first configured remote, else Ollama)",
  gemini: "Gemini (external)",
  openai: "OpenAI (external)",
  deepseek: "DeepSeek (external)",
  vllm: "vLLM / LM Studio (external)",
};

const ROUTE_SHORT_LABELS: Record<LlmRoute, string> = {
  ollama: "ollama",
  auto: "auto",
  gemini: "gemini",
  openai: "openai",
  deepseek: "deepseek",
  vllm: "vllm",
};

const TASKS: { key: LlmTaskKey; icon: string; label: string; desc: string }[] = [
  {
    key: "oracle",
    icon: "🔮",
    label: "Oracle",
    desc: "Asynchronous commit reviews & Swarm security judge.",
  },
  {
    key: "sensei",
    icon: "🥷",
    label: "Sensei",
    desc: "Interactive streaming code mentor in the explorer.",
  },
  {
    key: "kage_bunshin",
    icon: "⚡",
    label: "Kage Bunshin",
    desc: "CI/CD auto-healing patches on failing Jutsu stages.",
  },
  {
    key: "sannin",
    icon: "📜",
    label: "Sannin (Swarm)",
    desc: "Swarm council judge for architecture & clean code.",
  },
  {
    key: "ronin",
    icon: "😈",
    label: "Ronin (Swarm)",
    desc: "Swarm council judge for tests, chaos & edge-cases.",
  },
];

type SlotKey = "default" | LlmTaskKey;

function isSpecificRemote(route: LlmRoute): boolean {
  return REMOTE_ROUTES.includes(route);
}

function isEffectiveExternal(route: LlmRoute | undefined, configuredRemotes: LlmRoute[]): boolean {
  if (!route) return false;
  if (isSpecificRemote(route)) return true;
  if (route === "auto") return configuredRemotes.length > 0;
  return false;
}

function cleanRoutes(routes: RepoLlmRoutes): RepoLlmRoutes {
  const out: RepoLlmRoutes = {};
  if (routes.default) out.default = routes.default;
  if (routes.oracle) out.oracle = routes.oracle;
  if (routes.sensei) out.sensei = routes.sensei;
  if (routes.kage_bunshin) out.kage_bunshin = routes.kage_bunshin;
  if (routes.sannin) out.sannin = routes.sannin;
  if (routes.ronin) out.ronin = routes.ronin;
  return out;
}

export function LlmRoutingCard({
  owner,
  repo,
  repository,
  isOwner,
  onUpdated,
}: LlmRoutingCardProps) {
  const routes = cleanRoutes(repository.llm_routes ?? {});
  const allowExternal = Boolean(repository.allow_external_llm);

  const [catalog, setCatalog] = useState<LlmProvidersResponse | null>(null);
  const [catalogLoaded, setCatalogLoaded] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    fetchLlmProviders().then((data) => {
      if (!cancelled) {
        setCatalog(data);
        setCatalogLoaded(true);
      }
    });
    return () => {
      cancelled = true;
    };
  }, []);

  const configuredProviders = catalog?.providers ?? [];
  const configuredRemotes = configuredProviders.filter(isSpecificRemote);
  const serverDefaults = catalog?.defaults;

  const overrideCount = Object.keys(routes).length;

  const isSlotBlockedByPrivacy = (slot: SlotKey): boolean => {
    if (allowExternal) return false;
    const effective =
      slot === "default"
        ? routes.default
        : routes[slot] ?? routes.default ?? serverDefaults?.[slot];
    return isEffectiveExternal(effective, configuredRemotes);
  };

  const hasExplicitExternalOverride =
    isEffectiveExternal(routes.default, configuredRemotes) ||
    TASKS.some((t) => isEffectiveExternal(routes[t.key], configuredRemotes));

  const anyBlockedByPrivacy = !allowExternal && hasExplicitExternalOverride;

  const saveRoutes = async (next: RepoLlmRoutes) => {
    if (!isOwner || saving) return;
    const previous = routes;
    const sanitized = cleanRoutes(next);
    setSaving(true);
    setError(null);
    // Optimistic update — rollback on failure
    onUpdated({ llm_routes: sanitized });
    try {
      const res = await updateRepoSettings(owner, repo, { llm_routes: sanitized });
      onUpdated({ llm_routes: res.llm_routes ?? {} });
    } catch (e) {
      onUpdated({ llm_routes: previous });
      setError(e instanceof Error ? e.message : "Update failed");
    } finally {
      setSaving(false);
    }
  };

  const handleSelect = (slot: SlotKey, rawValue: string) => {
    const next: RepoLlmRoutes = { ...routes };
    if (!rawValue) {
      delete next[slot];
    } else {
      next[slot] = rawValue as LlmRoute;
    }
    void saveRoutes(next);
  };

  const renderOptions = (current: LlmRoute | undefined, inheritLabel: string) => {
    const allChoices: LlmRoute[] = ["ollama", "auto", ...REMOTE_ROUTES];
    return (
      <>
        <option value="">{inheritLabel}</option>
        {allChoices.map((r) => {
          const remote = isSpecificRemote(r);
          const available = !remote || !catalogLoaded || configuredProviders.includes(r);
          const isCurrent = current === r;
          const suffix =
            remote && catalogLoaded && !configuredProviders.includes(r)
              ? " — not configured on server"
              : "";
          return (
            <option key={r} value={r} disabled={!available && !isCurrent}>
              {ROUTE_LABELS[r]}
              {suffix}
            </option>
          );
        })}
      </>
    );
  };

  const badgeClass = anyBlockedByPrivacy
    ? "st-badge-external"
    : overrideCount > 0
      ? "st-badge-local"
      : "st-badge-neutral";

  const badgeText = anyBlockedByPrivacy
    ? "🔒 Blocked by AI Privacy → Ollama"
    : overrideCount > 0
      ? `🧠 ${overrideCount} custom ${overrideCount === 1 ? "route" : "routes"}`
      : "⚙️ Server defaults";

  return (
    <section className="st-card" aria-labelledby="st-llm-routing-title">
      <div className="st-card-head">
        <div>
          <h2 id="st-llm-routing-title" className="st-card-title">
            🧠 LLM Routing
          </h2>
          <p className="st-card-sub">
            Choose which LLM provider each AI agent uses on this repository. The Privacy Shield
            above always takes precedence over these routes.
          </p>
        </div>
        <span className={`st-badge ${badgeClass}`} id="st-llm-routing-badge">
          {badgeText}
        </span>
      </div>

      {/* Repository-wide default override */}
      <div className="st-row">
        <div className="st-row-text">
          <label htmlFor="st-llm-route-default" className="st-row-label">
            Repository default
          </label>
          <p className="st-row-desc">
            Applied to every agent that has no task-specific override below. Leave on{" "}
            <code>Server default</code> to inherit the instance configuration.
          </p>
          {isSlotBlockedByPrivacy("default") && (
            <span className="st-privacy-block-pill" role="status">
              🔒 Blocked by AI Privacy → local Ollama fallback
            </span>
          )}
        </div>
        <div className="st-route-control">
          <select
            id="st-llm-route-default"
            className="st-select"
            value={routes.default ?? ""}
            disabled={!isOwner || saving}
            onChange={(e) => handleSelect("default", e.target.value)}
            title={isOwner ? "Repository default LLM route" : "Only the repository owner can change this"}
          >
            {renderOptions(routes.default, "Server default (per task)")}
          </select>
        </div>
      </div>

      {/* Per-task overrides */}
      {TASKS.map((task) => {
        const current = routes[task.key];
        const serverDef = serverDefaults?.[task.key];
        const inheritTarget = routes.default
          ? `Repo default (${ROUTE_SHORT_LABELS[routes.default]})`
          : serverDef
            ? `Server default (${ROUTE_SHORT_LABELS[serverDef]})`
            : "Server default";
        const blocked = isSlotBlockedByPrivacy(task.key);
        const unconfiguredSaved =
          current && isSpecificRemote(current) && catalogLoaded && !configuredProviders.includes(current);

        return (
          <div className="st-row" key={task.key}>
            <div className="st-row-text">
              <label htmlFor={`st-llm-route-${task.key}`} className="st-row-label">
                {task.icon} {task.label}
              </label>
              <p className="st-row-desc">
                {task.desc}
                {serverDef && (
                  <>
                    {" "}
                    Server default: <code>{ROUTE_SHORT_LABELS[serverDef]}</code>.
                  </>
                )}
              </p>
              {blocked && (
                <span className="st-privacy-block-pill" role="status">
                  🔒 Blocked by AI Privacy → local Ollama fallback
                </span>
              )}
              {unconfiguredSaved && (
                <span className="st-privacy-block-pill" role="status">
                  ⚠️ Provider <code>{current}</code> is no longer configured — falls back to Ollama
                </span>
              )}
            </div>
            <div className="st-route-control">
              <select
                id={`st-llm-route-${task.key}`}
                className="st-select"
                value={current ?? ""}
                disabled={!isOwner || saving}
                onChange={(e) => handleSelect(task.key, e.target.value)}
                title={isOwner ? `LLM route for ${task.label}` : "Only the repository owner can change this"}
              >
                {renderOptions(current, `Inherit — ${inheritTarget}`)}
              </select>
            </div>
          </div>
        );
      })}

      {anyBlockedByPrivacy && (
        <p className="st-warn" id="st-llm-routing-privacy-warning" role="status">
          🔒 <strong>AI Privacy is set to &ldquo;Local only&rdquo;</strong>: external routes
          selected here are blocked and automatically fall back to local Ollama until you enable{" "}
          <strong>Allow external LLM providers</strong> above.
        </p>
      )}

      {catalogLoaded && catalog && (
        <p className="st-note" id="st-llm-providers-summary">
          Active providers on this server:{" "}
          {configuredProviders.length > 0 ? (
            configuredProviders.map((p, i) => (
              <span key={p}>
                {i > 0 ? ", " : ""}
                <code>{ROUTE_SHORT_LABELS[p]}</code>
              </span>
            ))
          ) : (
            <code>none</code>
          )}
          . On cross-repo merge requests, Swarm always reads the <strong>target</strong>{" "}
          repository&apos;s routes.
        </p>
      )}

      {isOwner && overrideCount > 0 && (
        <div className="st-card-actions">
          <button
            id="st-llm-routes-reset"
            type="button"
            className="st-seg-btn"
            disabled={saving}
            onClick={() => void saveRoutes({})}
          >
            Reset to server defaults
          </button>
        </div>
      )}

      {!isOwner && (
        <p className="st-note">🛡️ Only the repository owner can change these settings.</p>
      )}
      {error && <p className="st-error">⚠️ {error}</p>}
    </section>
  );
}

