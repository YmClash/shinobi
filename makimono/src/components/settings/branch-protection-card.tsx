"use client";

// ═══════════════════════════════════════════════════════════════
// Branch Protection Card — Phase D2 (Protection de branche au push) 🔒
// Settings → General : motifs protégés + push direct de l'owner.
// La validation fait foi côté serveur (domaine `sanitize_patterns`).
// ═══════════════════════════════════════════════════════════════

import { useState } from "react";
import type { Repository } from "@/lib/api";
import { updateRepoSettings } from "@/lib/repo-settings-api";

interface BranchProtectionCardProps {
  owner: string;
  repo: string;
  repository: Repository;
  isOwner: boolean;
  onUpdated: (patch: Pick<Repository, "protected_branches" | "protected_owner_can_push">) => void;
}

export function BranchProtectionCard({ owner, repo, repository, isOwner, onUpdated }: BranchProtectionCardProps) {
  const patterns = repository.protected_branches ?? [];
  const ownerCanPush = repository.protected_owner_can_push ?? true;
  const defaultBranch = repository.default_branch || "main";
  const [draft, setDraft] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const save = async (next: { protected_branches?: string[]; protected_owner_can_push?: boolean }) => {
    if (!isOwner || saving) return;
    setSaving(true);
    setError(null);
    try {
      const res = await updateRepoSettings(owner, repo, next);
      onUpdated({ protected_branches: res.protected_branches, protected_owner_can_push: res.protected_owner_can_push });
      setDraft("");
    } catch (e) {
      setError(e instanceof Error ? e.message : "Update failed");
    } finally {
      setSaving(false);
    }
  };

  const addPattern = (value: string) => {
    const p = value.trim();
    if (!p || patterns.includes(p)) return;
    void save({ protected_branches: [...patterns, p] });
  };

  return (
    <section className="st-card" aria-labelledby="st-branch-protection-title">
      <div className="st-card-head">
        <div>
          <h2 id="st-branch-protection-title" className="st-card-title">
            🔒 Branch protection
          </h2>
          <p className="st-card-sub">
            Refuse direct pushes to protected branches — changes must go through a merge request
            (Merge Guards + Swarm).
          </p>
        </div>
        <span
          className={`st-badge ${patterns.length > 0 ? "st-badge-local" : "st-badge-external"}`}
          id="st-branch-protection-badge"
        >
          {patterns.length > 0 ? `🔒 ${patterns.length} protected` : "🔓 None"}
        </span>
      </div>

      <div className="st-row">
        <div className="st-row-text">
          <span className="st-row-label">Protected branches</span>
          <p className="st-row-desc">
            Exact name (<code>main</code>) or prefix (<code>release/*</code>). Deleting a protected
            branch is always refused; AI agents can never push directly.
          </p>
          <div className="st-chips" id="st-protected-branches">
            {patterns.map((p) => (
              <span key={p} className="st-chip">
                <code>{p}</code>
                {isOwner && (
                  <button
                    type="button"
                    className="st-chip-remove"
                    aria-label={`Unprotect ${p}`}
                    disabled={saving}
                    onClick={() => void save({ protected_branches: patterns.filter((x) => x !== p) })}
                  >
                    ×
                  </button>
                )}
              </span>
            ))}
            {patterns.length === 0 && <span className="st-note">No protected branch.</span>}
          </div>
          {isOwner && (
            <form
              className="st-inline-form"
              onSubmit={(e) => {
                e.preventDefault();
                addPattern(draft);
              }}
            >
              <input
                id="st-protected-branch-input"
                className="st-input"
                placeholder="main, release/*"
                value={draft}
                onChange={(e) => setDraft(e.target.value)}
                disabled={saving}
              />
              <button type="submit" className="st-seg-btn" disabled={saving || !draft.trim()}>
                Add
              </button>
              {!patterns.includes(defaultBranch) && (
                <button
                  type="button"
                  id="st-protect-default-branch"
                  className="st-seg-btn"
                  disabled={saving}
                  onClick={() => addPattern(defaultBranch)}
                >
                  Protect <code>{defaultBranch}</code>
                </button>
              )}
            </form>
          )}
        </div>
      </div>

      <div className="st-row">
        <div className="st-row-text">
          <label htmlFor="st-owner-can-push" className="st-row-label">
            Owner may push directly
          </label>
          <p className="st-row-desc">
            Every owner push to a protected branch is recorded in the audit log. ⚠️ V1 limit: the
            commit graph is unknown before the push is received, so this also allows the owner to{" "}
            <strong>force-push</strong> (detected afterwards and recorded as forced).
          </p>
        </div>
        <button
          id="st-owner-can-push"
          type="button"
          role="switch"
          aria-checked={ownerCanPush}
          disabled={!isOwner || saving}
          onClick={() => void save({ protected_owner_can_push: !ownerCanPush })}
          className={`st-switch ${ownerCanPush ? "st-switch-on" : ""}`}
          title={isOwner ? "Toggle owner direct push" : "Only the repository owner can change this"}
        >
          <span className="st-switch-thumb" />
        </button>
      </div>

      {!isOwner && <p className="st-note">🛡️ Only the repository owner can change these settings.</p>}
      {error && <p className="st-error">⚠️ {error}</p>}
    </section>
  );
}

