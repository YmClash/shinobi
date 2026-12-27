"use client";

// ═══════════════════════════════════════════════════════════════
// Audit Log Card — Session 8 Ch3 (Journal d'audit par dépôt) 📒
// GET /api/v1/repos/{owner}/{repo}/audit-events (owner humain uniquement)
//
// Garde-fou #5 :
// - Rendu structuré pour `branch_protection_bypass` ;
// - Rendu de repli générique propre pour tout futur `event_type` ;
// - État explicite « Réservé au propriétaire du dépôt » sur HTTP 403 ;
// - Contrastes validés thèmes sombres & Parchemin (`[data-theme="scroll"]`).
// ═══════════════════════════════════════════════════════════════

import { useCallback, useEffect, useState } from "react";
import { ApiError } from "@/lib/api";
import {
  fetchRepoAuditEvents,
  type RepoAuditEventItem,
  type RepoAuditEventsResponse,
} from "@/lib/repo-settings-api";

const PAGE_SIZE = 25;

const EVENT_FILTERS: { value: string; label: string }[] = [
  { value: "", label: "Tous les événements" },
  { value: "branch_protection_bypass", label: "Contournements de protection de branche" },
];

function stripHeadsPrefix(refName: string): string {
  return refName.startsWith("refs/heads/") ? refName.slice("refs/heads/".length) : refName;
}

function shortSha(value: unknown): string {
  if (typeof value !== "string" || value.length === 0) return "00000000";
  return value.slice(0, 8);
}

function formatDate(iso: string): string {
  try {
    return new Intl.DateTimeFormat("fr-FR", {
      dateStyle: "medium",
      timeStyle: "short",
    }).format(new Date(iso));
  } catch {
    return iso;
  }
}

function formatEventLabel(eventType: string): { icon: string; label: string } {
  switch (eventType) {
    case "branch_protection_bypass":
      return { icon: "🛡️", label: "Contournement protection de branche" };
    default:
      return { icon: "📒", label: eventType };
  }
}

function renderEventDetails(event: RepoAuditEventItem) {
  if (event.event_type === "branch_protection_bypass") {
    const p = event.payload ?? {};
    const refRaw = typeof p.ref_name === "string" ? p.ref_name : "inconnue";
    const branch = stripHeadsPrefix(refRaw);
    const kind = typeof p.kind === "string" ? p.kind : "update";
    const forced = p.forced === true;
    const oldSha = shortSha(p.old_sha);
    const newSha = shortSha(p.new_sha);

    return (
      <div className="st-audit-detail">
        <div className="st-audit-meta-row">
          <span className="st-audit-pill">
            🌿 <code>{branch}</code>
          </span>
          <span className="st-audit-sha">
            <code>{oldSha}</code> → <code>{newSha}</code>
          </span>
          <span className={`st-badge ${forced ? "st-badge-danger" : "st-badge-neutral"}`}>
            {forced ? "⚠️ Force-push" : kind === "create" ? "✨ Création" : "↗️ Fast-forward"}
          </span>
        </div>
      </div>
    );
  }

  // Repli générique propre pour tout futur type d'événement (Garde-fou #5)
  const serialized = JSON.stringify(event.payload ?? {}, null, 2);
  return (
    <div className="st-audit-detail">
      <pre className="st-audit-raw">{serialized}</pre>
    </div>
  );
}

interface AuditLogCardProps {
  owner: string;
  repo: string;
}

