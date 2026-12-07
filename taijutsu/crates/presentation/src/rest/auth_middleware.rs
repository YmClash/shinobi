//! Middleware Auth — Extracteurs Axum pour l'authentification (Phase 19A / D9).
//!
//! Deux extracteurs + un middleware layer :
//! - `AuthUser` : **obligatoire** — rejette 401 si absent ou invalide
//! - `MaybeAuth` : **optionnel** — retourne `None` si absent (repos publics)
//! - `require_auth_layer` : **middleware global** — rejette 401 en amont (Bouclier Global)
//!
//! ## Formats d'en-tête `Authorization` acceptés (Phase D9)
//! - `Bearer <JWT>` : session utilisateur
//! - `Bearer shb_…` : Personal Access Token (humain ou Service Account)
//! - `Basic base64(user:shb_…)` : Personal Access Token (ANBU CLI / CI rétro-compatible)

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use base64::Engine as _;

use domain::entities::session::{is_pat_token, AuthClaims};
use domain::ports::actor_repository::ActorRepository;
use domain::ports::auth_service::AuthService;

// ── Résolution commune Authorization (Phase D9) ──────────────────────

/// Authentifie un PAT brut par lookup SHA-256 et génère des claims éphémères.
async fn authenticate_pat_token(
    auth_service: &dyn AuthService,
    actor_repo: &dyn ActorRepository,
    pat: &str,
) -> Result<AuthClaims, String> {
    let pat_hash = auth_service.hash_pat_for_lookup(pat);
    let actor = actor_repo
        .find_actor_by_credential_hash(&pat_hash, "api_key")
        .await
        .map_err(|e| format!("Auth lookup error: {e}"))?
        .ok_or_else(|| "Invalid Personal Access Token".to_string())?;

    Ok(AuthClaims::new(
        actor.id,
        actor.handle,
        actor.actor_type,
        3600, // 1 hour ephemeral validity
    ))
}

/// Parse et valide un en-tête `Authorization` (`Bearer <JWT>`, `Bearer shb_…` ou `Basic`).
pub(crate) async fn authenticate_authorization_header(
    header: &str,
    auth_service: &dyn AuthService,
    actor_repo: &dyn ActorRepository,
) -> Result<AuthClaims, String> {
    // 1. Bearer : PAT `shb_…` (Phase D9) ou JWT
    if let Some(token) = header
        .strip_prefix("Bearer ")
        .or_else(|| header.strip_prefix("bearer "))
    {
        if is_pat_token(token) {
            return authenticate_pat_token(auth_service, actor_repo, token).await;
        }
        return auth_service.verify_jwt(token).map_err(|e| e.to_string());
    }

    // 2. Basic Auth (PAT) — Phase 28B / 39 (ANBU CLI, CI/CD)
    if let Some(encoded) = header
        .strip_prefix("Basic ")
        .or_else(|| header.strip_prefix("basic "))
    {
        let decoded = String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map_err(|_| "Invalid Basic Auth encoding".to_string())?,
        )
        .map_err(|_| "Invalid Basic Auth UTF-8".to_string())?;

        let (_username, pat) = decoded
            .split_once(':')
            .ok_or_else(|| "Invalid Basic Auth format".to_string())?;

        return authenticate_pat_token(auth_service, actor_repo, pat).await;
    }

    Err("Invalid Authorization format (expected Bearer or Basic)".to_string())
}

// ── AuthUser (obligatoire) ───────────────────────────────────────────

/// Extracteur d'authentification obligatoire.
///
/// Extrait le JWT du header `Authorization: Bearer <token>`,
/// le vérifie et retourne les claims décodés.
///
/// Rejette avec 401 si :
/// - Le header est absent
/// - Le format n'est pas `Bearer <token>`
/// - Le JWT est invalide ou expiré
#[derive(Debug, Clone)]
pub struct AuthUser(pub AuthClaims);

/// Erreur d'authentification — 401 Unauthorized.
pub struct AuthError(String);

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        let body = serde_json::json!({
            "error": {
                "code": 401,
                "message": self.0,
            }
        });
        (StatusCode::UNAUTHORIZED, Json(body)).into_response()
    }
}

impl FromRequestParts<crate::state::SharedState> for AuthUser {
    type Rejection = AuthError;

