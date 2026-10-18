//! Routes REST — Réglages du dépôt (Phase 42-pre-Fix) 🔒
//!
//! | Méthode | Route | Description |
//! |---|---|---|
//! | PATCH | `/api/v1/repos/:owner/:repo/settings` | Confidentialité IA + Merge Guards (owner) |
//!
//! Phase 43-D — Merge Guards 🛡️ : `require_ci_green`, `swarm_veto_blocks`.

use axum::extract::{Path, State};
use axum::Json;
use serde::Deserialize;

use application::use_cases::update_repo_settings::UpdateRepoSettingsUseCase;
use domain::entities::merge_guard::MergeGuardRules;

use crate::errors::AppError;
use crate::rest::auth_middleware::AuthUser;
use crate::state::SharedState;

/// Corps PATCH /settings — tous les champs sont optionnels.
#[derive(Debug, Deserialize)]
pub struct UpdateRepoSettingsBody {
    /// Autorise l'envoi du code/logs à un fournisseur LLM externe.
    pub allow_external_llm: Option<bool>,
    /// Phase 43-D — La CI doit être verte pour merger.
    pub require_ci_green: Option<bool>,
    /// Phase 43-D — Le veto du Tribunal (`jutsu/swarm`) bloque le merge.
    pub swarm_veto_blocks: Option<bool>,
}

/// PATCH /api/v1/repos/:owner/:repo/settings
///
/// 🔒 Réservé au **owner** du dépôt (403 sinon).
pub(crate) async fn update_repo_settings_handler(
    auth: AuthUser,
    State(state): State<SharedState>,
    Path((owner, repo)): Path<(String, String)>,
    Json(body): Json<UpdateRepoSettingsBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    let repository = state.resolve_repo.execute(&owner, &repo).await?;
    let uc = UpdateRepoSettingsUseCase::new(state.repo_repo.clone());
    let actor = auth.0.actor_id();

    let mut allow_external_llm = repository.allow_external_llm;
    if let Some(allow) = body.allow_external_llm {
        uc.set_allow_external_llm(&actor, &repository.id, allow).await?;
        allow_external_llm = allow;
    }

    // Phase 43-D — mise à jour partielle : les champs absents sont conservés.
    let mut guards = repository.merge_guards;
    if body.require_ci_green.is_some() || body.swarm_veto_blocks.is_some() {
        guards = MergeGuardRules {
            require_ci_green: body.require_ci_green.unwrap_or(guards.require_ci_green),
            swarm_veto_blocks: body.swarm_veto_blocks.unwrap_or(guards.swarm_veto_blocks),
        };
        uc.set_merge_guards(&actor, &repository.id, guards).await?;
    }

    Ok(Json(serde_json::json!({
        "repository_id": repository.id,
        "allow_external_llm": allow_external_llm,
        "require_ci_green": guards.require_ci_green,
        "swarm_veto_blocks": guards.swarm_veto_blocks,
    })))
}
