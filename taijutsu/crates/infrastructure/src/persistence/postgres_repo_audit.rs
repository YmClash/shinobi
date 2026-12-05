//! Postgres — Journal d'audit générique par dépôt (Phase D2) 📒
//!
//! Table `repo_audit_events` (migration 038).

use async_trait::async_trait;
use sqlx::PgPool;
use tracing::instrument;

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
}

