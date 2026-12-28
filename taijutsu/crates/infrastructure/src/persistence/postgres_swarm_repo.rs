//! Adaptateur PostgreSQL — SwarmRepository (Phase 43 — Tribunal Multi-Agents) 🐝
//!
//! Implémente le port `SwarmRepository` sur la table `swarm_runs`.
//!
//! ## Pattern
//! - **Claim CAS** : `INSERT … ON CONFLICT (mr_id, commit_sha) DO UPDATE … WHERE $force
//!   AND status terminal`. `xmax = 0` distingue une insertion d'une réinitialisation ;
//!   aucune ligne retournée ⇒ un run existe déjà (actif ou terminé non forcé).
//! - **Transitions gardées** : chaque `UPDATE` vérifie l'état source.
//! - `agent_results` sérialisé en JSONB via `serde_json`.

use std::time::Duration;

use async_trait::async_trait;
use sqlx::PgPool;
use uuid::Uuid;

use domain::entities::swarm::{
    AgentResult, ConsensusRule, FinalVerdict, SwarmRun, SwarmRunStatus, SwarmTrigger,
};
use domain::errors::DomainError;
use domain::ports::swarm_repository::{ClaimOutcome, SwarmRepository};

/// Colonnes lues par tous les SELECT / RETURNING.
///
/// Macro (et non `const`) : sqlx 0.9 exige des requêtes `&'static str`
/// (audit anti-injection) — `concat!` les assemble à la compilation.
macro_rules! columns {
    () => {
        "id, repository_id, mr_id, commit_sha, trigger_event, status, \
         consensus_rule, final_verdict, combined_score, agent_results, error, \
         started_at, completed_at, created_at, updated_at"
    };
}

/// Adaptateur PostgreSQL pour les runs du Swarm.
pub struct PostgresSwarmRepo {
    pool: PgPool,
}

impl PostgresSwarmRepo {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

fn persist_err(op: &str, e: impl std::fmt::Display) -> DomainError {
    DomainError::Persistence(format!("swarm_runs {op}: {e}"))
}

fn results_json(results: &[AgentResult]) -> Result<serde_json::Value, DomainError> {
    serde_json::to_value(results).map_err(|e| persist_err("serialize agent_results", e))
}

#[async_trait]
impl SwarmRepository for PostgresSwarmRepo {
    async fn claim(&self, run: &SwarmRun, force: bool) -> Result<ClaimOutcome, DomainError> {
        const SQL: &str = concat!(
            r#"
            INSERT INTO swarm_runs (
                id, repository_id, mr_id, commit_sha, trigger_event, status,
                consensus_rule, agent_results, created_at, updated_at
            ) VALUES ($1, $2, $3, $4, $5, 'queued', $6, '[]'::jsonb, NOW(), NOW())
            ON CONFLICT (mr_id, commit_sha) DO UPDATE SET
                status = 'queued',
                trigger_event = EXCLUDED.trigger_event,
                consensus_rule = EXCLUDED.consensus_rule,
                final_verdict = NULL,
                combined_score = NULL,
                agent_results = '[]'::jsonb,
                error = NULL,
                started_at = NULL,
                completed_at = NULL,
                updated_at = NOW()
            WHERE $7 AND swarm_runs.status IN ('completed', 'failed', 'skipped')
            RETURNING "#,
            columns!(),
            ", (xmax = 0) AS inserted"
        );

        let claimed = sqlx::query_as::<_, ClaimRow>(SQL)
            .bind(run.id)
            .bind(run.repository_id)
            .bind(run.mr_id)
            .bind(&run.commit_sha)
            .bind(run.trigger_event.as_str())
            .bind(run.consensus_rule.as_str())
            .bind(force)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| persist_err("claim", e))?;

        if let Some(row) = claimed {
            let reset = !row.inserted;
            return Ok(ClaimOutcome::Claimed { run: row.run.into_domain(), reset });
        }

