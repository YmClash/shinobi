//! Routes d'authentification — Register, Login, Logout, Me, Tokens (Phase 19A / P6).
//!
//! Routes publiques (register, login, logout idempotent) et protégées (me, tokens).
//! Phase P6 : register, login et github/callback posent le cookie `HttpOnly`
//! `shinobi_jwt` tout en conservant `token` dans le JSON (CLI/API).

use axum::extract::State;
use axum::http::header::{self, HeaderMap, HeaderValue};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use tracing::{info, warn};

use application::use_cases::register_actor::RegisterCommand;
use application::use_cases::login_actor::LoginCommand;
use application::use_cases::create_pat::CreatePatCommand;

use crate::errors::AppError;
use crate::rest::auth_middleware::{
    AuthUser, build_clear_cookie, build_session_cookie, csrf_forbidden_response,
    should_set_secure_cookie, verify_csrf_origin,
};
use crate::state::SharedState;

/// Construit les en-têtes `Set-Cookie` (`HttpOnly`) + `Cache-Control: no-store` (Phase P6).
fn session_cookie_headers(
    req_headers: &HeaderMap,
    state: &SharedState,
    token: &str,
) -> Result<HeaderMap, AppError> {
    let secure = should_set_secure_cookie(req_headers, state.cookie_secure);
    let cookie = build_session_cookie(token, state.jwt_duration_secs, secure);
    let cookie_val = HeaderValue::from_str(&cookie).map_err(|e| {
        AppError::from(domain::errors::DomainError::Internal(format!(
            "Invalid Set-Cookie header: {e}"
        )))
    })?;
    let mut headers = HeaderMap::new();
    headers.insert(header::SET_COOKIE, cookie_val);
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(headers)
}

