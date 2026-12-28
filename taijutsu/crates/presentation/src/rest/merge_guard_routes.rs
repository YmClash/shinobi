//! Routes REST — Merge Guards (Phase 43-D) 🛡️
//!
//! | Méthode | Route | Auth | Description |
//! |---|---|---|---|
//! | GET | `/api/v1/repos/:owner/:repo/mrs/:number/merge-guard` | MaybeAuth | État des protections du merge |
//!
//! Même source de vérité que `MergeMrUseCase` (`EvaluateMergeGuardsUseCase`) :
//! le panneau Makimono affiche exactement ce que le merge appliquera.

use axum::extract::{Path, State};
use axum::Json;
use serde::Serialize;
use uuid::Uuid;

use domain::entities::merge_guard::MergeGuardReport;
use domain::errors::DomainError;

use crate::errors::AppError;
use crate::rest::auth_middleware::MaybeAuth;
use crate::state::SharedState;

#[derive(Debug, Serialize)]
pub struct MergeGuardResponse {
    #[serde(flatten)]
    pub report: MergeGuardReport,
    /// Le merge est-il actuellement bloqué ?
    pub blocked: bool,
    /// `true` si l'appelant est owner (peut « Merger quand même »).
    pub can_bypass: bool,
}

/// GET /api/v1/repos/:owner/:repo/mrs/:number/merge-guard
///
/// MR non ouverte → rapport vide (rien à protéger).
pub(crate) async fn get_merge_guard_handler(
    auth: MaybeAuth,
    State(state): State<SharedState>,
    Path((owner, repo, number)): Path<(String, String, i32)>,
) -> Result<Json<MergeGuardResponse>, AppError> {
    let repository =
        crate::rest::routes::resolve_repo_with_access_check(&state, &owner, &repo, &auth).await?;
    let mr = state
        .mr_repo
        .find_by_repo_and_number(&repository.id, number)
        .await?
        .ok_or_else(|| DomainError::NotFound { entity_type: "MergeRequest", id: Uuid::nil() })?;

    let report = if mr.is_open() {
        state.merge_guard.evaluate(repository.merge_guards, &mr).await?
    } else {
        MergeGuardReport { rules: repository.merge_guards, ..Default::default() }
    };

    let can_bypass = match &auth.0 {
        Some(claims) => state
            .repo_repo
            .get_role(&claims.actor_id(), &repository.id)
            .await?
            .as_deref()
            == Some("owner"),
        None => false,
    };

    Ok(Json(MergeGuardResponse { blocked: report.is_blocked(), report, can_bypass }))
}
