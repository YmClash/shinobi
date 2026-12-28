//! Adaptateur Fūinjutsu — PostgreSQL RepoRepository.
//!
//! Implémentation concrète du port `RepoRepository`
//! utilisant PostgreSQL via sqlx pour la persistence des dépôts.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};
use tracing::instrument;
use uuid::Uuid;

use domain::entities::branch_protection::BranchProtectionRules;
use domain::entities::llm_routing::RepoLlmRoutes;
use domain::entities::merge_guard::{CiGuardMode, MergeGuardRules};
use domain::entities::repository::{Repository, Visibility};
use domain::errors::DomainError;
use domain::ports::repo_repository::RepoRepository;

/// Adaptateur PostgreSQL pour la persistence des dépôts.
#[derive(Debug, Clone)]
pub struct PostgresRepoRepository {
    pool: PgPool,
}

impl PostgresRepoRepository {
    /// Construit un nouveau repository avec le pool de connexions fourni.
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Reconstruit une entité `Repository` à partir d'une ligne PostgreSQL.
fn row_to_repository(row: sqlx::postgres::PgRow) -> Result<Repository, DomainError> {
    let visibility_str: String = row
        .try_get("visibility")
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

    let visibility = Visibility::from_sql_str(&visibility_str).ok_or_else(|| {
        DomainError::Persistence(format!("Unknown visibility: {visibility_str}"))
    })?;

    Ok(Repository {
        id: row
            .try_get("id")
            .map_err(|e| DomainError::Persistence(e.to_string()))?,
        owner_id: row
            .try_get("owner_id")
            .map_err(|e| DomainError::Persistence(e.to_string()))?,
        name: row
            .try_get("name")
            .map_err(|e| DomainError::Persistence(e.to_string()))?,
        display_name: row
            .try_get("display_name")
            .map_err(|e| DomainError::Persistence(e.to_string()))?,
        description: row
            .try_get("description")
            .map_err(|e| DomainError::Persistence(e.to_string()))?,
        visibility,
        default_branch: row
            .try_get("default_branch")
            .map_err(|e| DomainError::Persistence(e.to_string()))?,
        created_at: row
            .try_get::<DateTime<Utc>, _>("created_at")
            .map_err(|e| DomainError::Persistence(e.to_string()))?,
        mirror_source_url: row
            .try_get("mirror_source_url")
            .map_err(|e| DomainError::Persistence(e.to_string()))?,
        mirror_synced_at: row
            .try_get::<Option<DateTime<Utc>>, _>("mirror_synced_at")
            .map_err(|e| DomainError::Persistence(e.to_string()))?,
        deleted_at: row
            .try_get::<Option<DateTime<Utc>>, _>("deleted_at")
            .map_err(|e| DomainError::Persistence(e.to_string()))?,
        forked_from_id: row
            .try_get::<Option<Uuid>, _>("forked_from_id")
            .map_err(|e| DomainError::Persistence(e.to_string()))?,
        allow_external_llm: row
            .try_get::<bool, _>("allow_external_llm")
            .map_err(|e| DomainError::Persistence(e.to_string()))?,
        // Phase 42-pre V2 — Lecture tolérante JSONB (clé legacy ignorée sans erreur).
        llm_routes: row
            .try_get::<serde_json::Value, _>("llm_routes")
            .ok()
            .and_then(|v| match serde_json::from_value::<RepoLlmRoutes>(v) {
                Ok(routes) => Some(routes),
                Err(e) => {
                    tracing::warn!(error = %e, "⚠️ llm_routes JSONB illisible — défaut serveur utilisé");
                    None
                }
            })
            .unwrap_or_default(),
        // Phase 43-D — Merge Guards 🛡️
        merge_guards: MergeGuardRules {
            // Phase D1 — enum `ci_guard_mode` (migration 037). La contrainte
            // CHECK SQL borne les valeurs ; repli défensif sur `Off`.
            ci_mode: CiGuardMode::from_sql(
                &row.try_get::<String, _>("ci_guard_mode")
                    .map_err(|e| DomainError::Persistence(e.to_string()))?,
            )
            .unwrap_or_default(),
            swarm_veto_blocks: row
                .try_get::<bool, _>("swarm_veto_blocks")
                .map_err(|e| DomainError::Persistence(e.to_string()))?,
        },
        // Phase D2 — Protection de branche au push 🔒
        branch_protection: BranchProtectionRules {
            patterns: row
                .try_get::<Vec<String>, _>("protected_branches")
                .map_err(|e| DomainError::Persistence(e.to_string()))?,
            owner_can_push: row
                .try_get::<bool, _>("protected_owner_can_push")
                .map_err(|e| DomainError::Persistence(e.to_string()))?,
        },
    })
}

#[async_trait]
impl RepoRepository for PostgresRepoRepository {
    #[instrument(skip(self, repo), fields(repo_id = %repo.id, name = %repo.name))]
    async fn save(&self, repo: &Repository) -> Result<(), DomainError> {
        sqlx::query(
            r#"
            INSERT INTO repositories (id, owner_id, name, display_name, description, visibility, default_branch, created_at, mirror_source_url, mirror_synced_at, forked_from_id, allow_external_llm)
            VALUES ($1, $2, $3, $4, $5, $6::visibility, $7, $8, $9, $10, $11, $12)
            "#,
        )
        .bind(repo.id)
        .bind(repo.owner_id)
        .bind(&repo.name)
        .bind(&repo.display_name)
        .bind(&repo.description)
        .bind(repo.visibility.as_sql_str())
        .bind(&repo.default_branch)
        .bind(repo.created_at)
        .bind(&repo.mirror_source_url)
        .bind(repo.mirror_synced_at)
        .bind(repo.forked_from_id)
        .bind(repo.allow_external_llm)
        .execute(&self.pool)
        .await
        .map_err(|e| {
            if e.to_string().contains("duplicate key") || e.to_string().contains("unique") {
                DomainError::Duplicate(format!(
                    "Dépôt '{}/{}' existe déjà",
                    repo.owner_id, repo.name
                ))
            } else {
                DomainError::Persistence(e.to_string())
            }
        })?;

        Ok(())
    }

