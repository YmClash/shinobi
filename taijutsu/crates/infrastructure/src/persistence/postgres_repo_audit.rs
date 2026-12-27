//! Postgres — Journal d'audit générique par dépôt (Phase D2 / Session 8 Ch3) 📒
//!
//! Table `repo_audit_events` (migration 038).

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};
use tracing::instrument;
use uuid::Uuid;

use domain::entities::repo_audit::RepoAuditEvent;
use domain::errors::DomainError;
use domain::ports::repo_audit::RepoAuditRepository;

/// Implémentation PostgreSQL du port [`RepoAuditRepository`].
pub struct PostgresRepoAuditRepo {
    pool: PgPool,
}

impl PostgresRepoAuditRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

fn row_to_audit_event(row: sqlx::postgres::PgRow) -> Result<RepoAuditEvent, DomainError> {
    Ok(RepoAuditEvent {
        id: row
            .try_get("id")
            .map_err(|e| DomainError::Persistence(format!("repo_audit_events.id: {e}")))?,
        repository_id: row
            .try_get("repository_id")
            .map_err(|e| DomainError::Persistence(format!("repo_audit_events.repository_id: {e}")))?,
        actor_id: row
            .try_get("actor_id")
            .map_err(|e| DomainError::Persistence(format!("repo_audit_events.actor_id: {e}")))?,
        event_type: row
            .try_get("event_type")
            .map_err(|e| DomainError::Persistence(format!("repo_audit_events.event_type: {e}")))?,
        payload: row
            .try_get("payload")
            .map_err(|e| DomainError::Persistence(format!("repo_audit_events.payload: {e}")))?,
        created_at: row
            .try_get::<DateTime<Utc>, _>("created_at")
            .map_err(|e| DomainError::Persistence(format!("repo_audit_events.created_at: {e}")))?,
    })
}

#[async_trait]
impl RepoAuditRepository for PostgresRepoAuditRepo {
    #[instrument(skip(self, event), fields(repository_id = %event.repository_id, event_type = %event.event_type))]
    async fn record(&self, event: &RepoAuditEvent) -> Result<(), DomainError> {
        sqlx::query(
            "INSERT INTO repo_audit_events (id, repository_id, actor_id, event_type, payload, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(event.id)
        .bind(event.repository_id)
        .bind(event.actor_id)
        .bind(&event.event_type)
        .bind(&event.payload)
        .bind(event.created_at)
        .execute(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(format!("repo_audit_events insert: {e}")))?;
        Ok(())
    }

    #[instrument(skip(self), fields(repository_id = %repository_id, event_type = ?event_type, limit, offset))]
    async fn list_by_repo(
        &self,
        repository_id: &Uuid,
        event_type: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<(Vec<RepoAuditEvent>, i64), DomainError> {
        // Garde-fou #4 (Session 8 Ch3) : tie-breaker déterministe `created_at DESC, id DESC`
        // couvert par `idx_repo_audit_events_repo (repository_id, created_at DESC)`.
        let (rows, total_row) = if let Some(ev_type) = event_type {
            let rows = sqlx::query(
                "SELECT id, repository_id, actor_id, event_type, payload, created_at \
                 FROM repo_audit_events \
                 WHERE repository_id = $1 AND event_type = $2 \
                 ORDER BY created_at DESC, id DESC \
                 LIMIT $3 OFFSET $4",
            )
            .bind(repository_id)
            .bind(ev_type)
            .bind(limit as i64)
            .bind(offset as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| DomainError::Persistence(format!("repo_audit_events select: {e}")))?;

            let count = sqlx::query(
                "SELECT COUNT(*) AS total FROM repo_audit_events \
                 WHERE repository_id = $1 AND event_type = $2",
            )
            .bind(repository_id)
            .bind(ev_type)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| DomainError::Persistence(format!("repo_audit_events count: {e}")))?;

            (rows, count)
        } else {
            let rows = sqlx::query(
                "SELECT id, repository_id, actor_id, event_type, payload, created_at \
                 FROM repo_audit_events \
                 WHERE repository_id = $1 \
                 ORDER BY created_at DESC, id DESC \
                 LIMIT $2 OFFSET $3",
            )
            .bind(repository_id)
            .bind(limit as i64)
            .bind(offset as i64)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| DomainError::Persistence(format!("repo_audit_events select: {e}")))?;

            let count = sqlx::query(
                "SELECT COUNT(*) AS total FROM repo_audit_events WHERE repository_id = $1",
            )
            .bind(repository_id)
            .fetch_one(&self.pool)
            .await
            .map_err(|e| DomainError::Persistence(format!("repo_audit_events count: {e}")))?;

            (rows, count)
        };

        let total: i64 = total_row
            .try_get("total")
            .map_err(|e| DomainError::Persistence(format!("repo_audit_events total: {e}")))?;
        let items: Result<Vec<RepoAuditEvent>, DomainError> =
            rows.into_iter().map(row_to_audit_event).collect();
        Ok((items?, total))
    }
}