        // Conflit non résolu : un run existe déjà sur ce commit.
        const RELOAD: &str = concat!(
            "SELECT ",
            columns!(),
            " FROM swarm_runs WHERE mr_id = $1 AND commit_sha = $2"
        );
        let existing = sqlx::query_as::<_, SwarmRunRow>(RELOAD)
            .bind(run.mr_id)
            .bind(&run.commit_sha)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| persist_err("claim reload", e))?
            .ok_or_else(|| persist_err("claim", "run disparu entre le conflit et la relecture"))?
            .into_domain();

        Ok(if existing.status.is_terminal() {
            ClaimOutcome::AlreadyDone(existing)
        } else {
            ClaimOutcome::AlreadyActive(existing)
        })
    }

    async fn mark_running(&self, id: &Uuid) -> Result<bool, DomainError> {
        let res = sqlx::query(
            "UPDATE swarm_runs SET status = 'running', started_at = NOW(), updated_at = NOW() \
             WHERE id = $1 AND status = 'queued'",
        )
        .bind(id)
        .execute(&self.pool)
        .await
        .map_err(|e| persist_err("mark_running", e))?;
        Ok(res.rows_affected() == 1)
    }

    async fn touch_running(&self, id: &Uuid) -> Result<bool, DomainError> {
        let res = sqlx::query(
            "UPDATE swarm_runs SET updated_at = NOW() WHERE id = $1 AND status = 'running'",
        )
        .bind(id)
        .execute(&self.pool)
        .await
        .map_err(|e| persist_err("touch_running", e))?;
        Ok(res.rows_affected() == 1)
    }

    async fn complete(
        &self,
        id: &Uuid,
        verdict: Option<FinalVerdict>,
        combined_score: Option<i16>,
        agent_results: &[AgentResult],
    ) -> Result<bool, DomainError> {
        let res = sqlx::query(
            r#"
            UPDATE swarm_runs SET
                status = 'completed', final_verdict = $2, combined_score = $3,
                agent_results = $4, error = NULL,
                completed_at = NOW(), updated_at = NOW()
            WHERE id = $1 AND status = 'running'
            "#,
        )
        .bind(id)
        .bind(verdict.map(|v| v.as_str()))
        .bind(combined_score.map(|s| s.clamp(0, 10)))
        .bind(results_json(agent_results)?)
        .execute(&self.pool)
        .await
        .map_err(|e| persist_err("complete", e))?;
        Ok(res.rows_affected() == 1)
    }

    async fn fail(
        &self,
        id: &Uuid,
        error: &str,
        agent_results: &[AgentResult],
    ) -> Result<bool, DomainError> {
        self.finish_with(id, "failed", error, agent_results).await
    }

    async fn skip(
        &self,
        id: &Uuid,
        reason: &str,
        agent_results: &[AgentResult],
    ) -> Result<bool, DomainError> {
        self.finish_with(id, "skipped", reason, agent_results).await
    }

    async fn find_by_id(&self, id: &Uuid) -> Result<Option<SwarmRun>, DomainError> {
        const SQL: &str = concat!("SELECT ", columns!(), " FROM swarm_runs WHERE id = $1");
        let row = sqlx::query_as::<_, SwarmRunRow>(SQL)
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| persist_err("find_by_id", e))?;
        Ok(row.map(SwarmRunRow::into_domain))
    }

    async fn latest_for_mr(&self, mr_id: &Uuid) -> Result<Option<SwarmRun>, DomainError> {
        Ok(self.list_for_mr(mr_id, 1).await?.into_iter().next())
    }

    async fn list_for_mr(&self, mr_id: &Uuid, limit: i64) -> Result<Vec<SwarmRun>, DomainError> {
        const SQL: &str = concat!(
            "SELECT ",
            columns!(),
            " FROM swarm_runs WHERE mr_id = $1 \
             ORDER BY created_at DESC, updated_at DESC LIMIT $2"
        );
        let rows = sqlx::query_as::<_, SwarmRunRow>(SQL)
            .bind(mr_id)
            .bind(limit.clamp(1, 100))
            .fetch_all(&self.pool)
            .await
            .map_err(|e| persist_err("list_for_mr", e))?;
        Ok(rows.into_iter().map(SwarmRunRow::into_domain).collect())
    }

    async fn expire_stale(&self, older_than: Duration) -> Result<Vec<SwarmRun>, DomainError> {
        const SQL: &str = concat!(
            r#"
            UPDATE swarm_runs SET
                status = 'failed',
                error = $2,
                completed_at = NOW(), updated_at = NOW()
            WHERE status IN ('queued', 'running')
              AND updated_at < NOW() - make_interval(secs => $1)
            RETURNING "#,
            columns!()
        );
        let secs = older_than.as_secs();
        let rows = sqlx::query_as::<_, SwarmRunRow>(SQL)
            .bind(secs as f64)
            .bind(format!(
                "watchdog : délibération expirée (aucune activité depuis {secs} s)"
            ))
            .fetch_all(&self.pool)
            .await
            .map_err(|e| persist_err("expire_stale", e))?;
        Ok(rows.into_iter().map(SwarmRunRow::into_domain).collect())
    }
}

