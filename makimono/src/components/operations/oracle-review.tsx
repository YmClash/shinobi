"use client";

import { useEffect, useState } from "react";
import { SafeMarkdown, type SafeMarkdownClassNames } from "@/components/ui/safe-markdown";
import { Skeleton } from "@/components/ui/skeleton";
import { useOperationReviews } from "@/hooks/use-api";

// ── Markdown (Phase D8) — classes oracle-md-* conservées, politique de sécurité fixe ──

const ORACLE_MD_CLASSES: SafeMarkdownClassNames = {
  h2: "oracle-md-h2",
  h3: "oracle-md-h3",
  ul: "oracle-md-ul",
  ol: "oracle-md-ol",
  li: "oracle-md-li",
  code: "oracle-md-code-inline",
  codeBlock: "oracle-md-code-block",
  pre: "oracle-md-pre",
  strong: "oracle-md-strong",
  p: "oracle-md-p",
};

// ── Types ───────────────────────────────────────────────────

type ScoreTier = "green" | "yellow" | "red";

function getScoreTier(score: number): ScoreTier {
  if (score >= 0.8) return "green";
  if (score >= 0.5) return "yellow";
  return "red";
}

// ── Composant principal ─────────────────────────────────────

interface OracleReviewProps {
  operationId: string;
  repoPrefix: string;
}

/**
 * Encart auto-révélé pour les reviews de l'Oracle.
 * Apparaît avec une animation fade-in quand la review est disponible.
 * Polling toutes les 5 secondes via useOperationReviews.
 */
export function OracleReview({ operationId, repoPrefix }: OracleReviewProps) {
  const { data, loading } = useOperationReviews(repoPrefix, operationId);
  const [isVisible, setIsVisible] = useState(false);

  const hasReviews = data && data.reviews.length > 0;

  // Animation d'apparition : transition smooth quand la review arrive.
  useEffect(() => {
    if (hasReviews && !isVisible) {
      // Petit délai pour que l'animation soit perceptible.
      const timer = setTimeout(() => setIsVisible(true), 100);
      return () => clearTimeout(timer);
    }
  }, [hasReviews, isVisible]);

  // État initial : rien du tout (pas d'encart vide).
  if (!hasReviews && !loading) return null;

  // État de chargement initial (première requête seulement).
  if (loading && !data) {
    return (
      <div className="oracle-review-container oracle-loading">
        <div className="oracle-header">
          <span className="oracle-icon">🔮</span>
          <span className="oracle-title">L&apos;Oracle analyse...</span>
          <span className="oracle-spinner" />
        </div>
      </div>
    );
  }

  // Pas encore de review — en attente silencieuse.
  if (!hasReviews) return null;

  const review = data!.reviews[0]; // La plus récente (triée DESC).
  const scoreTier = review.score !== null ? getScoreTier(review.score) : null;

  return (
    <div
      className={`oracle-review-container ${isVisible ? "oracle-visible" : "oracle-hidden"} ${scoreTier ? `oracle-tier-${scoreTier}` : ""}`}
    >
      {/* ── Header ──────────────────────────── */}
      <div className="oracle-header">
        <span className="oracle-icon">🔮</span>
        <span className="oracle-title">Review de l&apos;Agent Oracle</span>
        <div className="oracle-badges">
          <ModelBadge model={review.model} />
          <DurationBadge durationMs={review.duration_ms} />
        </div>
      </div>

      {/* ── Score Gauge ──────────────────────── */}
      {review.score !== null && (
        <div className="oracle-gauge-section">
          <ScoreGauge score={review.score} />
          <ScoreLabel score={review.score} />
        </div>
      )}

      {/* ── Summary ─────────────────────────── */}
      <div className="oracle-summary">{review.summary}</div>

      {/* ── Content (Markdown) ──────────────── */}
      <div className="oracle-content">
        <SafeMarkdown text={review.content} classNames={ORACLE_MD_CLASSES} />
      </div>

      {/* ── Footer (timestamp) ──────────────── */}
      <div className="oracle-footer">
        <span>
          Généré le{" "}
          {new Date(review.created_at).toLocaleString("fr-FR", {
            day: "2-digit",
            month: "short",
            year: "numeric",
            hour: "2-digit",
            minute: "2-digit",
          })}
        </span>
      </div>
    </div>
  );
}

