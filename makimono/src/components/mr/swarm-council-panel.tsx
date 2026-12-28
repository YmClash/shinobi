"use client";

// ═══════════════════════════════════════════════════════════════
// Swarm Council Panel — Onglet « 🐝 Conseil » d'une MR (Phase 43)
// Tribunal de Revue Multi-Agents : Sannin · Oracle · Ronin
// Verdict non bloquant (Q1) : il se lit ici et dans `jutsu/swarm`.
// ═══════════════════════════════════════════════════════════════

import { useState } from "react";
import {
  SWARM_JUDGES,
  isActiveRun,
  listSwarmRuns,
  type SwarmAgentResult,
  type SwarmFinding,
  type SwarmJudgeMeta,
  type SwarmRun,
  type SwarmStatus,
} from "@/lib/swarm-api";

// ── Props ─────────────────────────────────────────────────────

interface SwarmCouncilPanelProps {
  owner: string;
  repo: string;
  number: number;
  status: SwarmStatus | null;
  loading: boolean;
  error: string | null;
  invoking: boolean;
  pending: boolean;
  onInvoke: () => void;
  /** Chemins présents dans le diff de la MR (findings cliquables). */
  diffPaths: Set<string>;
  /** Saut vers `file:line` dans l'onglet Files Changed. */
  onFindingClick: (path: string, line: number | null) => void;
}

// ── Helpers d'affichage ───────────────────────────────────────

const CONSENSUS_LABEL: Record<string, string> = {
  strict: "Strict · 1 veto bloque",
  majority: "Majorité · 2/3",
  advisory: "Consultatif",
};

const TRIGGER_LABEL: Record<string, string> = {
  mr_opened: "ouverture de la MR",
  push: "push",
  after_stages: "pipeline réussi",
  manual: "invocation manuelle",
};

const VERDICT_PILL: Record<string, { label: string; tone: string }> = {
  approve: { label: "✅ Approuve", tone: "approve" },
  request_changes: { label: "⚡ Modifications", tone: "changes" },
  comment: { label: "💬 Commente", tone: "comment" },
};

function privacyBadge(mode: string | null): { icon: string; label: string; tone: string } | null {
  switch (mode) {
    case "local":
      return { icon: "🔒", label: "LLM local", tone: "local" };
    case "local_fallback":
      return { icon: "🛡️", label: "Repli local (confidentialité)", tone: "local" };
    case "external_allowed":
      return { icon: "🌐", label: "LLM externe autorisé", tone: "external" };
    default:
      return null;
  }
}

function scoreTone(score: number | null | undefined): "high" | "mid" | "low" | "none" {
  if (score === null || score === undefined) return "none";
  if (score >= 8) return "high";
  if (score >= 5) return "mid";
  return "low";
}

function relativeTime(dateStr: string | null): string {
  if (!dateStr) return "";
  const mins = Math.floor((Date.now() - new Date(dateStr).getTime()) / 60_000);
  if (mins < 1) return "à l'instant";
  if (mins < 60) return `il y a ${mins} min`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `il y a ${hours} h`;
  return new Date(dateStr).toLocaleDateString();
}