// ── DTOs ──────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
pub struct RegisterRequest {
    pub handle: String,
    pub display_name: String,
    pub email: String,
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct CreatePatRequest {
    pub label: Option<String>,
}

// ── Handlers ──────────────────────────────────────────────────────────

/// POST /api/v1/auth/register — Inscription ouverte.
pub async fn register_handler(
    State(state): State<SharedState>,
    req_headers: HeaderMap,
    Json(body): Json<RegisterRequest>,
) -> Result<impl IntoResponse, AppError> {
    let result = state
        .register_actor
        .execute(RegisterCommand {
            handle: body.handle,
            display_name: body.display_name,
            email: body.email,
            password: body.password,
        })
        .await?;

    let resp_headers = session_cookie_headers(&req_headers, &state, &result.token)?;
    Ok((
        StatusCode::CREATED,
        resp_headers,
        Json(serde_json::json!({
            "token": result.token,
            "actor": {
                "id": result.actor.id,
                "handle": result.actor.handle,
                "display_name": result.actor.display_name,
                "actor_type": result.actor.actor_type.as_sql_str(),
                "email": result.actor.email,
                "avatar_url": result.actor.avatar_url,
                "created_at": result.actor.created_at,
            }
        })),
    ))
}

/// POST /api/v1/auth/login — Connexion.
pub async fn login_handler(
    State(state): State<SharedState>,
    req_headers: HeaderMap,
    Json(body): Json<LoginRequest>,
) -> Result<impl IntoResponse, AppError> {
    let result = state
        .login_actor
        .execute(LoginCommand {
            email: body.email,
            password: body.password,
        })
        .await?;

    let resp_headers = session_cookie_headers(&req_headers, &state, &result.token)?;
    Ok((
        resp_headers,
        Json(serde_json::json!({
            "token": result.token,
            "actor": {
                "id": result.actor.id,
                "handle": result.actor.handle,
                "display_name": result.actor.display_name,
                "actor_type": result.actor.actor_type.as_sql_str(),
                "email": result.actor.email,
                "avatar_url": result.actor.avatar_url,
                "created_at": result.actor.created_at,
            }
        })),
    ))
}

/// POST /api/v1/auth/logout — Déconnexion idempotente (Phase P6).
///
/// Efface le cookie `shinobi_jwt` (`Max-Age=0`, attributs strictement symétriques)
/// même si la session est expirée ou absente. Protégé CSRF contre le logout forcé
/// dès qu'aucun en-tête `Authorization` n'est présent.
pub async fn logout_handler(
    State(state): State<SharedState>,
    req_headers: HeaderMap,
) -> Result<Response, Response> {
    if !req_headers.contains_key(header::AUTHORIZATION) {
        if let Err(reason) = verify_csrf_origin(&req_headers, state.frontend_url.as_deref()) {
            warn!(reason = %reason, "🛡️ Phase P6: POST /auth/logout bloqué (CSRF)");
            return Err(csrf_forbidden_response(reason));
        }
    }

    let secure = should_set_secure_cookie(&req_headers, state.cookie_secure);
    let mut resp_headers = HeaderMap::new();
    let clear_cookie = HeaderValue::from_str(&build_clear_cookie(secure)).map_err(|e| {
        AppError::from(domain::errors::DomainError::Internal(format!(
            "Invalid clear Set-Cookie header: {e}"
        )))
        .into_response()
    })?;
    resp_headers.insert(header::SET_COOKIE, clear_cookie);
    resp_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

    info!(secure = secure, "🚪 Phase P6: déconnexion — cookie shinobi_jwt effacé");
    Ok((
        StatusCode::OK,
        resp_headers,
        Json(serde_json::json!({ "logged_out": true })),
    )
        .into_response())
}

/// GET /api/v1/auth/me — Profil de l'acteur authentifié.
pub async fn me_handler(
    State(state): State<SharedState>,
    auth: AuthUser,
) -> Result<impl IntoResponse, AppError> {
    let actor = state
        .actor_repo
        .find_by_id(&auth.0.actor_id())
        .await?
        .ok_or_else(|| domain::errors::DomainError::NotFound {
            entity_type: "Actor",
            id: auth.0.actor_id(),
        })?;

    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    resp_headers.insert(
        header::VARY,
        HeaderValue::from_static("Cookie, Authorization"),
    );

    Ok((
        resp_headers,
        Json(serde_json::json!({
            "id": actor.id,
            "handle": actor.handle,
            "display_name": actor.display_name,
            "actor_type": actor.actor_type.as_sql_str(),
            "email": actor.email,
            "avatar_url": actor.avatar_url,
            "bio": actor.bio,
            "github_id": actor.github_id,
            "created_at": actor.created_at,
        })),
    ))
}

/// POST /api/v1/auth/tokens — Créer un Personal Access Token.
pub async fn create_pat_handler(
    State(state): State<SharedState>,
    auth: AuthUser,
    Json(body): Json<CreatePatRequest>,
) -> Result<impl IntoResponse, AppError> {
    let result = state
        .create_pat
        .execute(CreatePatCommand {
            actor_id: auth.0.actor_id(),
            label: body.label,
        })
        .await?;

    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({
            "token": result.raw_token,
            "label": result.label,
            "warning": "Ce token ne sera plus affiché. Copiez-le maintenant !",
        })),
    ))
}

/// GET /api/v1/auth/tokens — Lister les PAT de l'acteur authentifié.
pub async fn list_pats_handler(
    State(state): State<SharedState>,
    auth: AuthUser,
) -> Result<impl IntoResponse, AppError> {
    let pats = state
        .create_pat
        .list(&auth.0.actor_id())
        .await?;

    Ok(Json(serde_json::json!({
        "tokens": pats,
        "count": pats.len(),
    })))
}

// ── GitHub OAuth (Phase 20) ──────────────────────────────────────────

/// GET /api/v1/auth/github — Génère l'URL d'autorisation GitHub.
pub async fn github_auth_url_handler(
    State(state): State<SharedState>,
) -> Result<impl IntoResponse, AppError> {
    let oauth = state.oauth_github.as_ref().ok_or_else(|| {
        AppError::from(domain::errors::DomainError::BusinessRule(
            "GitHub OAuth n'est pas configuré sur ce serveur".to_string(),
        ))
    })?;

    let redirect_uri = format!(
        "{}/auth/github/callback",
        state.frontend_url.as_deref().unwrap_or("http://localhost:3001")
    );

    let (url, _state_token) = oauth.generate_auth_url(&redirect_uri).await?;

    Ok(Json(serde_json::json!({
        "url": url,
    })))
}

/// POST /api/v1/auth/github/callback — Échange le code OAuth → JWT SHINOBI.
#[derive(Debug, Deserialize)]
pub struct GitHubCallbackRequest {
    pub code: String,
    pub state: String,
}

