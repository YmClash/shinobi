"use client";

// ═══════════════════════════════════════════════════════════════
// /[owner]/[repo]/mrs/[number] — MR Detail (Phase 26B)
// React 19 Optimistic UI for instant merge/close/review
// ═══════════════════════════════════════════════════════════════

import { useCallback, useMemo, useState } from "react";
import Link from "next/link";
import { useParams } from "next/navigation";
import {
  useMergeRequestDetail,
  useMergeRequestDiff,
  useOptimisticMrActions,
} from "@/hooks/use-mr";
import { useAuth } from "@/hooks/use-auth";
import { useSwarm } from "@/hooks/use-swarm";
import { useMergeGuard } from "@/hooks/use-merge-guard";
import { MrStatusBadge } from "@/components/mr/mr-status-badge";
import { MrTimeline } from "@/components/mr/mr-timeline";
import { MrReviewCard } from "@/components/mr/mr-review-card";
import { MrActionsBar } from "@/components/mr/mr-actions-bar";
import { MergeGuardPanel } from "@/components/mr/merge-guard-panel";
import { SwarmCouncilPanel } from "@/components/mr/swarm-council-panel";
import {
  UnifiedDiffViewer,
  fileAnchorId,
  lineAnchorId,
} from "@/components/operations/unified-diff-viewer";
import { MarkdownWithMentions } from "@/components/ui/markdown-with-mentions";
import type { MrVerdict } from "@/lib/mr-api";
import { resolveMrPresentation } from "@/lib/mr-links";

type DetailTab = "conversation" | "diff" | "council";

const VERDICT_TAB_ICON: Record<string, string> = {
  approved: "✅",
  changes_requested: "⛔",
  commented: "💬",
};

/** Phase 43 — attend que l'ancre existe (onglet diff monté) puis la met en avant. */
function revealAnchor(ids: string[], attempt = 0) {
  const el = ids.map((id) => document.getElementById(id)).find(Boolean);
  if (!el) {
    if (attempt < 20) setTimeout(() => revealAnchor(ids, attempt + 1), 100);
    return;
  }
  el.scrollIntoView({ behavior: "smooth", block: "center" });
  el.classList.add("diff-line-target");
  setTimeout(() => el.classList.remove("diff-line-target"), 2600);
}

function formatRelativeTime(dateStr: string): string {
  const now = Date.now();
  const then = new Date(dateStr).getTime();
  const diffMs = now - then;
  const diffMins = Math.floor(diffMs / 60_000);
  if (diffMins < 1) return "just now";
  if (diffMins < 60) return `${diffMins}m ago`;
  const diffHours = Math.floor(diffMins / 60);
  if (diffHours < 24) return `${diffHours}h ago`;
  const diffDays = Math.floor(diffHours / 24);
  if (diffDays < 30) return `${diffDays}d ago`;
  return new Date(dateStr).toLocaleDateString();
}

