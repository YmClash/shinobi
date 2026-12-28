"use client";

// ═══════════════════════════════════════════════════════════════
// Visibility Card — Bascule public ↔ private (owner-only) 👁️🔒
// Settings → General : confirmation explicite avant bascule,
// avertissement forks indépendants (1A) et rappel AI Privacy (2A).
// ═══════════════════════════════════════════════════════════════

import { useState } from "react";
import type { Repository } from "@/lib/api";
import { emitRepoCreated } from "@/hooks/use-api";
import { invalidateCacheByPrefix } from "@/lib/cache";
import { updateRepoSettings, type RepoVisibility } from "@/lib/repo-settings-api";

interface VisibilityCardProps {
  owner: string;
  repo: string;
  repository: Repository;
  isOwner: boolean;
  onUpdated: (patch: Pick<Repository, "visibility">) => void;
}

export function VisibilityCard({
  owner,
  repo,
  repository,
  isOwner,
  onUpdated,
}: VisibilityCardProps) {
  const current: RepoVisibility = repository.visibility === "private" ? "private" : "public";
  const target: RepoVisibility = current === "public" ? "private" : "public";
  const allowExternalLlm = Boolean(repository.allow_external_llm);

  const [confirming, setConfirming] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const confirmToggle = async () => {
    if (!isOwner || saving) return;
    setSaving(true);
    setError(null);
    try {
      const res = await updateRepoSettings(owner, repo, { visibility: target });
      onUpdated({ visibility: res.visibility });
      invalidateCacheByPrefix("repos:");
      invalidateCacheByPrefix("repo:");
      emitRepoCreated();
      setConfirming(false);
    } catch (e) {
      setError(e instanceof Error ? e.message : "Update failed");
    } finally {
      setSaving(false);
    }
  };

  return (
    <section className="st-card" aria-labelledby="st-visibility-title">
      <div className="st-card-head">
        <div>
          <h2 id="st-visibility-title" className="st-card-title">
            👁️ Repository visibility
          </h2>
          <p className="st-card-sub">
            Control who can view, clone, search and interact with this repository.
          </p>
        </div>
        <span
          className={`st-badge ${current === "private" ? "st-badge-external" : "st-badge-local"}`}
          id="st-visibility-badge"
        >
          {current === "private" ? "🔒 Private" : "🌍 Public"}
        </span>
      </div>

      <div className="st-row">
        <div className="st-row-text">
          <span className="st-row-label">
            {current === "public" ? "This repository is currently public" : "This repository is currently private"}
          </span>
          <p className="st-row-desc">
            {current === "public"
              ? "Anyone can view this repository, clone it, and see its public activity and RAG chunks."
              : "Only you and authorized collaborators can view this repository, run Sensei/Swarm on it, or search its indexed code."}
          </p>
        </div>

        {!confirming && (
          <button
            id="st-visibility-toggle-btn"
            type="button"
            className="st-action-btn"
            disabled={!isOwner || saving}
            onClick={() => {
              setError(null);
              setConfirming(true);
            }}
            title={
              isOwner
                ? `Change visibility to ${target}`
                : "Only the repository owner can change this"
            }
          >
            {target === "private" ? "🔒 Make private" : "🌍 Make public"}
          </button>
        )}
      </div>

      {confirming && (
        <div className="st-confirm-box" id="st-visibility-confirm" role="region" aria-label="Confirm visibility change">
          {target === "public" ? (
            <p className="st-warn">
              ⚠️ Making{" "}
              <code>
                {owner}/{repo}
              </code>{" "}
              <strong>public</strong> will immediately expose its source code, commit history,
              merge requests, issues, Swarm reviews and indexed RAG chunks to everyone.
            </p>
          ) : (
            <>
              <p className="st-warn">
                🔒 Making{" "}
                <code>
                  {owner}/{repo}
                </code>{" "}
                <strong>private</strong> hides it from non-collaborators across the UI, Git HTTP,
                Sensei, Swarm, RAG search and score history. Existing forks remain independent and
                keep their own visibility.
              </p>
              {allowExternalLlm && (
                <p className="st-warn" id="st-visibility-external-llm-reminder" role="status">
                  ⚠️ <strong>Reminder:</strong> &ldquo;Allow external LLM providers&rdquo; is
                  currently enabled on this repository. Disable it in <strong>AI Privacy</strong>{" "}
                  below if you want private code to stay local-only (Ollama).
                </p>
              )}
            </>
          )}

          <div className="st-confirm-actions">
            <button
              id="st-visibility-confirm-btn"
              type="button"
              className="st-action-btn st-action-btn-warn"
              disabled={saving}
              onClick={() => void confirmToggle()}
            >
              {saving
                ? "Updating…"
                : target === "private"
                  ? "Confirm: Make private"
                  : "Confirm: Make public"}
            </button>
            <button
              id="st-visibility-cancel-btn"
              type="button"
              className="st-action-btn"
              disabled={saving}
              onClick={() => setConfirming(false)}
            >
              Cancel
            </button>
          </div>
        </div>
      )}

      {!isOwner && (
        <p className="st-note">🛡️ Only the repository owner can change repository visibility.</p>
      )}
      {error && <p className="st-error">⚠️ {error}</p>}
    </section>
  );
}