pub async fn github_callback_handler(
    State(state): State<SharedState>,
    req_headers: HeaderMap,
    Json(body): Json<GitHubCallbackRequest>,
) -> Result<impl IntoResponse, AppError> {
    let oauth = state.oauth_github.as_ref().ok_or_else(|| {
        AppError::from(domain::errors::DomainError::BusinessRule(
            "GitHub OAuth n'est pas configuré sur ce serveur".to_string(),
        ))
    })?;

    use application::use_cases::oauth_github::OAuthGitHubCommand;

    let result = oauth
        .execute(OAuthGitHubCommand {
            code: body.code,
            state: body.state,
        })
        .await?;

    let status = if result.is_new_account {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };

    let resp_headers = session_cookie_headers(&req_headers, &state, &result.token)?;
    Ok((
        status,
        resp_headers,
        Json(serde_json::json!({
            "token": result.token,
            "actor": {
                "id": result.actor.id,
                "handle": result.actor.handle,
                "display_name": result.actor.display_name,
                "actor_type": result.actor.actor_type.as_sql_str(),
                "email": result.actor.email,
                "avatar_url": result.actor.avatar_url,
                "created_at": result.actor.created_at,
            },
            "is_new_account": result.is_new_account,
        })),
    ))
}

// ── Phase 25 — Service Accounts (L'Acte de Naissance) ────────────────

#[derive(Debug, Deserialize)]
pub struct CreateServiceAccountRequest {
    pub handle: String,
    pub display_name: String,
    pub label: Option<String>,
}

/// POST /api/v1/auth/service-accounts — Créer un Service Account.
///
/// Retourne le bot créé et le PAT en clair (unique affichage).
pub async fn create_service_account_handler(
    State(state): State<SharedState>,
    auth: AuthUser,
    Json(body): Json<CreateServiceAccountRequest>,
) -> Result<impl IntoResponse, AppError> {
    use application::use_cases::create_service_account::CreateServiceAccountCommand;

    let result = state
        .create_service_account
        .execute(CreateServiceAccountCommand {
            parent_actor_id: auth.0.actor_id(),
            handle: body.handle,
            display_name: body.display_name,
            label: body.label,
        })
        .await?;

    Ok((
        StatusCode::CREATED,
        Json(serde_json::json!({
            "actor": {
                "id": result.actor.id,
                "handle": result.actor.handle,
                "display_name": result.actor.display_name,
                "actor_type": result.actor.actor_type.as_sql_str(),
                "parent_id": result.actor.parent_id,
                "created_at": result.actor.created_at,
            },
            "token": result.raw_token,
            "warning": "Ce token ne sera plus affiché. Copiez-le maintenant !",
        })),
    ))
}

/// GET /api/v1/auth/service-accounts — Lister mes Service Accounts.
pub async fn list_service_accounts_handler(
    State(state): State<SharedState>,
    auth: AuthUser,
) -> Result<impl IntoResponse, AppError> {
    let bots = state
        .create_service_account
        .list(&auth.0.actor_id())
        .await?;

    let bots_json: Vec<serde_json::Value> = bots
        .iter()
        .map(|bot| {
            serde_json::json!({
                "id": bot.id,
                "handle": bot.handle,
                "display_name": bot.display_name,
                "actor_type": bot.actor_type.as_sql_str(),
                "parent_id": bot.parent_id,
                "avatar_url": bot.avatar_url,
                "created_at": bot.created_at,
            })
        })
        .collect();

    Ok(Json(serde_json::json!({
        "service_accounts": bots_json,
        "count": bots.len(),
    })))
}

/// DELETE /api/v1/auth/service-accounts/{id} — Supprimer un Service Account.
pub async fn delete_service_account_handler(
    State(state): State<SharedState>,
    auth: AuthUser,
    axum::extract::Path(bot_id): axum::extract::Path<uuid::Uuid>,
) -> Result<impl IntoResponse, AppError> {
    let deleted = state
        .create_service_account
        .delete(&auth.0.actor_id(), &bot_id)
        .await?;

    if deleted {
        Ok(Json(serde_json::json!({
            "deleted": true,
            "id": bot_id,
        })))
    } else {
        Err(AppError::from(domain::errors::DomainError::NotFound {
            entity_type: "ServiceAccount",
            id: bot_id,
        }))
    }
}

