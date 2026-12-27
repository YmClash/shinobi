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

use std::collections::{HashMap, HashSet};

use axum::extract::{Path, Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use application::use_cases::update_repo_settings::UpdateRepoSettingsUseCase;
use domain::entities::actor::ActorType;
use domain::entities::llm_routing::{
    LlmRoute, RepoLlmRoutes, RepoLlmRoutesInput, ServerDefaultRoutes,
};
use domain::entities::merge_guard::CiGuardMode;
use domain::entities::repository::{Repository, Visibility};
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

// ── Session 8 Ch3 — Journal d'audit par dépôt (owner-only strict) 📒 ──

const DEFAULT_AUDIT_LIMIT: usize = 25;
const MAX_AUDIT_LIMIT: usize = 100;

/// Paramètres de pagination / filtrage de `GET /api/v1/repos/:owner/:repo/audit-events`.
#[derive(Debug, Default, Deserialize)]
pub struct AuditEventsQuery {
    pub limit: Option<usize>,
    pub offset: Option<usize>,
    pub event_type: Option<String>,
}

/// Normalise la pagination et traite `event_type=""` (ou blancs) comme `None` (Garde-fou #4).
fn normalize_audit_query(q: &AuditEventsQuery) -> (usize, usize, Option<String>) {
    let limit = q
        .limit
        .unwrap_or(DEFAULT_AUDIT_LIMIT)
        .clamp(1, MAX_AUDIT_LIMIT);
    let offset = q.offset.unwrap_or(0);
    let event_type = q
        .event_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    (limit, offset, event_type)
}

/// Garde owner-only strict (Garde-fou #4) :
/// - interdit explicitement aux Service Accounts (`ActorType::AiAgent`), même rattachés à l'owner ;
/// - autorise uniquement l'owner humain du dépôt (`actor_id == repository.owner_id` ou rôle `owner`).
fn ensure_human_repo_owner(
    actor_id: &Uuid,
    actor_type: ActorType,
    repository: &Repository,
    direct_role: Option<&str>,
) -> Result<(), DomainError> {
    if actor_type == ActorType::AiAgent {
        return Err(DomainError::Forbidden(
            "Le journal d'audit est réservé au propriétaire humain du dépôt (interdit aux agents IA)".to_string(),
        ));
    }
    if *actor_id == repository.owner_id || direct_role == Some("owner") {
        Ok(())
    } else {
        Err(DomainError::Forbidden(
            "Seul le propriétaire peut consulter le journal d'audit du dépôt".to_string(),
        ))
    }
}

/// Entrée sérialisée de `GET /api/v1/repos/:owner/:repo/audit-events`.
#[derive(Debug, Serialize)]
pub struct RepoAuditEventJson {
    pub id: Uuid,
    pub actor_id: Uuid,
    pub actor_handle: String,
    pub event_type: String,
    pub payload: serde_json::Value,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

/// Réponse paginée de `GET /api/v1/repos/:owner/:repo/audit-events`.
#[derive(Debug, Serialize)]
pub struct RepoAuditEventsResponse {
    pub repository_id: Uuid,
    pub items: Vec<RepoAuditEventJson>,
    pub total: i64,
    pub limit: usize,
    pub offset: usize,
}

/// GET /api/v1/repos/:owner/:repo/audit-events
///
/// 🔒 Réservé au **propriétaire humain** du dépôt (`404` si dépôt privé non autorisé,
/// `403` pour tout non-owner, collaborateur ou Service Account IA).
pub(crate) async fn list_repo_audit_events_handler(
    auth: AuthUser,
    State(state): State<SharedState>,
    Path((owner, repo)): Path<(String, String)>,
    Query(query): Query<AuditEventsQuery>,
) -> Result<Json<RepoAuditEventsResponse>, AppError> {
    let repository = crate::rest::routes::resolve_repo_with_access_check(
        &state,
        &owner,
        &repo,
        &MaybeAuth(Some(auth.0.clone())),
    )
    .await?;

    let actor_id = auth.0.actor_id();
    let direct_role = state.repo_repo.get_role(&actor_id, &repository.id).await?;
    ensure_human_repo_owner(&actor_id, auth.0.actor_type, &repository, direct_role.as_deref())?;

    let (limit, offset, event_type) = normalize_audit_query(&query);
    let (events, total) = state
        .repo_audit_repo
        .list_by_repo(&repository.id, event_type.as_deref(), limit, offset)
        .await?;

    // Résolution dédupliquée des handles (zéro N+1)
    let distinct_actors: HashSet<Uuid> = events.iter().map(|e| e.actor_id).collect();
    let mut handles: HashMap<Uuid, String> = HashMap::with_capacity(distinct_actors.len());
    for aid in distinct_actors {
        if let Ok(Some(actor)) = state.actor_repo.find_by_id(&aid).await {
            handles.insert(aid, actor.handle);
        }
    }

    let items = events
        .into_iter()
        .map(|e| {
            let actor_handle = handles
                .get(&e.actor_id)
                .cloned()
                .unwrap_or_else(|| e.actor_id.to_string()[..8].to_string());
            RepoAuditEventJson {
                id: e.id,
                actor_id: e.actor_id,
                actor_handle,
                event_type: e.event_type,
                payload: e.payload,
                created_at: e.created_at,
            }
        })
        .collect();

    Ok(Json(RepoAuditEventsResponse {
        repository_id: repository.id,
        items,
        total,
        limit,
        offset,
    }))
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

    #[test]
    fn normalize_audit_query_clamps_limit_and_treats_blank_event_type_as_none() {
        assert_eq!(normalize_audit_query(&AuditEventsQuery::default()), (25, 0, None));
        assert_eq!(
            normalize_audit_query(&AuditEventsQuery {
                limit: Some(0),
                offset: Some(10),
                event_type: Some("   ".into()),
            }),
            (1, 10, None)
        );
        assert_eq!(
            normalize_audit_query(&AuditEventsQuery {
                limit: Some(500),
                offset: None,
                event_type: Some(" branch_protection_bypass ".into()),
            }),
            (100, 0, Some("branch_protection_bypass".into()))
        );
        assert_eq!(
            normalize_audit_query(&AuditEventsQuery {
                limit: Some(15),
                offset: Some(0),
                event_type: Some(String::new()),
            }),
            (15, 0, None)
        );
    }

    #[test]
    fn ensure_human_repo_owner_blocks_service_accounts_collaborators_and_strangers() {
        let owner_id = Uuid::new_v4();
        let bot_id = Uuid::new_v4();
        let collab_id = Uuid::new_v4();
        let stranger_id = Uuid::new_v4();
        let repo = Repository::new(owner_id, "kunai-calc", "Kunai Calc");

        // Owner humain → autorisé
        assert!(ensure_human_repo_owner(&owner_id, ActorType::Human, &repo, Some("owner")).is_ok());
        assert!(ensure_human_repo_owner(&owner_id, ActorType::Human, &repo, None).is_ok());

        // Service Account IA → toujours interdit (même si owner_id ou rôle owner en théorie)
        assert!(matches!(
            ensure_human_repo_owner(&bot_id, ActorType::AiAgent, &repo, Some("owner")),
            Err(DomainError::Forbidden(_))
        ));
        assert!(matches!(
            ensure_human_repo_owner(&owner_id, ActorType::AiAgent, &repo, Some("owner")),
            Err(DomainError::Forbidden(_))
        ));

        // Collaborateur maintainer/contributor/viewer et tiers → 403
        for role in [Some("maintainer"), Some("contributor"), Some("viewer"), None] {
            assert!(matches!(
                ensure_human_repo_owner(&collab_id, ActorType::Human, &repo, role),
                Err(DomainError::Forbidden(_))
            ));
        }
        assert!(matches!(
            ensure_human_repo_owner(&stranger_id, ActorType::Human, &repo, None),
            Err(DomainError::Forbidden(_))
        ));
    }
}