impl PostgresSwarmRepo {
    /// `queued|running → failed|skipped`.
    async fn finish_with(
        &self,
        id: &Uuid,
        status: &str,
        error: &str,
        agent_results: &[AgentResult],
    ) -> Result<bool, DomainError> {
        let res = sqlx::query(
            r#"
            UPDATE swarm_runs SET
                status = $2, error = $3, agent_results = $4,
                completed_at = NOW(), updated_at = NOW()
            WHERE id = $1 AND status IN ('queued', 'running')
            "#,
        )
        .bind(id)
        .bind(status)
        .bind(error)
        .bind(results_json(agent_results)?)
        .execute(&self.pool)
        .await
        .map_err(|e| persist_err(status, e))?;
        Ok(res.rows_affected() == 1)
    }
}

// ── Row Mapper ────────────────────────────────────────────────────────

#[derive(sqlx::FromRow)]
struct SwarmRunRow {
    id: Uuid,
    repository_id: Uuid,
    mr_id: Uuid,
    commit_sha: String,
    trigger_event: String,
    status: String,
    consensus_rule: String,
    final_verdict: Option<String>,
    combined_score: Option<i16>,
    agent_results: serde_json::Value,
    error: Option<String>,
    started_at: Option<chrono::DateTime<chrono::Utc>>,
    completed_at: Option<chrono::DateTime<chrono::Utc>>,
    created_at: chrono::DateTime<chrono::Utc>,
    updated_at: chrono::DateTime<chrono::Utc>,
}

#[derive(sqlx::FromRow)]
struct ClaimRow {
    #[sqlx(flatten)]
    run: SwarmRunRow,
    inserted: bool,
}

impl SwarmRunRow {
    fn into_domain(self) -> SwarmRun {
        let agent_results = serde_json::from_value::<Vec<AgentResult>>(self.agent_results)
            .unwrap_or_else(|e| {
                tracing::warn!(run_id = %self.id, error = %e, "🐝 agent_results illisible — ignoré");
                Vec::new()
            });
        SwarmRun {
            id: self.id,
            repository_id: self.repository_id,
            mr_id: self.mr_id,
            commit_sha: self.commit_sha,
            trigger_event: SwarmTrigger::from_sql(&self.trigger_event)
                .unwrap_or(SwarmTrigger::Manual),
            status: SwarmRunStatus::from_sql(&self.status).unwrap_or(SwarmRunStatus::Failed),
            consensus_rule: ConsensusRule::from_sql(&self.consensus_rule)
                .unwrap_or(ConsensusRule::Strict),
            final_verdict: self.final_verdict.as_deref().and_then(FinalVerdict::from_sql),
            combined_score: self.combined_score,
            agent_results,
            error: self.error,
            started_at: self.started_at,
            completed_at: self.completed_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }
}
