//! Routes REST — Réglages du dépôt & fournisseurs LLM (Phase 42-pre-Fix / V2) 🔒🧠
//!
//! | Méthode | Route | Description |
//! |---|---|---|
//! | PATCH | `/api/v1/repos/:owner/:repo/settings` | Confidentialité IA, Merge Guards, Protection de branches, Routage LLM (owner) |
//! | GET   | `/api/v1/llm/providers` | Identifiants logiques des fournisseurs LLM actifs + routes serveur par défaut |
//!
//! Phase 43-D — Merge Guards 🛡️ : `require_ci_green`, `swarm_veto_blocks`.
//! Phase D1 — `ci_guard_mode` (`off` | `green_if_present` | `green_required`)
//! remplace `require_ci_green`, toujours accepté et renvoyé (déprécié) ;
//! `ci_guard_mode` est prioritaire si les deux sont envoyés.
//! Phase D2 — `protected_branches` (motifs `main`, `release/*`) et
//! `protected_owner_can_push` ; motifs normalisés et validés par le domaine.
//! Phase 42-pre V2 — `llm_routes` (remplacement complet de l'objet JSONB ;
//! `#[serde(deny_unknown_fields)]` rejette les fautes de frappe en 422 ;
//! clés `null` nettoyées en base → `{}`).

use axum::extract::{Path, State};
use axum::Json;
use serde::{Deserialize, Serialize};

use application::use_cases::update_repo_settings::UpdateRepoSettingsUseCase;
use domain::entities::llm_routing::{
    LlmRoute, RepoLlmRoutes, RepoLlmRoutesInput, ServerDefaultRoutes,
};
use domain::entities::merge_guard::CiGuardMode;
use domain::entities::repository::Visibility;
use domain::errors::DomainError;

use crate::errors::AppError;
use crate::rest::auth_middleware::{AuthUser, MaybeAuth};
use crate::state::SharedState;

/// Corps PATCH /settings — tous les champs sont optionnels, mais tout champ
/// inconnu est rejeté en HTTP 422 (`deny_unknown_fields`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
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
    /// Phase 42-pre V2 — Surcharges de routage LLM (remplace l'objet entier ;
    /// `{}` réinitialise vers les routes globales du serveur).
    pub llm_routes: Option<RepoLlmRoutesInput>,
    /// Phase 42-pre V2 — Visibilité du dépôt (`public` ↔ `private`).
    pub visibility: Option<Visibility>,
}

/// Réponse de `GET /api/v1/llm/providers` (Phase 42-pre V2 — Option 2A).
///
/// Hygiène stricte : uniquement des identifiants logiques (`ollama`, `gemini`, …)
/// et les routes par défaut du serveur — aucune URL, clé API, nom de modèle ni
/// métadonnée d'infrastructure.
#[derive(Debug, Serialize)]
pub struct LlmProvidersResponse {
    pub providers: Vec<LlmRoute>,
    pub defaults: ServerDefaultRoutes,
}

/// GET /api/v1/llm/providers
///
/// 🔒 Authentifié (couche privée `require_auth_layer`).
pub(crate) async fn list_llm_providers_handler(
    _auth: AuthUser,
    State(state): State<SharedState>,
) -> Json<LlmProvidersResponse> {
    match state.llm_router.as_ref() {
        Some(router) => Json(LlmProvidersResponse {
            providers: router.available_providers(),
            defaults: router.default_routes(),
        }),
        None => Json(LlmProvidersResponse {
            providers: Vec::new(),
            defaults: ServerDefaultRoutes::default(),
        }),
    }
}

