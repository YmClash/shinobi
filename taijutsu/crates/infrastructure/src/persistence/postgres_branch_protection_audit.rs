//! Postgres — Traçabilité des contournements de protection de branche (Phase D2) 🔒
//!
//! Table `branch_protection_bypasses` (migration 038).

use async_trait::async_trait;
use sqlx::PgPool;
use tracing::instrument;

use domain::entities::branch_protection::BranchProtectionBypass;
use domain::errors::DomainError;
use domain::ports::branch_protection_audit::BranchProtectionAuditRepository;

/// Implémentation PostgreSQL du port [`BranchProtectionAuditRepository`].
pub struct PostgresBranchProtectionAuditRepo {
    pool: PgPool,
}

impl PostgresBranchProtectionAuditRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl BranchProtectionAuditRepository for PostgresBranchProtectionAuditRepo {
    #[instrument(skip(self, bypass), fields(repository_id = %bypass.repository_id, ref_name = %bypass.ref_name))]
    async fn record_bypass(&self, bypass: &BranchProtectionBypass) -> Result<(), DomainError> {
        sqlx::query(
            "INSERT INTO branch_protection_bypasses \
             (id, repository_id, actor_id, ref_name, old_sha, new_sha, kind, forced, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(bypass.id)
        .bind(bypass.repository_id)
        .bind(bypass.actor_id)
        .bind(&bypass.ref_name)
        .bind(&bypass.old_sha)
        .bind(&bypass.new_sha)
        .bind(bypass.kind.as_sql_str())
        .bind(bypass.forced)
        .bind(bypass.created_at)
        .execute(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(format!("branch_protection_bypasses insert: {e}")))?;
        Ok(())
    }
}

