//! Routes REST — Swarm : Tribunal de Revue Multi-Agents (Phase 43) 🐝⚖️
//!
//! ## Endpoints
//! | Méthode | Route | Auth | Description |
//! |---|---|---|---|
//! | POST | `/api/v1/repos/:owner/:repo/mrs/:number/swarm` | collaborateur | « 🐝 Invoquer le Swarm » (relance forcée) → 202 |
//! | GET  | `/api/v1/repos/:owner/:repo/mrs/:number/swarm` | MaybeAuth | Dernier run (ou `null`) |
//! | GET  | `/api/v1/repos/:owner/:repo/mrs/:number/swarm/runs?limit=` | MaybeAuth | Historique des délibérations |
//!
//! Le verdict est publié dans le commit status `jutsu/swarm` et le bandeau
//! Makimono. Il est **non bloquant par défaut** (Q1) ; depuis la Phase 43-D,
//! l'owner peut activer `swarm_veto_blocks` (Merge Guards 🛡️) pour que
//! `MergeMrUseCase` refuse le merge sur veto (`failure`) ou revue en cours
//! (`pending`) — une erreur LLM (`error`) ne bloque jamais.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use domain::entities::merge_request::MergeRequest;
use domain::entities::swarm::{AgentResult, SwarmRequest, SwarmRun, SwarmTrigger};
use domain::errors::DomainError;

use crate::errors::AppError;
use crate::rest::auth_middleware::{AuthUser, MaybeAuth};
use crate::state::SharedState;

/// Historique : 10 runs par défaut, 50 max.
const DEFAULT_RUNS_LIMIT: i64 = 10;
const MAX_RUNS_LIMIT: i64 = 50;

// -- Response Types -------------------------------------------------------