/// PATCH /api/v1/repos/:owner/:repo/settings
///
/// 🔒 Réservé au **owner** du dépôt (404 si dépôt privé non autorisé, 403 sinon).
pub(crate) async fn update_repo_settings_handler(
    auth: AuthUser,
    State(state): State<SharedState>,
    Path((owner, repo)): Path<(String, String)>,
    Json(body): Json<UpdateRepoSettingsBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    let repository = crate::rest::routes::resolve_repo_with_access_check(
        &state,
        &owner,
        &repo,
        &MaybeAuth(Some(auth.0.clone())),
    )
    .await?;
    let actor = auth.0.actor_id();
    let role = state.repo_repo.get_role(&actor, &repository.id).await?;
    if role.as_deref() != Some("owner") {
        return Err(DomainError::Forbidden(
            "Seul le propriétaire peut modifier les réglages du dépôt".to_string(),
        )
        .into());
    }

    let uc = UpdateRepoSettingsUseCase::new(state.repo_repo.clone());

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

    // Phase 42-pre V2 — Surcharges de routage LLM (remplace l'objet entier).
    let mut llm_routes = repository.llm_routes.clone();
    if let Some(routes_input) = body.llm_routes {
        let candidate: RepoLlmRoutes = routes_input.into();
        let available_remotes = state
            .llm_router
            .as_ref()
            .map(|r| r.available_remotes())
            .unwrap_or_default();
        llm_routes = uc
            .set_llm_routes(&actor, &repository.id, &candidate, &available_remotes)
            .await?;
    }

    // Phase 42-pre V2 — Visibilité du dépôt (`public` ↔ `private`).
    let mut visibility = repository.visibility;
    if let Some(next_visibility) = body.visibility {
        visibility = uc.set_visibility(&actor, &repository.id, next_visibility).await?;
    }

    Ok(Json(serde_json::json!({
        "repository_id": repository.id,
        "visibility": visibility,
        "allow_external_llm": allow_external_llm,
        "ci_guard_mode": guards.ci_mode,
        "require_ci_green": guards.require_ci_green(),
        "swarm_veto_blocks": guards.swarm_veto_blocks,
        "protected_branches": protection.patterns,
        "protected_owner_can_push": protection.owner_can_push,
        "llm_routes": llm_routes,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_settings_rejects_unknown_top_level_and_nested_route_fields() {
        // Champ inconnu au niveau racine → rejeté (HTTP 422 côté Axum)
        assert!(serde_json::from_str::<UpdateRepoSettingsBody>(r#"{"allow_llm": true}"#).is_err());

        // Faute de frappe dans `llm_routes` → rejeté (HTTP 422 côté Axum)
        assert!(serde_json::from_str::<UpdateRepoSettingsBody>(
            r#"{"llm_routes": {"sannin_agent": "gemini"}}"#
        )
        .is_err());

        // Payload valide avec clés `null` → accepté et nettoyé en `{}` / clés utiles
        let parsed: UpdateRepoSettingsBody = serde_json::from_str(
            r#"{"allow_external_llm": true, "llm_routes": {"default": "ollama", "sannin": null}}"#,
        )
        .unwrap();
        let clean: RepoLlmRoutes = parsed.llm_routes.unwrap().into();
        assert_eq!(serde_json::to_string(&clean).unwrap(), r#"{"default":"ollama"}"#);

        // Visibilité : `public` / `private` acceptés, valeur inconnue rejetée (422)
        let vis: UpdateRepoSettingsBody =
            serde_json::from_str(r#"{"visibility": "private"}"#).unwrap();
        assert_eq!(vis.visibility, Some(Visibility::Private));
        assert!(serde_json::from_str::<UpdateRepoSettingsBody>(r#"{"visibility": "internal"}"#).is_err());
    }

    #[test]
    fn providers_response_contains_only_logical_identifiers() {
        let res = LlmProvidersResponse {
            providers: vec![LlmRoute::Ollama, LlmRoute::Gemini],
            defaults: ServerDefaultRoutes {
                oracle: LlmRoute::Gemini,
                sensei: LlmRoute::Ollama,
                kage_bunshin: LlmRoute::Auto,
                sannin: LlmRoute::Gemini,
                ronin: LlmRoute::Gemini,
            },
        };
        let value = serde_json::to_value(&res).unwrap();
        let obj = value.as_object().unwrap();
        assert_eq!(obj.len(), 2, "uniquement `providers` et `defaults`");
        assert_eq!(obj["providers"], serde_json::json!(["ollama", "gemini"]));
        assert_eq!(obj["defaults"]["oracle"], serde_json::json!("gemini"));
        assert_eq!(obj["defaults"]["sensei"], serde_json::json!("ollama"));
    }
}