export default function MrDetailPage() {
  const params = useParams<{ owner: string; repo: string; number: string }>();
  const { user } = useAuth();
  const mrNumber = parseInt(params.number, 10);
  const [activeTab, setActiveTab] = useState<DetailTab>("conversation");

  // Data fetching
  const {
    data: detail,
    loading,
    error,
    refetch,
  } = useMergeRequestDetail(params.owner, params.repo, mrNumber);

  const { data: diffData, loading: diffLoading } = useMergeRequestDiff(
    params.owner,
    params.repo,
    mrNumber,
  );

  // Optimistic actions
  const mrActions = useOptimisticMrActions(
    params.owner,
    params.repo,
    detail,
    refetch,
  );

  const mr = mrActions.optimisticDetail;
  const isOptimistic = detail ? mr.status !== detail.status : false;
  const mrView = resolveMrPresentation(mr, params.owner, params.repo, mr.repository_id);

  // ── Phase 43-D — Merge Guards 🛡️ (même source de vérité que le merge) ──
  const mergeGuard = useMergeGuard(params.owner, params.repo, mrNumber);
  const refetchGuard = mergeGuard.refetch;
  const onSwarmSettled = useCallback(() => {
    refetch(); // les 3 reviews signées apparaissent dans Conversation
    refetchGuard(); // le verdict peut lever ou poser le veto
  }, [refetch, refetchGuard]);

  // ── Phase 43 — Swarm (Tribunal de Revue Multi-Agents) 🐝 ──
  const swarm = useSwarm(params.owner, params.repo, mrNumber, {
    onSettled: onSwarmSettled,
  });
  const diffPaths = useMemo(
    () => new Set((diffData?.files ?? []).map((f) => f.path)),
    [diffData],
  );
  const onFindingClick = useCallback((path: string, line: number | null) => {
    setActiveTab("diff");
    const ids = line ? [lineAnchorId(path, line), fileAnchorId(path)] : [fileAnchorId(path)];
    revealAnchor(ids);
  }, []);
  const swarmVerdict = swarm.run?.final_verdict;

  // Anti-spam (post-E2E 43) — dernier verdict décisif de l'utilisateur courant
  // (reviews humaines uniquement, triées ASC par le serveur). Miroir de la
  // garde `ensure_not_duplicate_verdict` côté Taijutsu (409 sinon).
  const myLastVerdict = useMemo(() => {
    if (!user || !detail) return null;
    let last: MrVerdict | null = null;
    for (const r of detail.reviews) {
      if (r.reviewer_id === user.id && !r.swarm_run_id && r.verdict !== "comment") {
        last = r.verdict;
      }
    }
    return last;
  }, [user, detail]);

  if (loading && !detail) {
    return (
      <div className="mr-page-container">
        <div className="mr-detail-skeleton">
          <div className="mr-skeleton mr-skeleton-lg animate-shimmer" />
          <div className="mr-skeleton mr-skeleton-md animate-shimmer" />
          <div className="mr-skeleton animate-shimmer" />
          <div className="mr-skeleton animate-shimmer" />
        </div>
      </div>
    );
  }

  if (error || !detail) {
    return (
      <div className="mr-page-container">
        <div className="mr-error">
          <span className="mr-error-icon">⚠️</span>
          <span>{error ?? "Merge Request not found"}</span>
        </div>
      </div>
    );
  }

  return (
    <div className="mr-page-container">
      {/* ── Header ─────────────────────────────────── */}
      <div className="mr-detail-header animate-fade-in-up">
        <div className="mr-detail-breadcrumb">
          <Link
            href={`/${params.owner}/${params.repo}/mrs`}
            className="mr-breadcrumb-link"
          >
            ← Back to MRs
          </Link>
        </div>

        <div className="mr-detail-title-row">
          <h1 className="mr-detail-title">{mr.title}</h1>
          <span className="mr-detail-number">#{mr.number}</span>
        </div>

        <div className="mr-detail-meta">
          <MrStatusBadge status={mr.status} optimistic={isOptimistic} />
          {mrView.isCrossRepo && mrView.sourceRepoSlug && (
            <Link
              href={`/${encodeURIComponent(mr.source_owner ?? "")}/${encodeURIComponent(mr.source_repo ?? "")}`}
              className="mr-crossrepo-pill mr-crossrepo-pill-incoming mr-crossrepo-pill-link"
              title={`Ouvrir le fork source ${mrView.sourceRepoSlug}`}
            >
              🕳️ Cross-repo · {mrView.sourceRepoSlug}
            </Link>
          )}
          {mrView.sourceUnavailable && (
            <span className="mr-crossrepo-pill mr-crossrepo-pill-unavailable">
              🕳️ Cross-repo · fork indisponible
            </span>
          )}
          <span className="mr-branch-arrow mr-branch-arrow-lg">
            <span className="mr-branch-name">{mrView.sourceBranchLabel}</span>
            <span className="mr-branch-separator">→</span>
            <span className="mr-branch-name">{mrView.targetBranchLabel}</span>
          </span>
          <span className="mr-item-dot">·</span>
          <span className="mr-detail-time">
            opened {formatRelativeTime(mr.created_at)}
          </span>

          {mr.has_conflicts && mr.status === "open" && (
            <span className="mr-conflict-badge">
              ⚠️ Conflicts
            </span>
          )}
        </div>

        {mr.description && (
          <div className="mr-detail-description">
            <MarkdownWithMentions text={mr.description} validatedMentions={mr.mentions} />
          </div>
        )}
      </div>

      {/* ── Actions Bar (authenticated only) ────────── */}
      {user && (
        <div className="animate-fade-in-up stagger-1" style={{ position: 'relative', zIndex: 20 }}>
          <MrActionsBar
            status={mr.status}
            hasConflicts={mr.has_conflicts}
            actions={mrActions}
            myLastVerdict={myLastVerdict}
            guard={mergeGuard.report}
          />
        </div>
      )}

      {/* ── Phase 43-D — Merge Guards 🛡️ ───────────────── */}
      {mr.status === "open" && <MergeGuardPanel report={mergeGuard.report} />}

      {/* ── Tabs ───────────────────────────────────── */}
      <div className="mr-detail-tabs animate-fade-in-up stagger-2">
        <button
          className={`mr-tab ${activeTab === "conversation" ? "mr-tab-active" : ""}`}
          onClick={() => setActiveTab("conversation")}
        >
          💬 Conversation
          {mr.reviews.length > 0 && (
            <span className="mr-tab-count">{mr.reviews.length}</span>
          )}
        </button>
        <button
          className={`mr-tab ${activeTab === "diff" ? "mr-tab-active" : ""}`}
          onClick={() => setActiveTab("diff")}
        >
          📄 Files Changed
          {diffData && (
            <span className="mr-tab-count">{diffData.total_files}</span>
          )}
        </button>
        <button
          id="mr-tab-council"
          className={`mr-tab ${activeTab === "council" ? "mr-tab-active" : ""}`}
          onClick={() => setActiveTab("council")}
        >
          🐝 Conseil
          {swarm.pending ? (
            <span className="mr-tab-swarm-pending" aria-label="Délibération en cours" />
          ) : swarmVerdict ? (
            <span className="mr-tab-swarm-verdict">
              {VERDICT_TAB_ICON[swarmVerdict]}
              {swarm.run?.combined_score !== null && swarm.run?.combined_score !== undefined
                ? ` ${swarm.run.combined_score}/10`
                : ""}
            </span>
          ) : null}
        </button>
      </div>

      {/* ── Conversation Tab ───────────────────────── */}
      {activeTab === "conversation" && (
        <div className="mr-conversation animate-fade-in-up stagger-3">
          {/* Reviews */}
          {mr.reviews.length > 0 && (
            <div className="mr-reviews-section">
              <h3 className="mr-section-title">Reviews</h3>
              <div className="mr-reviews-list">
                {mr.reviews.map((review) => (
                  <MrReviewCard key={review.id} review={review} />
                ))}
              </div>
            </div>
          )}

          {/* Timeline */}
          {mr.events.length > 0 && (
            <div className="mr-timeline-section">
              <h3 className="mr-section-title">Activity</h3>
              <MrTimeline events={mr.events} />
            </div>
          )}

          {mr.reviews.length === 0 && mr.events.length === 0 && (
            <div className="mr-empty-conversation">
              <span className="mr-empty-icon">💬</span>
              <p>No activity yet. Be the first to review this merge request.</p>
            </div>
          )}
        </div>
      )}

      {/* ── Diff Tab ───────────────────────────────── */}
      {activeTab === "diff" && (
        <div className="mr-diff-container animate-fade-in-up stagger-3">
          {diffLoading && !diffData && (
            <div className="mr-loading">
              <div className="mr-skeleton animate-shimmer" />
              <div className="mr-skeleton animate-shimmer" />
            </div>
          )}

          {diffData && diffData.files.length === 0 && (
            <div className="mr-empty-conversation">
              <span className="mr-empty-icon">📄</span>
              <p>No files changed in this merge request.</p>
            </div>
          )}

          {diffData && diffData.files.length > 0 && (
            <UnifiedDiffViewer
              files={diffData.files}
              stats={{
                files_changed: diffData.total_files,
                additions: diffData.files.reduce((s, f) => s + f.additions, 0),
                deletions: diffData.files.reduce((s, f) => s + f.deletions, 0),
              }}
            />
          )}
        </div>
      )}

      {/* ── Council Tab (Phase 43 — Swarm) ─────────── */}
      {activeTab === "council" && (
        <div className="mr-council-container animate-fade-in-up stagger-3">
          <SwarmCouncilPanel
            owner={params.owner}
            repo={params.repo}
            number={mrNumber}
            status={swarm.status}
            loading={swarm.loading}
            error={swarm.error}
            invoking={swarm.invoking}
            pending={swarm.pending}
            onInvoke={swarm.invoke}
            diffPaths={diffPaths}
            onFindingClick={onFindingClick}
          />
        </div>
      )}
    </div>
  );
}