    fn from_request_parts(
        parts: &mut Parts,
        state: &crate::state::SharedState,
    ) -> impl std::future::Future<Output = Result<Self, Self::Rejection>> + Send {
        // Réutilise les claims déjà validés par `require_auth_layer` (évite un 2e lookup PAT/JWT)
        let cached = parts.extensions.get::<AuthClaims>().cloned();
        let auth_service = state.auth_service.clone();
        let actor_repo = state.actor_repo.clone();
        let auth_header = parts
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());

        async move {
            if let Some(claims) = cached {
                return Ok(AuthUser(claims));
            }
            let header = auth_header
                .ok_or_else(|| AuthError("Missing Authorization header".to_string()))?;

            let claims = authenticate_authorization_header(
                &header,
                auth_service.as_ref(),
                actor_repo.as_ref(),
            )
            .await
            .map_err(AuthError)?;
            Ok(AuthUser(claims))
        }
    }
}

// ── MaybeAuth (optionnel) ────────────────────────────────────────────

/// Extracteur d'authentification optionnel.
///
/// Pour les routes accessibles publiquement mais qui peuvent enrichir
/// la réponse si l'utilisateur est authentifié (ex: repos publics).
///
/// Retourne `MaybeAuth(None)` si le header est absent ou invalide
/// (pas d'erreur, on continue en mode anonyme).
#[derive(Debug, Clone)]
pub struct MaybeAuth(pub Option<AuthClaims>);

impl FromRequestParts<crate::state::SharedState> for MaybeAuth {
    type Rejection = std::convert::Infallible;

    fn from_request_parts(
        parts: &mut Parts,
        state: &crate::state::SharedState,
    ) -> impl std::future::Future<Output = Result<Self, Self::Rejection>> + Send {
        let cached = parts.extensions.get::<AuthClaims>().cloned();
        let auth_service = state.auth_service.clone();
        let actor_repo = state.actor_repo.clone();
        let auth_header = parts
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());

        async move {
            if let Some(claims) = cached {
                return Ok(MaybeAuth(Some(claims)));
            }
            let claims = match auth_header {
                Some(ref header) => authenticate_authorization_header(
                    header,
                    auth_service.as_ref(),
                    actor_repo.as_ref(),
                )
                .await
                .ok(),
                None => None,
            };

            Ok(MaybeAuth(claims))
        }
    }
}

// ── Bouclier Global — require_auth_layer (Phase 27-pre) ──────────────