function formatDuration(ms: number): string {
  if (!ms) return "";
  return ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(1)} s`;
}

// ── Jauge circulaire /10 ──────────────────────────────────────

function ScoreRing({ score, size = 56 }: { score: number | null | undefined; size?: number }) {
  const r = (size - 8) / 2;
  const c = 2 * Math.PI * r;
  const value = score ?? 0;
  const tone = scoreTone(score);
  return (
    <div className={`swarm-ring swarm-ring-${tone}`} style={{ width: size, height: size }}>
      <svg width={size} height={size} viewBox={`0 0 ${size} ${size}`} aria-hidden>
        <circle className="swarm-ring-track" cx={size / 2} cy={size / 2} r={r} />
        <circle
          className="swarm-ring-value"
          cx={size / 2}
          cy={size / 2}
          r={r}
          strokeDasharray={c}
          strokeDashoffset={c - (c * Math.min(value, 10)) / 10}
        />
      </svg>
      <span className="swarm-ring-label">
        {score === null || score === undefined ? "—" : Math.round(value)}
        <small>/10</small>
      </span>
    </div>
  );
}

// ── Bandeau de verdict ────────────────────────────────────────

function VerdictBanner({ run, pending }: { run: SwarmRun | null; pending: boolean }) {
  if (pending && (!run || isActiveRun(run) || run.status !== "completed")) {
    return (
      <div className="swarm-banner swarm-banner-pending" role="status">
        <div className="swarm-hive" aria-hidden>
          <span /> <span /> <span />
        </div>
        <div className="swarm-banner-text">
          <strong>Le Tribunal délibère…</strong>
          <span>Sannin, Oracle et Ronin examinent le diff en parallèle.</span>
        </div>
      </div>
    );
  }
  if (!run) return null;

  if (run.status === "failed") {
    return (
      <div className="swarm-banner swarm-banner-error" role="alert">
        <span className="swarm-banner-icon">⚠️</span>
        <div className="swarm-banner-text">
          <strong>Délibération interrompue</strong>
          <span>{run.error ?? "Aucun juge n'a pu rendre de verdict."}</span>
        </div>
      </div>
    );
  }
  if (run.status === "skipped") {
    return (
      <div className="swarm-banner swarm-banner-skipped" role="status">
        <span className="swarm-banner-icon">🔒</span>
        <div className="swarm-banner-text">
          <strong>Tribunal ajourné</strong>
          <span>{run.error ?? "Aucun juge autorisé pour ce dépôt."}</span>
        </div>
      </div>
    );
  }

  const verdict = run.final_verdict ?? "commented";
  const isVeto = verdict === "changes_requested";
  const dissent = run.agent_results.filter((r) => r.verdict === "request_changes").length;
  const title =
    verdict === "approved"
      ? "Le Conseil approuve cette MR"
      : isVeto
        ? run.consensus_rule === "strict"
          ? "Veto du Conseil — modifications requises"
          : "Le Conseil demande des modifications"
        : "Le Conseil a rendu ses observations";

  return (
    <div className={`swarm-banner swarm-banner-${verdict}`} role="status">
      <span className="swarm-banner-icon">{verdict === "approved" ? "⚖️" : isVeto ? "⛔" : "💬"}</span>
      <div className="swarm-banner-text">
        <strong>{title}</strong>
        <span>
          {run.final_verdict_label ?? ""}
          {isVeto && dissent > 0 && ` · ${dissent} juge${dissent > 1 ? "s" : ""} en désaccord`}
          {isVeto && " · Verdict non bloquant : le merge reste possible (Merge Guards à venir)."}
        </span>
      </div>
      <ScoreRing score={run.combined_score} size={64} />
    </div>
  );
}

// ── Carte d'un juge ───────────────────────────────────────────

function FindingRow({
  finding,
  clickable,
  onClick,
}: {
  finding: SwarmFinding;
  clickable: boolean;
  onClick: () => void;
}) {
  const icon = finding.severity === "critical" ? "🔴" : finding.severity === "warning" ? "🟠" : "🔵";
  const location = finding.file_path
    ? `${finding.file_path}${finding.line ? `:${finding.line}` : ""}`
    : null;
  return (
    <li className={`swarm-finding swarm-finding-${finding.severity}`}>
      <span className="swarm-finding-icon" aria-label={finding.severity}>
        {icon}
      </span>
      <div className="swarm-finding-body">
        {location &&
          (clickable ? (
            <button type="button" className="swarm-finding-loc" onClick={onClick} title="Voir dans le diff">
              {location} ↗
            </button>
          ) : (
            <code className="swarm-finding-loc swarm-finding-loc-static">{location}</code>
          ))}
        {finding.out_of_scope && <span className="swarm-finding-oos">hors périmètre</span>}
        <p>{finding.message}</p>
      </div>
    </li>
  );
}

function JudgeCard({
  meta,
  result,
  pending,
  index,
  diffPaths,
  onFindingClick,
}: {
  meta: SwarmJudgeMeta;
  result: SwarmAgentResult | undefined;
  pending: boolean;
  index: number;
  diffPaths: Set<string>;
  onFindingClick: (path: string, line: number | null) => void;
}) {
  const [expanded, setExpanded] = useState(false);
  const report = result?.report ?? null;
  const findings = report?.findings ?? [];
  const visible = expanded ? findings : findings.slice(0, 4);
  const privacy = privacyBadge(result?.privacy_mode ?? null);
  const verdict = result?.verdict ? VERDICT_PILL[result.verdict] : null;
  const state = pending ? "thinking" : (result?.status ?? "absent");

  return (
    <article
      className={`swarm-judge swarm-judge-${meta.id} swarm-judge-state-${state}`}
      style={{ animationDelay: `${index * 90}ms` }}
      id={`swarm-judge-${meta.id}`}
    >
      <header className="swarm-judge-head">
        <div className="swarm-judge-avatar" aria-hidden>
          {meta.emoji}
        </div>
        <div className="swarm-judge-id">
          <h4>{meta.name}</h4>
          <span>{meta.specialty}</span>
        </div>
        {!pending && report && <ScoreRing score={report.score} />}
      </header>

      {pending ? (
        <div className="swarm-judge-thinking">
          <span className="swarm-dot" />
          <span className="swarm-dot" />
          <span className="swarm-dot" />
          <em>examine le diff…</em>
        </div>
      ) : !result ? (
        <p className="swarm-judge-muted">N&apos;a pas siégé (aucun LLM routé ou juge désactivé).</p>
      ) : result.status === "failed" ? (
        <p className="swarm-judge-error">⚠️ {result.error ?? "Erreur du juge"}</p>
      ) : result.status === "skipped" ? (
        <p className="swarm-judge-muted">🔒 {result.error ?? "Ignoré par le Privacy Shield"}</p>
      ) : (
        <>
          <div className="swarm-judge-pills">
            {verdict && <span className={`swarm-pill swarm-pill-${verdict.tone}`}>{verdict.label}</span>}
            {findings.length > 0 && (
              <span className="swarm-pill swarm-pill-neutral">
                {findings.length} constat{findings.length > 1 ? "s" : ""}
              </span>
            )}
          </div>
          {report?.summary && <blockquote className="swarm-judge-summary">{report.summary}</blockquote>}
          {visible.length > 0 && (
            <ul className="swarm-findings">
              {visible.map((f, i) => (
                <FindingRow
                  key={`${f.file_path}-${f.line}-${i}`}
                  finding={f}
                  clickable={!!f.file_path && !f.out_of_scope && diffPaths.has(f.file_path)}
                  onClick={() => onFindingClick(f.file_path, f.line)}
                />
              ))}
            </ul>
          )}
          {findings.length > 4 && (
            <button type="button" className="swarm-more" onClick={() => setExpanded((v) => !v)}>
              {expanded ? "Réduire" : `Voir les ${findings.length - 4} autres constats`}
            </button>
          )}
          {findings.length === 0 && <p className="swarm-judge-muted">Aucun constat — rien à signaler.</p>}
        </>
      )}

      {!pending && result && (
        <footer className="swarm-judge-foot">
          {privacy && (
            <span className={`swarm-privacy swarm-privacy-${privacy.tone}`} title={privacy.label}>
              {privacy.icon} {privacy.label}
            </span>
          )}
          {result.model && <span className="swarm-model">{result.model}</span>}
          {result.duration_ms > 0 && <span className="swarm-duration">⏱ {formatDuration(result.duration_ms)}</span>}
        </footer>
      )}
    </article>
  );
}

// ── Historique des délibérations ──────────────────────────────

function RunHistory({ owner, repo, number, currentId }: { owner: string; repo: string; number: number; currentId?: string }) {
  const [open, setOpen] = useState(false);
  const [runs, setRuns] = useState<SwarmRun[] | null>(null);
  const [loading, setLoading] = useState(false);

  const toggle = async () => {
    const next = !open;
    setOpen(next);
    if (next && runs === null) {
      setLoading(true);
      try {
        setRuns(await listSwarmRuns(owner, repo, number, 20));
      } catch {
        setRuns([]);
      } finally {
        setLoading(false);
      }
    }
  };

  return (
    <section className="swarm-history">
      <button type="button" className="swarm-history-toggle" onClick={toggle} aria-expanded={open}>
        <span>{open ? "▾" : "▸"}</span> Historique des délibérations
      </button>
      {open && (
        <ol className="swarm-history-list">
          {loading && <li className="swarm-judge-muted">Chargement…</li>}
          {runs?.length === 0 && !loading && <li className="swarm-judge-muted">Aucune délibération.</li>}
          {runs?.map((r) => (
            <li key={r.id} className={`swarm-history-item ${r.id === currentId ? "swarm-history-current" : ""}`}>
              <span className={`swarm-history-dot swarm-history-${r.final_verdict ?? r.status}`} />
              <code>{r.commit_sha.slice(0, 8)}</code>
              <span>{r.final_verdict_label ?? r.status}</span>
              {r.combined_score !== null && <strong>{r.combined_score}/10</strong>}
              <span className="swarm-history-meta">
                {TRIGGER_LABEL[r.trigger_event] ?? r.trigger_event} · {relativeTime(r.created_at)}
              </span>
            </li>
          ))}
        </ol>
      )}
    </section>
  );
}

// ── Panneau principal ─────────────────────────────────────────

export function SwarmCouncilPanel({
  owner,
  repo,
  number,
  status,
  loading,
  error,
  invoking,
  pending,
  onInvoke,
  diffPaths,
  onFindingClick,
}: SwarmCouncilPanelProps) {
  const run = status?.run ?? null;
  const deliberating = pending || isActiveRun(run);
  const canInvoke = !!status?.can_invoke;

  if (loading && !status) {
    return (
      <div className="swarm-panel">
        <div className="swarm-grid">
          {SWARM_JUDGES.map((j) => (
            <div key={j.id} className="swarm-judge swarm-judge-skeleton animate-shimmer" />
          ))}
        </div>
      </div>
    );
  }

  return (
    <div className="swarm-panel">
      {/* ── En-tête ───────────────────────────────── */}
      <header className="swarm-head">
        <div className="swarm-head-title">
          <h3>🐝 Conseil du Swarm</h3>
          <p>
            Trois juges IA spécialisés délibèrent en parallèle ; le consensus est publié sur{" "}
            <code>jutsu/swarm</code>.
          </p>
          {run && (
            <div className="swarm-chips">
              <span className="swarm-chip">⚖️ {CONSENSUS_LABEL[run.consensus_rule] ?? run.consensus_rule}</span>
              <span className="swarm-chip">
                <code>{run.commit_sha.slice(0, 8)}</code>
              </span>
              <span className="swarm-chip">⚡ {TRIGGER_LABEL[run.trigger_event] ?? run.trigger_event}</span>
              <span className="swarm-chip">{relativeTime(run.completed_at ?? run.created_at)}</span>
            </div>
          )}
        </div>
        {canInvoke && (
          <button
            type="button"
            id="swarm-invoke-button"
            className="swarm-invoke"
            onClick={onInvoke}
            disabled={invoking || deliberating}
            title={deliberating ? "Délibération en cours" : "Relancer le Tribunal sur le dernier commit"}
          >
            <span className="swarm-invoke-glow" aria-hidden />
            {invoking ? "Convocation…" : deliberating ? "Délibération…" : run ? "🐝 Relancer le Conseil" : "🐝 Invoquer le Swarm"}
          </button>
        )}
      </header>

      {error && <div className="swarm-inline-error">⚠️ {error}</div>}

      {status && !status.enabled && (
        <div className="swarm-banner swarm-banner-skipped">
          <span className="swarm-banner-icon">💤</span>
          <div className="swarm-banner-text">
            <strong>Swarm indisponible sur cette instance</strong>
            <span>SWARM_ENABLED=false, aucun juge routé ou Kafka absent.</span>
          </div>
        </div>
      )}

      <VerdictBanner run={run} pending={deliberating} />

      {/* ── État vide ─────────────────────────────── */}
      {!run && !deliberating && status?.enabled && (
        <div className="swarm-empty">
          <div className="swarm-empty-hex" aria-hidden>🐝</div>
          <h4>Le Tribunal n&apos;a pas encore siégé</h4>
          <p>
            Activez-le dans le <code>jutsu.yml</code> de la branche cible — c&apos;est la loi du dépôt parent qui
            s&apos;applique :
          </p>
          <pre className="swarm-yaml">{`swarm:
  enabled: true
  consensus: strict      # strict | majority | advisory
  auto_trigger: on_mr    # on_mr | after_stages`}</pre>
          {!canInvoke && (
            <p className="swarm-judge-muted">Seuls le propriétaire et les collaborateurs peuvent invoquer le Swarm.</p>
          )}
        </div>
      )}

      {/* ── Les 3 juges ───────────────────────────── */}
      {(run || deliberating) && (
        <div className="swarm-grid">
          {SWARM_JUDGES.map((meta, i) => (
            <JudgeCard
              key={`${meta.id}-${run?.id ?? "pending"}-${run?.updated_at ?? ""}`}
              meta={meta}
              index={i}
              result={run?.agent_results.find((r) => r.agent === meta.id)}
              pending={deliberating}
              diffPaths={diffPaths}
              onFindingClick={onFindingClick}
            />
          ))}
        </div>
      )}

      {run && <RunHistory owner={owner} repo={repo} number={number} currentId={run.id} />}
    </div>
  );
}