/// Run du Tribunal sérialisé pour Makimono.
#[derive(Debug, Serialize)]
pub struct SwarmRunResponse {
    pub id: Uuid,
    pub mr_id: Uuid,
    pub commit_sha: String,
    pub trigger_event: &'static str,
    pub status: &'static str,
    pub consensus_rule: &'static str,
    pub final_verdict: Option<&'static str>,
    pub final_verdict_label: Option<&'static str>,
    pub combined_score: Option<i16>,
    pub agent_results: Vec<AgentResult>,
    pub error: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl SwarmRunResponse {
    pub fn from_run(r: &SwarmRun) -> Self {
        Self {
            id: r.id,
            mr_id: r.mr_id,
            commit_sha: r.commit_sha.clone(),
            trigger_event: r.trigger_event.as_str(),
            status: r.status.as_str(),
            consensus_rule: r.consensus_rule.as_str(),
            final_verdict: r.final_verdict.map(|v| v.as_str()),
            final_verdict_label: r.final_verdict.map(|v| v.label()),
            combined_score: r.combined_score,
            agent_results: r.agent_results.clone(),
            error: r.error.clone(),
            started_at: r.started_at.map(|t| t.to_rfc3339()),
            completed_at: r.completed_at.map(|t| t.to_rfc3339()),
            created_at: r.created_at.to_rfc3339(),
            updated_at: r.updated_at.to_rfc3339(),
        }
    }
}

#[derive(Debug, Serialize)]
pub struct SwarmStatusResponse {
    /// `false` → bouton « Invoquer » désactivé côté UI.
    pub enabled: bool,
    /// `true` si l'appelant peut cliquer « 🐝 Invoquer » (owner ou
    /// collaborateur, Swarm actif). Anti Denial-of-Wallet : un contributeur
    /// externe ne déclenche jamais d'appels LLM manuellement.
    pub can_invoke: bool,
    pub run: Option<SwarmRunResponse>,
}

#[derive(Debug, Deserialize)]
pub struct RunsQuery {
    pub limit: Option<i64>,
}

// -- Helpers --------------------------------------------------------------

/// RBAC de l'invocation manuelle : propriétaire ou collaborateur.
async fn can_invoke(
    state: &SharedState,
    actor_id: &Uuid,
    repository: &domain::entities::repository::Repository,
) -> Result<bool, DomainError> {
    Ok(repository.owner_id == *actor_id
        || state.repo_repo.is_collaborator(actor_id, &repository.id).await?)
}

async fn find_mr(
    state: &SharedState,
    owner: &str,
    repo: &str,
    number: i32,
    auth: &MaybeAuth,
) -> Result<(domain::entities::repository::Repository, MergeRequest), AppError> {
    // Phase 42-pre V2 (3A) — garde de visibilité dépôt privé (404 si non autorisé).
    let repository =
        crate::rest::routes::resolve_repo_with_access_check(state, owner, repo, auth).await?;
    let mr = state
        .mr_repo
        .find_by_repo_and_number(&repository.id, number)
        .await?
        .ok_or_else(|| DomainError::NotFound { entity_type: "MergeRequest", id: Uuid::nil() })?;
    Ok((repository, mr))
}

// -- Handlers -------------------------------------------------------------

/// POST /api/v1/repos/:owner/:repo/mrs/:number/swarm
///
/// Relance manuelle (Q3) : sur le même commit, le run est réinitialisé et
/// ses reviews purgées ; sur un nouveau commit, l'historique est conservé.
pub(crate) async fn invoke_swarm_handler(
    auth: AuthUser,
    State(state): State<SharedState>,
    Path((owner, repo, number)): Path<(String, String, i32)>,
) -> Result<(StatusCode, Json<serde_json::Value>), AppError> {
    let publisher = match (&state.event_publisher, state.swarm_enabled) {
        (Some(p), true) => p.clone(),
        _ => {
            return Ok((
                StatusCode::SERVICE_UNAVAILABLE,
                Json(serde_json::json!({
                    "error": "Swarm indisponible (SWARM_ENABLED=false, aucun juge routé ou Kafka absent)",
                })),
            ));
        }
    };

    let repository = crate::rest::routes::resolve_repo_with_access_check(
        &state,
        &owner,
        &repo,
        &MaybeAuth(Some(auth.0.clone())),
    )
    .await?;
    let actor_id = auth.0.actor_id();
    if !can_invoke(&state, &actor_id, &repository).await? {
        return Err(DomainError::Forbidden(
            "Seuls les collaborateurs peuvent invoquer le Swarm".to_string(),
        )
        .into());
    }

    let mr = state
        .mr_repo
        .find_by_repo_and_number(&repository.id, number)
        .await?
        .ok_or_else(|| DomainError::NotFound { entity_type: "MergeRequest", id: Uuid::nil() })?;
    if !mr.is_open() {
        return Err(DomainError::Conflict(format!(
            "La MR #{number} n'est pas ouverte — le Tribunal ne siège que sur les MR ouvertes"
        ))
        .into());
    }

    let request = SwarmRequest::for_mr(repository.id, mr.id, SwarmTrigger::Manual);
    publisher.publish_swarm_requested(&request).await?;

    tracing::info!(
        actor_id = %actor_id,
        mr_id = %mr.id,
        mr_number = number,
        "🐝 Swarm invoqué manuellement"
    );

    Ok((
        StatusCode::ACCEPTED,
        Json(serde_json::json!({
            "status": "queued",
            "mr_id": mr.id,
            "message": "🐝 Le Tribunal est convoqué.",
        })),
    ))
}

/// GET /api/v1/repos/:owner/:repo/mrs/:number/swarm
pub(crate) async fn get_swarm_handler(
    auth: MaybeAuth,
    State(state): State<SharedState>,
    Path((owner, repo, number)): Path<(String, String, i32)>,
) -> Result<Json<SwarmStatusResponse>, AppError> {
    let (repository, mr) = find_mr(&state, &owner, &repo, number, &auth).await?;
    let run = state.swarm_repo.latest_for_mr(&mr.id).await?;
    let can_invoke = match &auth.0 {
        Some(claims) if state.swarm_enabled && mr.is_open() => {
            can_invoke(&state, &claims.actor_id(), &repository).await?
        }
        _ => false,
    };
    Ok(Json(SwarmStatusResponse {
        enabled: state.swarm_enabled,
        can_invoke,
        run: run.as_ref().map(SwarmRunResponse::from_run),
    }))
}

/// GET /api/v1/repos/:owner/:repo/mrs/:number/swarm/runs?limit=
pub(crate) async fn list_swarm_runs_handler(
    auth: MaybeAuth,
    State(state): State<SharedState>,
    Path((owner, repo, number)): Path<(String, String, i32)>,
    Query(q): Query<RunsQuery>,
) -> Result<Json<Vec<SwarmRunResponse>>, AppError> {
    let (_, mr) = find_mr(&state, &owner, &repo, number, &auth).await?;
    let limit = q.limit.unwrap_or(DEFAULT_RUNS_LIMIT).clamp(1, MAX_RUNS_LIMIT);
    let runs = state.swarm_repo.list_for_mr(&mr.id, limit).await?;
    Ok(Json(runs.iter().map(SwarmRunResponse::from_run).collect()))
}
