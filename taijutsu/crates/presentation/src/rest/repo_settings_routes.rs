//! Routes REST — Réglages du dépôt (Phase 42-pre-Fix) 🔒
//!
//! | Méthode | Route | Description |
//! |---|---|---|
//! | PATCH | `/api/v1/repos/:owner/:repo/settings` | Confidentialité IA + Merge Guards (owner) |
//!
//! Phase 43-D — Merge Guards 🛡️ : `require_ci_green`, `swarm_veto_blocks`.
//! Phase D1 — `ci_guard_mode` (`off` | `green_if_present` | `green_required`)
//! remplace `require_ci_green`, toujours accepté et renvoyé (déprécié) ;
//! `ci_guard_mode` est prioritaire si les deux sont envoyés.
//! Phase D2 — `protected_branches` (motifs `main`, `release/*`) et
//! `protected_owner_can_push` ; motifs normalisés et validés par le domaine.

use axum::extract::{Path, State};
use axum::Json;
use serde::Deserialize;

use application::use_cases::update_repo_settings::UpdateRepoSettingsUseCase;
use domain::entities::merge_guard::CiGuardMode;

use crate::errors::AppError;
use crate::rest::auth_middleware::AuthUser;
use crate::state::SharedState;

/// Corps PATCH /settings — tous les champs sont optionnels.
#[derive(Debug, Deserialize)]
pub struct UpdateRepoSettingsBody {
    /// Autorise l'envoi du code/logs à un fournisseur LLM externe.
    pub allow_external_llm: Option<bool>,
    /// Phase D1 — Mode de la protection CI (prioritaire sur `require_ci_green`).
    pub ci_guard_mode: Option<CiGuardMode>,
    /// Phase 43-D — **Déprécié** (Phase D1) : `true` = protection CI active.
    pub require_ci_green: Option<bool>,
    /// Phase 43-D — Le veto du Tribunal (`jutsu/swarm`) bloque le merge.
    pub swarm_veto_blocks: Option<bool>,
    /// Phase D2 — Motifs de branches protégées (remplace la liste entière).
    pub protected_branches: Option<Vec<String>>,
    /// Phase D2 — L'owner peut pousser directement (contournement tracé).
    pub protected_owner_can_push: Option<bool>,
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
    // Phase D1 — règle de priorité dans le domaine (`MergeGuardRules::apply_patch`).
    let mut guards = repository.merge_guards;
    if body.ci_guard_mode.is_some() || body.require_ci_green.is_some() || body.swarm_veto_blocks.is_some() {
        guards = guards.apply_patch(body.ci_guard_mode, body.require_ci_green, body.swarm_veto_blocks);
        uc.set_merge_guards(&actor, &repository.id, guards).await?;
    }

    // Phase D2 — Protection de branche (motifs normalisés/validés par le domaine).
    let mut protection = repository.branch_protection.clone();
    if body.protected_branches.is_some() || body.protected_owner_can_push.is_some() {
        let patterns = body.protected_branches.unwrap_or_else(|| protection.patterns.clone());
        let owner_can_push = body.protected_owner_can_push.unwrap_or(protection.owner_can_push);
        protection = uc.set_branch_protection(&actor, &repository.id, &patterns, owner_can_push).await?;
    }

    Ok(Json(serde_json::json!({
        "repository_id": repository.id,
        "allow_external_llm": allow_external_llm,
        "ci_guard_mode": guards.ci_mode,
        "require_ci_green": guards.require_ci_green(),
        "swarm_veto_blocks": guards.swarm_veto_blocks,
        "protected_branches": protection.patterns,
        "protected_owner_can_push": protection.owner_can_push,
    })))
}
