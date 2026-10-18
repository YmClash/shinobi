"use client";

// ═══════════════════════════════════════════════════════════════
// MR Review Card — Display a review verdict (Phase 26B)
// Phase 43 — verdict 💬 comment, handle, badge 🐝 Swarm, corps Markdown
// ═══════════════════════════════════════════════════════════════

import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import type { MrReview } from "@/lib/mr-api";
import { judgeByHandle } from "@/lib/swarm-api";

interface MrReviewCardProps {
  review: MrReview;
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

export function MrReviewCard({ review }: MrReviewCardProps) {
  const isOptimistic = review.id.startsWith("optimistic-");
  // Phase 43 — reviews signées par un juge du Swarm (bot + swarm_run_id).
  const judge = judgeByHandle(review.reviewer_handle);
  const isBot = !!judge || !!review.swarm_run_id;
  const verdict =
    review.verdict === "approve"
      ? { label: "✅ Approved", className: "mr-verdict-approve" }
      : review.verdict === "comment"
        ? { label: "💬 Commented", className: "mr-verdict-comment" }
        : { label: "⚡ Changes Requested", className: "mr-verdict-changes" };
  const reviewer = isOptimistic
    ? "You"
    : judge
      ? `${judge.emoji} ${judge.name}`
      : (review.reviewer_handle ?? review.reviewer_id.slice(0, 8));

  return (
    <div
      className={`mr-review-card ${isOptimistic ? "mr-review-optimistic" : ""} ${isBot ? "mr-review-bot" : ""}`}
    >
      <div className="mr-review-header">
        <span className={`mr-review-verdict ${verdict.className}`}>{verdict.label}</span>
        <span className="mr-review-meta">
          <span className="mr-review-reviewer">
            {reviewer}
            {isBot && <span className="mr-review-bot-badge">🐝 Swarm</span>}
          </span>
          <span className="mr-review-dot">·</span>
          <span className="mr-review-time">
            {formatRelativeTime(review.created_at)}
          </span>
        </span>
      </div>
      {review.body &&
        (isBot ? (
          <div className="mr-review-body mr-review-markdown">
            <ReactMarkdown remarkPlugins={[remarkGfm]}>{review.body}</ReactMarkdown>
          </div>
        ) : (
          <div className="mr-review-body">{review.body}</div>
        ))}
    </div>
  );
}