export function AuditLogCard({ owner, repo }: AuditLogCardProps) {
  const [data, setData] = useState<RepoAuditEventsResponse | null>(null);
  const [offset, setOffset] = useState(0);
  const [eventType, setEventType] = useState("");
  const [loading, setLoading] = useState(true);
  const [errorStatus, setErrorStatus] = useState<number | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [refreshTick, setRefreshTick] = useState(0);

  useEffect(() => {
    let cancelled = false;
    fetchRepoAuditEvents(owner, repo, {
      limit: PAGE_SIZE,
      offset,
      eventType: eventType || undefined,
    })
      .then((res) => {
        if (cancelled) return;
        setData(res);
        setErrorStatus(null);
        setErrorMessage(null);
      })
      .catch((err: unknown) => {
        if (cancelled) return;
        setData(null);
        if (err instanceof ApiError) {
          setErrorStatus(err.status);
          setErrorMessage(err.message);
        } else {
          setErrorStatus(null);
          setErrorMessage(err instanceof Error ? err.message : "Erreur de chargement");
        }
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });

    return () => {
      cancelled = true;
    };
  }, [owner, repo, offset, eventType, refreshTick]);

  const handleFilterChange = useCallback((nextType: string) => {
    setLoading(true);
    setOffset(0);
    setEventType(nextType);
  }, []);

  const handlePage = useCallback((nextOffset: number) => {
    setLoading(true);
    setOffset(Math.max(0, nextOffset));
  }, []);

  const handleRefresh = useCallback(() => {
    setLoading(true);
    setRefreshTick((t) => t + 1);
  }, []);

  const items = data?.items ?? [];
  const total = data?.total ?? 0;
  const pageCount = Math.max(1, Math.ceil(total / PAGE_SIZE));
  const currentPage = Math.floor(offset / PAGE_SIZE) + 1;
  const hasPrev = offset > 0;
  const hasNext = offset + PAGE_SIZE < total;

  return (
    <section className="st-card" aria-labelledby="st-audit-title">
      <div className="st-card-head">
        <div>
          <h2 id="st-audit-title" className="st-card-title">
            📒 Journal d&apos;audit du dépôt
          </h2>
          <p className="st-card-sub">
            Historique immuable des opérations sensibles (contournements de protection de branche,
            actions de gouvernance). Accessible uniquement au propriétaire humain.
          </p>
        </div>
        {data && (
          <span className="st-badge st-badge-neutral" id="st-audit-total">
            {total} événement{total > 1 ? "s" : ""}
          </span>
        )}
      </div>

      {/* Contrôles filtre + rafraîchissement (masqués si accès refusé 403/404) */}
      {errorStatus !== 403 && errorStatus !== 404 && (
        <div className="st-audit-toolbar">
          <label className="st-audit-filter-label" htmlFor="st-audit-event-filter">
            Type :
          </label>
          <select
            id="st-audit-event-filter"
            className="st-select"
            value={eventType}
            onChange={(e) => handleFilterChange(e.target.value)}
            disabled={loading}
          >
            {EVENT_FILTERS.map((f) => (
              <option key={f.value || "all"} value={f.value}>
                {f.label}
              </option>
            ))}
          </select>
          <button
            type="button"
            className="st-action-btn"
            onClick={handleRefresh}
            disabled={loading}
          >
            🔄 Actualiser
          </button>
        </div>
      )}

      {loading && <div className="st-skeleton" style={{ marginTop: "0.75rem" }} />}

      {!loading && errorStatus === 403 && (
        <div className="st-warn" id="st-audit-owner-only" role="status">
          🛡️ <strong>Réservé au propriétaire du dépôt.</strong> Seul le propriétaire humain de{" "}
          <code>
            {owner}/{repo}
          </code>{" "}
          peut consulter le journal d&apos;audit (les collaborateurs et agents IA n&apos;y ont pas
          accès).
        </div>
      )}

      {!loading && errorStatus === 404 && (
        <div className="st-error" role="alert">
          ⚠️ Dépôt introuvable ou accès refusé.
        </div>
      )}

      {!loading && errorMessage && errorStatus !== 403 && errorStatus !== 404 && (
        <div className="st-error" role="alert">
          ⚠️ {errorMessage}
        </div>
      )}

      {!loading && !errorMessage && items.length === 0 && (
        <p className="st-note st-audit-empty" id="st-audit-empty">
          Aucun événement d&apos;audit enregistré pour ce dépôt
          {eventType ? ` (filtre : ${eventType})` : ""}.
        </p>
      )}

      {!loading && !errorMessage && items.length > 0 && (
        <>
          <ul className="st-audit-list" id="st-audit-list">
            {items.map((ev) => {
              const badge = formatEventLabel(ev.event_type);
              return (
                <li key={ev.id} className="st-audit-item">
                  <div className="st-audit-item-head">
                    <span className="st-audit-event-type">
                      <span aria-hidden="true">{badge.icon}</span> {badge.label}
                    </span>
                    <span className="st-audit-actor">
                      par <strong>@{ev.actor_handle}</strong> ·{" "}
                      <time dateTime={ev.created_at}>{formatDate(ev.created_at)}</time>
                    </span>
                  </div>
                  {renderEventDetails(ev)}
                </li>
              );
            })}
          </ul>

          {total > PAGE_SIZE && (
            <div className="st-audit-pager" aria-label="Pagination du journal d'audit">
              <button
                type="button"
                className="st-action-btn"
                disabled={!hasPrev}
                onClick={() => handlePage(offset - PAGE_SIZE)}
              >
                ← Précédent
              </button>
              <span className="st-note">
                Page {currentPage} / {pageCount} ({total} au total)
              </span>
              <button
                type="button"
                className="st-action-btn"
                disabled={!hasNext}
                onClick={() => handlePage(offset + PAGE_SIZE)}
              >
                Suivant →
              </button>
            </div>
          )}
        </>
      )}
    </section>
  );
}

