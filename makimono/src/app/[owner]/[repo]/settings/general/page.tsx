"use client";

// ═══════════════════════════════════════════════════════════════
// General Settings — Phase 42-pre-Fix (Privacy by Design 🔒)
// /[owner]/[repo]/settings/general
// Carte « Confidentialité IA » : opt-in d'envoi du code à un LLM externe
// Phase 43-D — Carte « Merge Guards » 🛡️ : CI verte exigée / veto du Swarm
// Phase D1 — Mode CI 3 états (off / green_if_present / green_required)
//            + avertissement si aucun jutsu.yml (évite l'auto-blocage)
// ═══════════════════════════════════════════════════════════════

import { useCallback, useEffect, useState } from "react";
import { useParams } from "next/navigation";
import { getBaseUrl, type Repository } from "@/lib/api";
import { getToken } from "@/lib/auth";
import { useAuth } from "@/hooks/use-auth";
import {
  detectJutsuConfig,
  updateRepoSettings,
  type CiGuardMode,
  type JutsuConfigPresence,
} from "@/lib/repo-settings-api";
import { BranchProtectionCard } from "@/components/settings/branch-protection-card";
import { LlmRoutingCard } from "@/components/settings/llm-routing-card";
import { VisibilityCard } from "@/components/settings/visibility-card";

const CI_MODES: { value: CiGuardMode; label: string; desc: string }[] = [
  { value: "off", label: "Off", desc: "CI statuses never block the merge." },
  {
    value: "green_if_present",
    label: "Green if present",
    desc: "Published statuses must be success; a commit without any CI status can be merged.",
  },
  {
    value: "green_required",
    label: "Green required",
    desc: "A CI status must exist and be success — protects Kage Bunshin auto-fix MRs too.",
  },
];