// ── Jauge Thermique Circulaire (SVG) ────────────────────────

const GAUGE_SIZE = 72;
const GAUGE_STROKE = 5;
const GAUGE_RADIUS = (GAUGE_SIZE - GAUGE_STROKE) / 2;
const GAUGE_CIRCUMFERENCE = 2 * Math.PI * GAUGE_RADIUS;

function ScoreGauge({ score }: { score: number }) {
  const [animated, setAnimated] = useState(false);
  const percent = Math.round(score * 100);
  const tier = getScoreTier(score);
  const offset = GAUGE_CIRCUMFERENCE * (1 - score);

  // Déclenche l'animation après le mount pour la transition CSS.
  useEffect(() => {
    const timer = setTimeout(() => setAnimated(true), 50);
    return () => clearTimeout(timer);
  }, []);

  return (
    <div className={`oracle-gauge oracle-gauge-${tier}`}>
      <svg
        width={GAUGE_SIZE}
        height={GAUGE_SIZE}
        viewBox={`0 0 ${GAUGE_SIZE} ${GAUGE_SIZE}`}
        className="oracle-gauge-svg"
      >
        {/* Track (fond) */}
        <circle
          cx={GAUGE_SIZE / 2}
          cy={GAUGE_SIZE / 2}
          r={GAUGE_RADIUS}
          fill="none"
          stroke="currentColor"
          strokeWidth={GAUGE_STROKE}
          className="oracle-gauge-track"
        />
        {/* Progress (valeur) */}
        <circle
          cx={GAUGE_SIZE / 2}
          cy={GAUGE_SIZE / 2}
          r={GAUGE_RADIUS}
          fill="none"
          stroke="currentColor"
          strokeWidth={GAUGE_STROKE}
          strokeDasharray={GAUGE_CIRCUMFERENCE}
          strokeDashoffset={animated ? offset : GAUGE_CIRCUMFERENCE}
          strokeLinecap="round"
          className="oracle-gauge-progress"
          transform={`rotate(-90 ${GAUGE_SIZE / 2} ${GAUGE_SIZE / 2})`}
        />
      </svg>
      {/* Score au centre */}
      <span className="oracle-gauge-text">{percent}%</span>
    </div>
  );
}

// ── Score Label ─────────────────────────────────────────────

function ScoreLabel({ score }: { score: number }) {
  const tier = getScoreTier(score);
  const labels: Record<ScoreTier, string> = {
    green: "Code de qualité",
    yellow: "Améliorations suggérées",
    red: "Attention requise",
  };
  const icons: Record<ScoreTier, string> = {
    green: "✅",
    yellow: "⚠️",
    red: "🚨",
  };
  return (
    <div className={`oracle-score-label oracle-score-label-${tier}`}>
      <span>{icons[tier]}</span>
      <span>{labels[tier]}</span>
    </div>
  );
}

// ── Sous-composants (Badges) ────────────────────────────────

function ModelBadge({ model }: { model: string }) {
  return (
    <span className="oracle-badge oracle-badge-model">
      🦙 {model}
    </span>
  );
}

function DurationBadge({ durationMs }: { durationMs: number }) {
  const seconds = (durationMs / 1000).toFixed(1);
  return (
    <span className="oracle-badge oracle-badge-duration">
      ⏱️ {seconds}s
    </span>
  );
}

// ── Loading skeleton ────────────────────────────────────────

export function OracleReviewSkeleton() {
  return (
    <div className="oracle-review-container oracle-loading">
      <div className="oracle-header">
        <Skeleton className="h-5 w-5 rounded-full" />
        <Skeleton className="h-4 w-48" />
      </div>
      <Skeleton className="h-3 w-3/4 mt-2" />
      <div className="mt-3 space-y-2">
        <Skeleton className="h-3 w-full" />
        <Skeleton className="h-3 w-5/6" />
        <Skeleton className="h-3 w-4/6" />
      </div>
    </div>
  );
}