/// Middleware Axum — Bouclier Global.
///
/// Rejette automatiquement toute requête sans JWT ni PAT valide (401 Unauthorized).
/// Appliqué comme `.layer()` sur le routeur privé et comme `.route_layer()`
/// sur les méthodes protégées des routes mixtes.
///
/// ## Defense in Depth
/// Ce middleware est le **filet de sécurité global**. Même si un handler
/// oublie l'extracteur `AuthUser`, la requête est déjà rejetée en amont.
/// Les claims validés sont placés dans `request.extensions` afin que `AuthUser`
/// les réutilise sans second lookup DB ni seconde vérification JWT.
pub async fn require_auth_layer(
    axum::extract::State(state): axum::extract::State<crate::state::SharedState>,
    mut request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Result<Response, Response> {
    let auth_header = request
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    let header = auth_header.ok_or_else(|| {
        let body = serde_json::json!({
            "error": {
                "code": 401,
                "message": "Authentification requise",
            }
        });
        (StatusCode::UNAUTHORIZED, Json(body)).into_response()
    })?;

    let claims = authenticate_authorization_header(
        &header,
        state.auth_service.as_ref(),
        state.actor_repo.as_ref(),
    )
    .await
    .map_err(|e| {
        let body = serde_json::json!({
            "error": {
                "code": 401,
                "message": format!("Non authentifié: {e}"),
            }
        });
        (StatusCode::UNAUTHORIZED, Json(body)).into_response()
    })?;

    request.extensions_mut().insert(claims);
    Ok(next.run(request).await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use domain::entities::actor::{Actor, ActorType};
    use domain::errors::DomainError;
    use domain::ports::actor_repository::PatInfo;
    use uuid::Uuid;

    struct MockAuth;

    impl AuthService for MockAuth {
        fn hash_password(&self, _: &str) -> Result<String, DomainError> { unimplemented!() }
        fn verify_password(&self, _: &str, _: &str) -> Result<bool, DomainError> { unimplemented!() }
        fn generate_jwt(&self, _: &AuthClaims) -> Result<String, DomainError> { unimplemented!() }
        fn verify_jwt(&self, token: &str) -> Result<AuthClaims, DomainError> {
            if token == "valid-jwt" {
                Ok(AuthClaims::new(Uuid::nil(), "naruto".into(), ActorType::Human, 3600))
            } else {
                Err(DomainError::Unauthorized("bad jwt".into()))
            }
        }
        fn generate_pat(&self) -> (String, String) { unimplemented!() }
        fn verify_pat(&self, raw: &str, stored: &str) -> bool {
            format!("hash:{raw}") == stored
        }
        fn hash_pat_for_lookup(&self, raw: &str) -> String {
            format!("hash:{raw}")
        }
    }

    struct MockActors {
        expected_hash: String,
        actor: Actor,
    }

    #[async_trait]
    impl ActorRepository for MockActors {
        async fn save(&self, _: &Actor) -> Result<(), DomainError> { Ok(()) }
        async fn find_by_id(&self, _: &Uuid) -> Result<Option<Actor>, DomainError> { Ok(None) }
        async fn find_by_handle(&self, _: &str) -> Result<Option<Actor>, DomainError> { Ok(None) }
        async fn find_by_email(&self, _: &str) -> Result<Option<Actor>, DomainError> { Ok(None) }
        async fn save_credential(&self, _: &Uuid, _: &str, _: &str, _: Option<&str>, _: Option<&str>) -> Result<(), DomainError> { Ok(()) }
        async fn find_credential_hash(&self, _: &Uuid, _: &str) -> Result<Option<String>, DomainError> { Ok(None) }
        async fn find_all_credential_hashes(&self, _: &Uuid, _: &str) -> Result<Vec<String>, DomainError> { Ok(vec![]) }
        async fn find_actor_by_credential_hash(&self, hash: &str, cred_type: &str) -> Result<Option<Actor>, DomainError> {
            Ok((cred_type == "api_key" && hash == self.expected_hash).then(|| self.actor.clone()))
        }
        async fn find_by_github_id(&self, _: i64) -> Result<Option<Actor>, DomainError> { Ok(None) }
        async fn update_github_id(&self, _: &Uuid, _: i64) -> Result<(), DomainError> { Ok(()) }
        async fn update_github_token(&self, _: &Uuid, _: &str) -> Result<(), DomainError> { Ok(()) }
        async fn get_github_token(&self, _: &Uuid) -> Result<Option<String>, DomainError> { Ok(None) }
        async fn list_pats(&self, _: &Uuid) -> Result<Vec<PatInfo>, DomainError> { Ok(vec![]) }
        async fn list_service_accounts(&self, _: &Uuid) -> Result<Vec<Actor>, DomainError> { Ok(vec![]) }
        async fn delete_service_account(&self, _: &Uuid) -> Result<bool, DomainError> { Ok(false) }
    }

    fn bot_repo() -> (Actor, MockActors) {
        let bot = Actor::new_service_account("ci-bot", "CI Bot", Uuid::new_v4());
        let repo = MockActors {
            expected_hash: "hash:shb_secret123".into(),
            actor: bot.clone(),
        };
        (bot, repo)
    }

    #[tokio::test]
    async fn bearer_jwt_and_bearer_pat_and_basic_pat_all_work() {
        let (bot, actors) = bot_repo();

        let jwt = authenticate_authorization_header("Bearer valid-jwt", &MockAuth, &actors)
            .await
            .unwrap();
        assert_eq!(jwt.handle, "naruto");

        let bearer_pat = authenticate_authorization_header("Bearer shb_secret123", &MockAuth, &actors)
            .await
            .unwrap();
        assert_eq!(bearer_pat.actor_id(), bot.id);
        assert_eq!(bearer_pat.actor_type, ActorType::AiAgent);

        let basic = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("ci-bot:shb_secret123")
        );
        let basic_pat = authenticate_authorization_header(&basic, &MockAuth, &actors)
            .await
            .unwrap();
        assert_eq!(basic_pat.actor_id(), bot.id);
    }

    #[tokio::test]
    async fn rejects_invalid_bearer_pat_jwt_basic_and_unknown_scheme() {
        let (_bot, actors) = bot_repo();

        assert!(authenticate_authorization_header("Bearer shb_wrong", &MockAuth, &actors).await.is_err());
        assert!(authenticate_authorization_header("Bearer bad-jwt", &MockAuth, &actors).await.is_err());
        assert!(authenticate_authorization_header("Basic not-valid-base64!!!", &MockAuth, &actors).await.is_err());
        assert!(authenticate_authorization_header("Digest foo=bar", &MockAuth, &actors).await.is_err());
    }
}