export default function GeneralSettingsPage() {
  const params = useParams<{ owner: string; repo: string }>();
  const { user } = useAuth();

  const [repo, setRepo] = useState<Repository | null>(null);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // Repo metadata (cache désactivé : on veut la valeur réelle du toggle)
  useEffect(() => {
    if (!params.owner || !params.repo) return;
    const url = `${getBaseUrl()}/api/v1/repos/${encodeURIComponent(params.owner)}/${encodeURIComponent(params.repo)}`;
    const headers: Record<string, string> = { "Content-Type": "application/json" };
    const token = getToken();
    if (token) headers["Authorization"] = `Bearer ${token}`;

    fetch(url, { headers, cache: "no-store" })
      .then((res) => (res.ok ? res.json() : null))
      .then((data: Repository | null) => setRepo(data))
      .catch(() => setRepo(null))
      .finally(() => setLoading(false));
  }, [params.owner, params.repo]);

  const isOwner = Boolean(user && repo && user.id === repo.owner_id);
  const enabled = Boolean(repo?.allow_external_llm);

  const toggle = useCallback(async () => {
    if (!repo || !isOwner || saving) return;
    const next = !enabled;
    setSaving(true);
    setError(null);
    // Optimistic update — rollback on failure
    setRepo({ ...repo, allow_external_llm: next });
    try {
      const res = await updateRepoSettings(params.owner, params.repo, {
        allow_external_llm: next,
      });
      setRepo((r) => (r ? { ...r, allow_external_llm: res.allow_external_llm } : r));
    } catch (e) {
      setRepo({ ...repo, allow_external_llm: enabled });
      setError(e instanceof Error ? e.message : "Update failed");
    } finally {
      setSaving(false);
    }
  }, [repo, isOwner, saving, enabled, params.owner, params.repo]);

  // ── Phase 43-D : Merge Guards ────────────────────────────────
  // Phase D1 — `ci_guard_mode` (repli sur l'ancien booléen pour un vieux serveur).
  const ciMode: CiGuardMode = repo?.ci_guard_mode ?? (repo?.require_ci_green ? "green_if_present" : "off");
  const swarmVeto = Boolean(repo?.swarm_veto_blocks);
  const guardsActive = ciMode !== "off" || swarmVeto;
  const [guardSaving, setGuardSaving] = useState(false);
  const [guardError, setGuardError] = useState<string | null>(null);

  // Phase D1 — détection de jutsu.yml (silencieuse, sans 404 sur dépôt vide).
  const [jutsuPresence, setJutsuPresence] = useState<JutsuConfigPresence>("unknown");
  const defaultBranch = repo?.default_branch;
  useEffect(() => {
    if (!defaultBranch || !params.owner || !params.repo) return;
    let cancelled = false;
    detectJutsuConfig(params.owner, params.repo, defaultBranch).then((presence) => {
      if (!cancelled) setJutsuPresence(presence);
    });
    return () => {
      cancelled = true;
    };
  }, [params.owner, params.repo, defaultBranch]);

  const applyGuardResponse = useCallback(
    (res: { ci_guard_mode: CiGuardMode; require_ci_green: boolean; swarm_veto_blocks: boolean }) =>
      setRepo((r) =>
        r
          ? {
              ...r,
              ci_guard_mode: res.ci_guard_mode,
              require_ci_green: res.require_ci_green,
              swarm_veto_blocks: res.swarm_veto_blocks,
            }
          : r
      ),
    []
  );

  // Phase D1 — n'envoie QUE `ci_guard_mode` (jamais le champ déprécié).
  const setCiMode = useCallback(
    async (next: CiGuardMode) => {
      if (!repo || !isOwner || guardSaving || next === ciMode) return;
      const previous = ciMode;
      setGuardSaving(true);
      setGuardError(null);
      setRepo((r) => (r ? { ...r, ci_guard_mode: next, require_ci_green: next !== "off" } : r));
      try {
        applyGuardResponse(await updateRepoSettings(params.owner, params.repo, { ci_guard_mode: next }));
      } catch (e) {
        setRepo((r) => (r ? { ...r, ci_guard_mode: previous, require_ci_green: previous !== "off" } : r));
        setGuardError(e instanceof Error ? e.message : "Update failed");
      } finally {
        setGuardSaving(false);
      }
    },
    [repo, isOwner, guardSaving, ciMode, applyGuardResponse, params.owner, params.repo]
  );

  const toggleGuard = useCallback(
    async (key: "swarm_veto_blocks") => {
      if (!repo || !isOwner || guardSaving) return;
      const previous = Boolean(repo[key]);
      const next = !previous;
      setGuardSaving(true);
      setGuardError(null);
      // Optimistic update — rollback on failure
      setRepo((r) => (r ? { ...r, [key]: next } : r));
      try {
        applyGuardResponse(await updateRepoSettings(params.owner, params.repo, { [key]: next }));
      } catch (e) {
        setRepo((r) => (r ? { ...r, [key]: previous } : r));
        setGuardError(e instanceof Error ? e.message : "Update failed");
      } finally {
        setGuardSaving(false);
      }
    },
    [repo, isOwner, guardSaving, applyGuardResponse, params.owner, params.repo]
  );

  const showNoPipelineWarning =
    ciMode === "green_required" && (jutsuPresence === "absent" || jutsuPresence === "empty");

  return (
    <div className="st-page">
      <div className="st-page-header">
        <h1 className="st-page-title">⚙️ General</h1>
      </div>

      {loading && <div className="st-skeleton" />}

      {!loading && !repo && (
        <div className="st-error">⚠️ Repository not found or access denied.</div>
      )}

      {repo && (
        <VisibilityCard
          owner={params.owner}
          repo={params.repo}
          repository={repo}
          isOwner={isOwner}
          onUpdated={(patch) => setRepo((r) => (r ? { ...r, ...patch } : r))}
        />
      )}

      {repo && (
        <section className="st-card" aria-labelledby="st-privacy-title">
          <div className="st-card-head">
            <div>
              <h2 id="st-privacy-title" className="st-card-title">
                🔒 AI Privacy
              </h2>
              <p className="st-card-sub">
                Controls whether Shinobi AI agents (Sensei, Oracle, Kage Bunshin, Swarm) may send
                code to external LLM providers.
              </p>
            </div>
            <span
              className={`st-badge ${enabled ? "st-badge-external" : "st-badge-local"}`}
              id="st-privacy-badge"
            >
              {enabled ? "🌐 External LLM allowed" : "🔒 Local only"}
            </span>
          </div>

          <div className="st-row">
            <div className="st-row-text">
              <label htmlFor="st-allow-external-llm" className="st-row-label">
                Allow external LLM providers
              </label>
              <p className="st-row-desc">
                When enabled, diffs, source files, CI error logs and Sensei chat context may be sent
                to <strong>external providers</strong> (Gemini, OpenAI, DeepSeek, or{" "}
                <code>vllm</code> / LM Studio endpoints — treated as external by default). When
                disabled, every agent falls back to local <strong>Ollama</strong> — or skips if no
                local model is available. Your code never leaves your infrastructure.
              </p>
            </div>

            <button
              id="st-allow-external-llm"
              type="button"
              role="switch"
              aria-checked={enabled}
              disabled={!isOwner || saving}
              onClick={toggle}
              className={`st-switch ${enabled ? "st-switch-on" : ""}`}
              title={isOwner ? "Toggle external LLM access" : "Only the repository owner can change this"}
            >
              <span className="st-switch-thumb" />
            </button>
          </div>

          {repo.visibility === "private" && enabled && (
            <p className="st-warn" id="st-private-external-llm-warning" role="status">
              ⚠️ <strong>Private repository with external LLM enabled:</strong> private code,
              diffs, CI logs and Sensei context may be sent to external providers. Disable this
              toggle to keep all AI processing local (Ollama).
            </p>
          )}

          {!isOwner && (
            <p className="st-note">
              🛡️ Only the repository owner can change this setting.
            </p>
          )}
          {error && <p className="st-error">⚠️ {error}</p>}
        </section>
      )}

      {/* Phase 42-pre V2 — Surcharge du routage LLM par dépôt */}
      {repo && (
        <LlmRoutingCard
          owner={params.owner}
          repo={params.repo}
          repository={repo}
          isOwner={isOwner}
          onUpdated={(patch) => setRepo((r) => (r ? { ...r, ...patch } : r))}
        />
      )}

      {repo && (
        <section className="st-card" aria-labelledby="st-guards-title">
          <div className="st-card-head">
            <div>
              <h2 id="st-guards-title" className="st-card-title">
                🛡️ Merge Guards
              </h2>
              <p className="st-card-sub">
                Refuse merging an open merge request until its checks are green.
              </p>
            </div>
            <span
              className={`st-badge ${guardsActive ? "st-badge-local" : "st-badge-external"}`}
              id="st-guards-badge"
            >
              {guardsActive ? "🛡️ Protected" : "🔓 Unprotected"}
            </span>
          </div>

          <div className="st-row">
            <div className="st-row-text">
              <span id="st-ci-mode-label" className="st-row-label">
                CI requirement
              </span>
              <p className="st-row-desc">
                {CI_MODES.find((m) => m.value === ciMode)?.desc} A{" "}
                <strong>failure</strong>, <strong>error</strong> or still-<strong>pending</strong>{" "}
                run blocks the merge whenever the guard is on.
              </p>
            </div>
            <div
              id="st-ci-guard-mode"
              className="st-seg"
              role="radiogroup"
              aria-labelledby="st-ci-mode-label"
            >
              {CI_MODES.map((m) => (
                <button
                  key={m.value}
                  id={`st-ci-mode-${m.value}`}
                  type="button"
                  role="radio"
                  aria-checked={ciMode === m.value}
                  disabled={!isOwner || guardSaving}
                  onClick={() => setCiMode(m.value)}
                  className="st-seg-btn"
                  title={isOwner ? m.desc : "Only the repository owner can change this"}
                >
                  {m.label}
                </button>
              ))}
            </div>
          </div>
          {showNoPipelineWarning && (
            <p className="st-warn" id="st-ci-no-pipeline-warning" role="status">
              ⚠️{" "}
              {jutsuPresence === "empty"
                ? "This repository has no commits yet, so no Jutsu pipeline can run."
                : <>No Jutsu pipeline detected (<code>jutsu.yml</code> is missing on <code>{defaultBranch}</code>).</>}{" "}
              Every merge request will stay blocked until a CI (Jutsu or an external service account)
              publishes a status on its head commit.
            </p>
          )}

          <div className="st-row">
            <div className="st-row-text">
              <label htmlFor="st-swarm-veto-blocks" className="st-row-label">
                Swarm veto blocks merge
              </label>
              <p className="st-row-desc">
                When the 🐝 Swarm council rejects the MR (<code>jutsu/swarm</code>{" "}
                = failure), merging is refused. A review in progress blocks; an
                unavailable LLM (<strong>error</strong>) never holds the team hostage.
              </p>
            </div>
            <button
              id="st-swarm-veto-blocks"
              type="button"
              role="switch"
              aria-checked={swarmVeto}
              disabled={!isOwner || guardSaving}
              onClick={() => toggleGuard("swarm_veto_blocks")}
              className={`st-switch ${swarmVeto ? "st-switch-on" : ""}`}
              title={isOwner ? "Toggle Swarm veto" : "Only the repository owner can change this"}
            >
              <span className="st-switch-thumb" />
            </button>
          </div>

          <p className="st-note">
            ⚠️ The owner can still force a merge after an explicit confirmation —
            the bypass is recorded in the MR timeline and in the{" "}
            <code>merged</code> webhook (<code>guards_bypassed</code>).
          </p>
          {!isOwner && (
            <p className="st-note">
              🛡️ Only the repository owner can change these settings.
            </p>
          )}
          {guardError && <p className="st-error">⚠️ {guardError}</p>}
        </section>
      )}

      {/* Phase D2 — Protection de branche au push */}
      {repo && (
        <BranchProtectionCard
          owner={params.owner}
          repo={params.repo}
          repository={repo}
          isOwner={isOwner}
          onUpdated={(patch) => setRepo((r) => (r ? { ...r, ...patch } : r))}
        />
      )}
    </div>
  );
}
