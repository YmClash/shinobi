"use client";

// ═══════════════════════════════════════════════════════════════
// MR Actions Bar — Merge/Close/Review buttons (Phase 26B)
// Pattern GitHub: overlay plein écran + fermeture au clic extérieur
// Phase 43-D — Merge Guards 🛡️ : bouton « Protégée » + bypass owner confirmé
// ═══════════════════════════════════════════════════════════════

import { useState } from "react";
import type { MrStatus, MergeStrategy, MrVerdict } from "@/lib/mr-api";
import type { OptimisticMrActions } from "@/hooks/use-mr";
import { GUARD_LABELS, type MergeGuardReport } from "@/lib/merge-guard-api";

interface MrActionsBarProps {
  status: MrStatus;
  hasConflicts: boolean;
  actions: OptimisticMrActions;
  /** Dernier verdict décisif de l'utilisateur courant (anti-spam, post-E2E 43). */
  myLastVerdict?: MrVerdict | null;
  /** Phase 43-D — État des protections du merge (null = inconnu / aucune). */
  guard?: MergeGuardReport | null;
}

type OpenMenu = "none" | "review" | "merge";

export function MrActionsBar({
  status,
  hasConflicts,
  actions,
  myLastVerdict = null,
  guard = null,
}: MrActionsBarProps) {
  const [openMenu, setOpenMenu] = useState<OpenMenu>("none");
  const [confirmBypass, setConfirmBypass] = useState(false);

  const isOpen = status === "open";
  const isDisabled = actions.isPending || !isOpen;

  // Phase 43-D — protections du merge
  const guarded = isOpen && !!guard?.blocked;
  const canBypass = guarded && !!guard?.can_bypass;
  const blockingChecks = guard?.checks.filter((c) => c.blocking) ?? [];
  const guardSummary = blockingChecks.map((c) => c.reason).join(" · ");

  // Ferme tous les menus
  const closeAll = () => {
    setOpenMenu("none");
    setConfirmBypass(false);
  };

  // Toggle un menu (ferme l'autre si ouvert)
  const toggleMenu = (menu: OpenMenu) => {
    setConfirmBypass(false);
    setOpenMenu((prev) => (prev === menu ? "none" : menu));
  };

  const handleMerge = async (strategy: MergeStrategy, bypass = false) => {
    closeAll();
    await actions.doMerge(strategy, bypass);
  };

  const handleReview = async (verdict: MrVerdict) => {
    closeAll();
    await actions.doReview(verdict);
  };

  const handleClose = async () => {
    closeAll();
    await actions.doClose();
  };

  return (
    <div className="mr-actions-bar">
      {/* ── Error Toast ─────────────────────────────── */}
      {actions.lastError && (
        <div className="mr-action-error animate-fade-in-up">
          <span className="mr-action-error-icon">⚠️</span>
          <span className="mr-action-error-text">{actions.lastError}</span>
        </div>
      )}

      {/* ── Overlay plein écran (pattern GitHub) ───── */}
      {openMenu !== "none" && (
        <div
          className="mr-action-overlay"
          onClick={closeAll}
          aria-hidden="true"
        />
      )}

      <div className="mr-actions-buttons">
        {/* ── Review Button ──────────────────────────── */}
        <div className="mr-action-group">
          <button
            className="mr-action-btn mr-action-review"
            disabled={isDisabled}
            onClick={() => toggleMenu("review")}
          >
            {actions.isPending ? (
              <span className="mr-action-spinner" />
            ) : (
              "📝"
            )}
            Review
          </button>
          {openMenu === "review" && (
            <div className="mr-action-dropdown animate-fade-in-up">
              <button
                className="mr-dropdown-item mr-dropdown-approve"
                disabled={myLastVerdict === "approve"}
                title={myLastVerdict === "approve" ? "Vous avez déjà approuvé cette MR" : undefined}
                onClick={() => handleReview("approve")}
              >
                ✅ {myLastVerdict === "approve" ? "Approuvée par vous" : "Approve"}
              </button>
              <button
                className="mr-dropdown-item mr-dropdown-changes"
                disabled={myLastVerdict === "changes_requested"}
                title={
                  myLastVerdict === "changes_requested"
                    ? "Vous avez déjà demandé des changements"
                    : undefined
                }
                onClick={() => handleReview("changes_requested")}
              >
                ⚡ {myLastVerdict === "changes_requested" ? "Changements demandés" : "Request Changes"}
              </button>
            </div>
          )}
        </div>

        {/* ── Merge Button ───────────────────────────── */}
        <div className="mr-action-group">
          <button
            id="mr-merge-button"
            className={`mr-action-btn mr-action-merge${guarded ? " mr-action-merge-guarded" : ""}`}
            disabled={isDisabled || hasConflicts || (guarded && !canBypass)}
            onClick={() => toggleMenu("merge")}
            title={
              hasConflicts
                ? "Cannot merge — conflicts detected"
                : guarded
                  ? `🛡️ ${guardSummary}`
                  : "Merge this MR"
            }
          >
            {actions.isPending ? (
              <span className="mr-action-spinner" />
            ) : guarded ? (
              "🛡️"
            ) : (
              "🔀"
            )}
            {hasConflicts ? "Conflicts" : guarded ? "Protégée" : "Merge"}
          </button>
          {openMenu === "merge" && !hasConflicts && !guarded && (
            <div className="mr-action-dropdown animate-fade-in-up">
              <button
                className="mr-dropdown-item"
                onClick={() => handleMerge("fast_forward")}
              >
                ⏩ Fast-Forward
              </button>
              <button
                className="mr-dropdown-item"
                onClick={() => handleMerge("squash")}
              >
                📦 Squash Merge
              </button>
            </div>
          )}
          {/* ── Phase 43-D — Contournement owner (confirmation explicite) ── */}
          {openMenu === "merge" && !hasConflicts && canBypass && (
            <div className="mr-action-dropdown mg-bypass-dropdown animate-fade-in-up" role="dialog" aria-label="Contourner les protections">
              {!confirmBypass ? (
                <>
                  <div className="mg-bypass-reasons">
                    {blockingChecks.map((c) => (
                      <div key={c.kind} className="mg-bypass-reason">
                        <strong>{GUARD_LABELS[c.kind]}</strong> — {c.reason}
                      </div>
                    ))}
                  </div>
                  <button
                    id="mr-bypass-open"
                    className="mr-dropdown-item mg-bypass-item"
                    onClick={() => setConfirmBypass(true)}
                  >
                    ⚠️ Merger quand même…
                  </button>
                </>
              ) : (
                <>
                  <p className="mg-bypass-warning">
                    Vous allez <strong>contourner les protections</strong> du dépôt.
                    Ce contournement sera tracé dans la timeline et le webhook.
                  </p>
                  <button
                    id="mr-bypass-ff"
                    className="mr-dropdown-item mg-bypass-confirm"
                    onClick={() => handleMerge("fast_forward", true)}
                  >
                    ⏩ Contourner et merger (Fast-Forward)
                  </button>
                  <button
                    id="mr-bypass-squash"
                    className="mr-dropdown-item mg-bypass-confirm"
                    onClick={() => handleMerge("squash", true)}
                  >
                    📦 Contourner et merger (Squash)
                  </button>
                  <button className="mr-dropdown-item" onClick={() => setConfirmBypass(false)}>
                    ↩ Annuler
                  </button>
                </>
              )}
            </div>
          )}
        </div>

        {/* ── Close Button ───────────────────────────── */}
        <button
          className="mr-action-btn mr-action-close"
          disabled={isDisabled}
          onClick={handleClose}
        >
          🚫 Close
        </button>
      </div>

      {/* ── Status Indicators ─────────────────────── */}
      {hasConflicts && isOpen && (
        <div className="mr-conflict-indicator animate-fade-in-up">
          <div className="mr-conflict-title">
            ⚠️ This branch has conflicts that must be resolved before merging
          </div>
          <div className="mr-conflict-guide">
            <p className="mr-conflict-hint">Resolve locally with Jujutsu, then push to update this MR:</p>
            <div className="mr-conflict-steps">
              <code className="mr-conflict-cmd">
                <span className="mr-conflict-step">1.</span> jj rebase -s {"<source>"} -d {"<target>"}
              </code>
              <code className="mr-conflict-cmd">
                <span className="mr-conflict-step">2.</span> # Edit conflicted files, then:
              </code>
              <code className="mr-conflict-cmd">
                <span className="mr-conflict-step">3.</span> jj describe -m &quot;resolve conflicts&quot;
              </code>
              <code className="mr-conflict-cmd">
                <span className="mr-conflict-step">4.</span> jj git push
              </code>
            </div>
            <p className="mr-conflict-footer">
              Once pushed, this MR will refresh automatically and the merge button will become available.
            </p>
          </div>
        </div>
      )}

      {actions.isPending && (
        <div className="mr-action-pending">
          Processing…
        </div>
      )}
    </div>
  );
}
