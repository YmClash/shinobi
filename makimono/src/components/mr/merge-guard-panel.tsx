"use client";

// ═══════════════════════════════════════════════════════════════
// Merge Guard Panel — Phase 43-D (Merge Guards) 🛡️
// Checklist type GitHub : CI verte · Veto du Tribunal
// Masqué si aucune protection n'est active sur le dépôt.
// ═══════════════════════════════════════════════════════════════

import { GUARD_LABELS, hasActiveRules, type GuardCheck, type MergeGuardReport } from "@/lib/merge-guard-api";

const STATE_ICON: Record<GuardCheck["state"], string> = {
  passing: "✅",
  pending: "⏳",
  failing: "❌",
  absent: "➖",
  unavailable: "⚠️",
};

interface MergeGuardPanelProps {
  report: MergeGuardReport | null;
}

export function MergeGuardPanel({ report }: MergeGuardPanelProps) {
  if (!report || !hasActiveRules(report) || report.checks.length === 0) return null;

  const pending = report.checks.some((c) => c.state === "pending");
  const tone = report.blocked ? (pending ? "pending" : "blocked") : "clear";
  const title = report.blocked
    ? pending
      ? "Protections en attente"
      : "Merge bloqué par les protections"
    : "Toutes les protections sont satisfaites";

  return (
    <section
      id="mr-merge-guard-panel"
      className={`mg-panel mg-panel-${tone} animate-fade-in-up`}
      aria-live="polite"
      aria-label="Protections du merge"
    >
      <header className="mg-head">
        <span className="mg-shield" aria-hidden>🛡️</span>
        <span className="mg-title">{title}</span>
        {report.head_sha && (
          <code className="mg-sha" title={report.head_sha}>{report.head_sha.slice(0, 8)}</code>
        )}
      </header>

      <ul className="mg-checks">
        {report.checks.map((c) => (
          <li key={c.kind} className={`mg-check mg-check-${c.state}${c.blocking ? " mg-check-blocking" : ""}`}>
            <span className={`mg-check-icon${c.state === "pending" ? " mg-spin" : ""}`} aria-hidden>
              {/* Phase D1 — CI obligatoire mais absente : icône d'interdiction. */}
              {c.state === "absent" && c.blocking ? "🚫" : STATE_ICON[c.state]}
            </span>
            <span className="mg-check-kind">{GUARD_LABELS[c.kind]}</span>
            <span className="mg-check-reason">{c.reason}</span>
            {c.blocking && <span className="mg-check-tag">bloquant</span>}
          </li>
        ))}
      </ul>

      {report.blocked && (
        <p className="mg-foot">
          {report.can_bypass
            ? "En tant que propriétaire, vous pouvez forcer le merge (« Merger quand même… ») — le contournement sera tracé."
            : pending
              ? "Le merge se débloquera automatiquement dès que les vérifications seront terminées."
              : "Corrigez la MR (nouveau push) ou demandez au propriétaire du dépôt."}
        </p>
      )}
    </section>
  );
}