    #[instrument(skip(self))]
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<Repository>, DomainError> {
        let row = sqlx::query(
            "SELECT id, owner_id, name, display_name, description, visibility::text, default_branch, created_at, mirror_source_url, mirror_synced_at, deleted_at, forked_from_id, allow_external_llm, llm_routes, ci_guard_mode, swarm_veto_blocks, protected_branches, protected_owner_can_push \
             FROM repositories WHERE id = $1 AND deleted_at IS NULL",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

        match row {
            Some(r) => Ok(Some(row_to_repository(r)?)),
            None => Ok(None),
        }
    }

    #[instrument(skip(self))]
    async fn find_by_owner_and_name(
        &self,
        owner_id: &Uuid,
        name: &str,
    ) -> Result<Option<Repository>, DomainError> {
        let row = sqlx::query(
            "SELECT id, owner_id, name, display_name, description, visibility::text, default_branch, created_at, mirror_source_url, mirror_synced_at, deleted_at, forked_from_id, allow_external_llm, llm_routes, ci_guard_mode, swarm_veto_blocks, protected_branches, protected_owner_can_push \
             FROM repositories WHERE owner_id = $1 AND name = $2 AND deleted_at IS NULL",
        )
        .bind(owner_id)
        .bind(name)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

        match row {
            Some(r) => Ok(Some(row_to_repository(r)?)),
            None => Ok(None),
        }
    }

    #[instrument(skip(self))]
    async fn list_by_owner(&self, owner_id: &Uuid) -> Result<Vec<Repository>, DomainError> {
        let rows = sqlx::query(
            "SELECT id, owner_id, name, display_name, description, visibility::text, default_branch, created_at, mirror_source_url, mirror_synced_at, deleted_at, forked_from_id, allow_external_llm, llm_routes, ci_guard_mode, swarm_veto_blocks, protected_branches, protected_owner_can_push \
             FROM repositories WHERE owner_id = $1 AND deleted_at IS NULL ORDER BY created_at DESC",
        )
        .bind(owner_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

        rows.into_iter().map(row_to_repository).collect()
    }

    #[instrument(skip(self))]
    async fn list_public(&self, limit: usize) -> Result<Vec<Repository>, DomainError> {
        let rows = sqlx::query(
            "SELECT id, owner_id, name, display_name, description, visibility::text, default_branch, created_at, mirror_source_url, mirror_synced_at, deleted_at, forked_from_id, allow_external_llm, llm_routes, ci_guard_mode, swarm_veto_blocks, protected_branches, protected_owner_can_push \
             FROM repositories WHERE visibility = 'public' AND deleted_at IS NULL ORDER BY created_at DESC LIMIT $1",
        )
        .bind(limit as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

        rows.into_iter().map(row_to_repository).collect()
    }

    #[instrument(skip(self))]
    async fn add_collaborator(
        &self,
        actor_id: &Uuid,
        repo_id: &Uuid,
        role: &str,
    ) -> Result<(), DomainError> {
        sqlx::query(
            r#"
            INSERT INTO collaborators (actor_id, repository_id, role)
            VALUES ($1, $2, $3::repo_role)
            ON CONFLICT (actor_id, repository_id) DO NOTHING
            "#,
        )
        .bind(actor_id)
        .bind(repo_id)
        .bind(role)
        .execute(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

        Ok(())
    }

    #[instrument(skip(self))]
    async fn is_collaborator(
        &self,
        actor_id: &Uuid,
        repo_id: &Uuid,
    ) -> Result<bool, DomainError> {
        let row = sqlx::query(
            "SELECT EXISTS(SELECT 1 FROM collaborators WHERE actor_id = $1 AND repository_id = $2) AS is_collab",
        )
        .bind(actor_id)
        .bind(repo_id)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

        Ok(row.try_get::<bool, _>("is_collab").unwrap_or(false))
    }

    #[instrument(skip(self))]
    async fn get_role(
        &self,
        actor_id: &Uuid,
        repo_id: &Uuid,
    ) -> Result<Option<String>, DomainError> {
        let row = sqlx::query(
            "SELECT role::text FROM collaborators WHERE actor_id = $1 AND repository_id = $2",
        )
        .bind(actor_id)
        .bind(repo_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

        Ok(row.and_then(|r| r.try_get::<String, _>("role").ok()))
    }

    #[instrument(skip(self))]
    async fn update_mirror_synced_at(&self, repo_id: &Uuid) -> Result<(), DomainError> {
        sqlx::query(
            "UPDATE repositories SET mirror_synced_at = NOW() WHERE id = $1",
        )
        .bind(repo_id)
        .execute(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

        Ok(())
    }

    // ── Phase 24 — Soft Delete (Corbeille) ─────────────────────────

    #[instrument(skip(self))]
    async fn soft_delete(&self, repo_id: &Uuid) -> Result<bool, DomainError> {
        let result = sqlx::query(
            "UPDATE repositories SET deleted_at = NOW() WHERE id = $1 AND deleted_at IS NULL",
        )
        .bind(repo_id)
        .execute(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

        Ok(result.rows_affected() > 0)
    }

    #[instrument(skip(self))]
    async fn restore(&self, repo_id: &Uuid) -> Result<bool, DomainError> {
        let result = sqlx::query(
            "UPDATE repositories SET deleted_at = NULL WHERE id = $1 AND deleted_at IS NOT NULL",
        )
        .bind(repo_id)
        .execute(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

        Ok(result.rows_affected() > 0)
    }

    #[instrument(skip(self))]
    async fn hard_delete(&self, repo_id: &Uuid) -> Result<bool, DomainError> {
        let result = sqlx::query(
            "DELETE FROM repositories WHERE id = $1",
        )
        .bind(repo_id)
        .execute(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

        Ok(result.rows_affected() > 0)
    }

    #[instrument(skip(self))]
    async fn list_deleted_by_owner(&self, owner_id: &Uuid) -> Result<Vec<Repository>, DomainError> {
        let rows = sqlx::query(
            "SELECT id, owner_id, name, display_name, description, visibility::text, default_branch, created_at, mirror_source_url, mirror_synced_at, deleted_at, forked_from_id, allow_external_llm, llm_routes, ci_guard_mode, swarm_veto_blocks, protected_branches, protected_owner_can_push \
             FROM repositories WHERE owner_id = $1 AND deleted_at IS NOT NULL ORDER BY deleted_at DESC",
        )
        .bind(owner_id)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

        rows.into_iter().map(row_to_repository).collect()
    }

    #[instrument(skip(self))]
    async fn list_expired_trash(&self, retention_secs: i64) -> Result<Vec<Repository>, DomainError> {
        let rows = sqlx::query(
            "SELECT id, owner_id, name, display_name, description, visibility::text, default_branch, created_at, mirror_source_url, mirror_synced_at, deleted_at, forked_from_id, allow_external_llm, llm_routes, ci_guard_mode, swarm_veto_blocks, protected_branches, protected_owner_can_push \
             FROM repositories WHERE deleted_at IS NOT NULL AND deleted_at < NOW() - ($1 || ' seconds')::INTERVAL",
        )
        .bind(retention_secs.to_string())
        .fetch_all(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

        rows.into_iter().map(row_to_repository).collect()
    }

    // ── Phase 37B — Fork Local (Le Dédoublement) ────────────────

    #[instrument(skip(self))]
    async fn count_forks(&self, repo_id: &Uuid) -> Result<u64, DomainError> {
        let row = sqlx::query(
            "SELECT COUNT(*) AS cnt FROM repositories WHERE forked_from_id = $1 AND deleted_at IS NULL",
        )
        .bind(repo_id)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

        let count: i64 = row
            .try_get("cnt")
            .map_err(|e| DomainError::Persistence(e.to_string()))?;
        Ok(count as u64)
    }

    #[instrument(skip(self))]
    async fn find_fork_by_owner(
        &self,
        owner_id: &Uuid,
        source_repo_id: &Uuid,
    ) -> Result<Option<Repository>, DomainError> {
        let row = sqlx::query(
            "SELECT id, owner_id, name, display_name, description, visibility::text, default_branch, created_at, mirror_source_url, mirror_synced_at, deleted_at, forked_from_id, allow_external_llm, llm_routes, ci_guard_mode, swarm_veto_blocks, protected_branches, protected_owner_can_push \
             FROM repositories WHERE owner_id = $1 AND forked_from_id = $2 AND deleted_at IS NULL",
        )
        .bind(owner_id)
        .bind(source_repo_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;

        match row {
            Some(r) => Ok(Some(row_to_repository(r)?)),
            None => Ok(None),
        }
    }

    #[instrument(skip(self))]
    async fn update_llm_policy(&self, repo_id: &Uuid, allow: bool) -> Result<bool, DomainError> {
        let res = sqlx::query(
            "UPDATE repositories SET allow_external_llm = $2 WHERE id = $1 AND deleted_at IS NULL",
        )
        .bind(repo_id)
        .bind(allow)
        .execute(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;
        Ok(res.rows_affected() > 0)
    }

    #[instrument(skip(self))]
    async fn update_llm_routes(
        &self,
        repo_id: &Uuid,
        routes: &RepoLlmRoutes,
    ) -> Result<bool, DomainError> {
        // `RepoLlmRoutes` omet les champs `None` → `{}` propre en base.
        let json = serde_json::to_value(routes)
            .map_err(|e| DomainError::Persistence(format!("serialize llm_routes: {e}")))?;
        let res = sqlx::query(
            "UPDATE repositories SET llm_routes = $2 WHERE id = $1 AND deleted_at IS NULL",
        )
        .bind(repo_id)
        .bind(json)
        .execute(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;
        Ok(res.rows_affected() > 0)
    }

    #[instrument(skip(self))]
    async fn update_merge_guards(
        &self,
        repo_id: &Uuid,
        rules: MergeGuardRules,
    ) -> Result<bool, DomainError> {
        let res = sqlx::query(
            "UPDATE repositories SET ci_guard_mode = $2, swarm_veto_blocks = $3 \
             WHERE id = $1 AND deleted_at IS NULL",
        )
        .bind(repo_id)
        .bind(rules.ci_mode.as_sql_str())
        .bind(rules.swarm_veto_blocks)
        .execute(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;
        Ok(res.rows_affected() > 0)
    }

    /// Phase D2 — branches protégées (motifs déjà normalisés par le domaine).
    #[instrument(skip(self))]
    async fn update_branch_protection(
        &self,
        repo_id: &Uuid,
        rules: &BranchProtectionRules,
    ) -> Result<bool, DomainError> {
        let res = sqlx::query(
            "UPDATE repositories SET protected_branches = $2, protected_owner_can_push = $3 \
             WHERE id = $1 AND deleted_at IS NULL",
        )
        .bind(repo_id)
        .bind(&rules.patterns)
        .bind(rules.owner_can_push)
        .execute(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;
        Ok(res.rows_affected() > 0)
    }

    /// Phase 42-pre V2 — bascule de visibilité (`public` ↔ `private`).
    #[instrument(skip(self))]
    async fn update_visibility(
        &self,
        repo_id: &Uuid,
        visibility: Visibility,
    ) -> Result<bool, DomainError> {
        let res = sqlx::query(
            "UPDATE repositories SET visibility = $2::visibility \
             WHERE id = $1 AND deleted_at IS NULL",
        )
        .bind(repo_id)
        .bind(visibility.as_sql_str())
        .execute(&self.pool)
        .await
        .map_err(|e| DomainError::Persistence(e.to_string()))?;
        Ok(res.rows_affected() > 0)
    }
}
