//! Middleware Auth — Extracteurs Axum pour l'authentification (Phase 19A / D9 / P6).
//!
//! Deux extracteurs + un middleware layer :
//! - `AuthUser` : **obligatoire** — rejette 401 si absent/invalide (ou 403 si CSRF)
//! - `MaybeAuth` : **optionnel** — retourne `None` si absent/invalide (repos publics)
//! - `require_auth_layer` : **middleware global** — rejette 401/403 en amont (Bouclier Global)
//!
//! ## Ordre de résolution (Phase P6)
//! 1. En-tête `Authorization` (strictement prioritaire : un en-tête présent mais
//!    invalide ou non-UTF-8 ne retombe **jamais** sur le cookie) :
//!    - `Bearer <JWT>` : session utilisateur
//!    - `Bearer shb_…` : Personal Access Token (humain ou Service Account)
//!    - `Basic base64(user:shb_…)` : Personal Access Token (ANBU CLI / CI rétro-compatible)
//! 2. Sinon, cookie `HttpOnly` `shinobi_jwt` validé **uniquement** par `verify_jwt`
//!    (un PAT `shb_…` placé dans le cookie est toujours refusé).
//!
//! ## Protection CSRF ciblée (Phase P6)
//! La source effective (`AuthSource::Authorization` vs `AuthSource::Cookie`) est
//! stockée dans `request.extensions`. Les méthodes non sûres (`POST`, `PUT`,
//! `PATCH`, `DELETE`) authentifiées via `Cookie` doivent satisfaire le contrôle
//! `Sec-Fetch-Site` / `Origin` (403 sinon).

use axum::extract::FromRequestParts;
use axum::http::header::{self, HeaderMap};
use axum::http::request::Parts;
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use base64::Engine as _;
use tracing::warn;

use domain::entities::session::{is_pat_token, AuthClaims};
use domain::ports::actor_repository::ActorRepository;
use domain::ports::auth_service::AuthService;

/// Nom unique du cookie de session JWT `HttpOnly` (Phase P6).
pub const SHINOBI_JWT_COOKIE: &str = "shinobi_jwt";

/// Provenance de l'authentification validée, exposée dans `request.extensions` (Phase P6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthSource {
    /// En-tête HTTP `Authorization` (`Bearer` JWT/PAT ou `Basic` PAT) — exempt de CSRF.
    Authorization,
    /// Cookie `shinobi_jwt` — soumis à la garde CSRF sur les méthodes mutantes.
    Cookie,
}

/// Politique d'émission de l'attribut `Secure` sur le cookie `shinobi_jwt` (Phase P6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CookieSecure {
    /// Active `; Secure` dès que le 1er saut de `X-Forwarded-Proto` vaut `https`.
    #[default]
    Auto,
    /// Force `; Secure` (production HTTPS stricte).
    Always,
    /// Désactive `; Secure` (dev HTTP uniquement).
    Never,
}

impl CookieSecure {
    /// Parse `COOKIE_SECURE` (`auto` | `true` | `1` | `false` | `0`).
    /// Retourne `None` uniquement si la valeur est non vide et non reconnue.
    pub fn parse(raw: Option<&str>) -> Option<Self> {
        let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
            return Some(Self::Auto);
        };
        if s.eq_ignore_ascii_case("auto") {
            Some(Self::Auto)
        } else if s.eq_ignore_ascii_case("true") || s == "1" {
            Some(Self::Always)
        } else if s.eq_ignore_ascii_case("false") || s == "0" {
            Some(Self::Never)
        } else {
            None
        }
    }

    /// Représentation lisible pour les logs de démarrage.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Always => "true",
            Self::Never => "false",
        }
    }
}

// ── Helpers Cookie & HTTPS (Phase P6) ────────────────────────────────

/// Extrait strictement la valeur d'un cookie nommé `name` dans les en-têtes `Cookie`
/// (compatible HTTP/2 multi-en-têtes, paires `;`-séparées, correspondance exacte `key.trim() == name`).
pub fn extract_cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    for raw_header in headers.get_all(header::COOKIE) {
        let Ok(cookie_str) = raw_header.to_str() else {
            continue;
        };
        for pair in cookie_str.split(';') {
            let Some((k, v)) = pair.split_once('=') else {
                continue;
            };
            if k.trim() == name {
                let value = v.trim();
                if !value.is_empty() {
                    return Some(value.to_string());
                }
            }
        }
    }
    None
}

/// Retourne le premier jeton non vide (séparé par `,`) d'un en-tête de proxy (`X-Forwarded-*`, `Host`).
fn first_forwarded_token(headers: &HeaderMap, name: &str) -> Option<String> {
    for raw in headers.get_all(name) {
        let Ok(s) = raw.to_str() else {
            continue;
        };
        for part in s.split(',') {
            let trimmed = part.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Indique si la requête entrante a transité en HTTPS (1er saut `X-Forwarded-Proto: https`).
pub fn is_https_request(headers: &HeaderMap) -> bool {
    first_forwarded_token(headers, "x-forwarded-proto")
        .is_some_and(|proto| proto.eq_ignore_ascii_case("https"))
}

/// Détermine si `Set-Cookie` doit porter l'attribut `; Secure` selon la politique et les en-têtes.
pub fn should_set_secure_cookie(headers: &HeaderMap, policy: CookieSecure) -> bool {
    match policy {
        CookieSecure::Always => true,
        CookieSecure::Never => false,
        CookieSecure::Auto => is_https_request(headers),
    }
}

/// Construit la valeur `Set-Cookie` host-only (sans `Domain=`) pour la session JWT.
pub fn build_session_cookie(token: &str, max_age_secs: i64, secure: bool) -> String {
    let max_age = max_age_secs.max(0);
    let secure_attr = if secure { "; Secure" } else { "" };
    format!(
        "{SHINOBI_JWT_COOKIE}={token}; HttpOnly; Path=/; SameSite=Lax; Max-Age={max_age}{secure_attr}"
    )
}

/// Construit la valeur `Set-Cookie` de suppression (`Max-Age=0`, attributs strictement symétriques).
pub fn build_clear_cookie(secure: bool) -> String {
    build_session_cookie("", 0, secure)
}

// ── Garde CSRF ciblée sur l'auth par cookie (Phase P6) ───────────────

/// Retourne `true` pour les méthodes HTTP mutantes (hors GET/HEAD/OPTIONS/TRACE).
pub fn is_unsafe_method(method: &Method) -> bool {
    !matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE)
}

/// Normalise une origine `http`/`https` (minuscules, ports par défaut retirés).
/// Rejette `null` et toute origine opaque ou non HTTP(S).
fn normalize_origin(raw: &str) -> Option<String> {
    let parsed = url::Url::parse(raw.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let origin = parsed.origin();
    if !origin.is_tuple() {
        return None;
    }
    Some(origin.ascii_serialization())
}

/// Calcule l'origine effective de la requête (`X-Forwarded-Proto` + `X-Forwarded-Host` ou `Host`).
fn effective_request_origin(headers: &HeaderMap) -> Option<String> {
    let host = first_forwarded_token(headers, "x-forwarded-host")
        .or_else(|| first_forwarded_token(headers, "host"))?;
    let proto = if is_https_request(headers) {
        "https"
    } else {
        "http"
    };
    normalize_origin(&format!("{proto}://{host}"))
}

/// Vérifie qu'une mutation authentifiée par cookie (ou `POST /auth/logout` sans `Authorization`)
/// provient bien de la même origine via `Sec-Fetch-Site` et/ou `Origin`.
///
/// - Si `Sec-Fetch-Site` est présent : seules les valeurs `same-origin` et `none` sont acceptées
///   (`same-site` et `cross-site` sont rejetés pour protéger contre les sous-domaines frères).
/// - Si `Origin` est présent (obligatoire en l'absence de `Sec-Fetch-Site`) : doit être unique,
///   non opaque (`null` rejeté) et correspondre à `FRONTEND_URL` ou à l'origine effective de la requête.
pub fn verify_csrf_origin(headers: &HeaderMap, frontend_url: Option<&str>) -> Result<(), &'static str> {
    let mut has_valid_sec_fetch = false;
    for raw in headers.get_all("sec-fetch-site") {
        let value = raw
            .to_str()
            .map_err(|_| "En-tête Sec-Fetch-Site invalide")?
            .trim();
        if value.eq_ignore_ascii_case("same-origin") || value.eq_ignore_ascii_case("none") {
            has_valid_sec_fetch = true;
        } else {
            return Err("Requête cross-site ou same-site refusée (Sec-Fetch-Site)");
        }
    }

    let origins: Vec<_> = headers.get_all(header::ORIGIN).iter().collect();
    if origins.len() > 1 {
        return Err("En-têtes Origin multiples refusés (protection CSRF)");
    }

    match origins.first() {
        Some(raw) => {
            let raw_origin = raw.to_str().map_err(|_| "En-tête Origin invalide")?;
            let origin =
                normalize_origin(raw_origin).ok_or("En-tête Origin invalide ou opaque (null)")?;
            let matches_frontend = frontend_url
                .and_then(normalize_origin)
                .is_some_and(|allowed| allowed == origin);
            let matches_request =
                effective_request_origin(headers).is_some_and(|allowed| allowed == origin);
            if matches_frontend || matches_request {
                Ok(())
            } else {
                Err("Origine non autorisée (protection CSRF)")
            }
        }
        None if has_valid_sec_fetch => Ok(()),
        None => Err("En-tête Origin ou Sec-Fetch-Site requis (protection CSRF)"),
    }
}

/// Construit une réponse JSON d'erreur d'authentification / CSRF uniforme.
fn auth_error_response(status: StatusCode, message: impl Into<String>) -> Response {
    let body = serde_json::json!({
        "error": {
            "code": status.as_u16(),
            "message": message.into(),
        }
    });
    (status, Json(body)).into_response()
}

/// Réponse HTTP 403 dédiée aux rejets CSRF (réutilisée par `logout_handler`).
pub(crate) fn csrf_forbidden_response(reason: &str) -> Response {
    auth_error_response(StatusCode::FORBIDDEN, reason)
}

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

/// Résultat interne de la résolution `Authorization` → cookie `shinobi_jwt` (Phase P6).
pub(crate) enum AuthResolution {
    Authenticated(AuthClaims, AuthSource),
    Missing,
    Invalid(String),
}

/// Résout l'identité d'une requête HTTP selon l'ordre strict Phase P6 :
/// - si `Authorization` est présent (même invalide ou non-UTF-8), il fait seul foi ;
/// - sinon, vérifie le cookie `shinobi_jwt` via `verify_jwt` uniquement (PAT `shb_…` refusé).
pub(crate) async fn resolve_request_auth(
    headers: &HeaderMap,
    auth_service: &dyn AuthService,
    actor_repo: &dyn ActorRepository,
) -> AuthResolution {
    if let Some(raw) = headers.get(header::AUTHORIZATION) {
        let Ok(header_str) = raw.to_str() else {
            return AuthResolution::Invalid("Invalid Authorization header encoding".to_string());
        };
        return match authenticate_authorization_header(header_str, auth_service, actor_repo).await {
            Ok(claims) => AuthResolution::Authenticated(claims, AuthSource::Authorization),
            Err(e) => AuthResolution::Invalid(e),
        };
    }

    match extract_cookie_value(headers, SHINOBI_JWT_COOKIE) {
        Some(token) => match auth_service.verify_jwt(&token) {
            Ok(claims) => AuthResolution::Authenticated(claims, AuthSource::Cookie),
            Err(e) => AuthResolution::Invalid(e.to_string()),
        },
        None => AuthResolution::Missing,
    }
}

/// Vérifie la protection CSRF si la requête est une mutation authentifiée par cookie.
fn check_cookie_csrf(
    method: &Method,
    path: &str,
    headers: &HeaderMap,
    source: AuthSource,
    frontend_url: Option<&str>,
) -> Result<(), &'static str> {
    if source == AuthSource::Cookie && is_unsafe_method(method) {
        verify_csrf_origin(headers, frontend_url).inspect_err(|reason| {
            warn!(
                method = %method,
                path = %path,
                reason = %reason,
                "🛡️ Phase P6: mutation authentifiée par cookie bloquée (CSRF)"
            );
        })?;
    }
    Ok(())
}

// ── AuthUser (obligatoire) ───────────────────────────────────────────

/// Extracteur d'authentification obligatoire.
///
/// Extrait l'identité depuis `Authorization` (`Bearer` JWT/PAT ou `Basic` PAT)
/// ou, en son absence, depuis le cookie `HttpOnly` `shinobi_jwt` (JWT seul).
///
/// Rejette avec :
/// - `401` si absent, mal formé, invalide ou expiré ;
/// - `403` si mutation authentifiée par cookie et contrôle CSRF en échec.
#[derive(Debug, Clone)]
pub struct AuthUser(pub AuthClaims);

/// Erreur d'authentification / CSRF — `401 Unauthorized` ou `403 Forbidden`.
pub struct AuthError {
    status: StatusCode,
    message: String,
}

impl AuthError {
    fn unauthorized(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            message: message.into(),
        }
    }

    fn forbidden(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            message: message.into(),
        }
    }
}

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        auth_error_response(self.status, self.message)
    }
}

impl FromRequestParts<crate::state::SharedState> for AuthUser {
    type Rejection = AuthError;

    fn from_request_parts(
        parts: &mut Parts,
        state: &crate::state::SharedState,
    ) -> impl std::future::Future<Output = Result<Self, Self::Rejection>> + Send {
        async move {
            // Réutilise les claims déjà validés (et contrôlés CSRF) par `require_auth_layer`.
            if let Some(claims) = parts.extensions.get::<AuthClaims>().cloned() {
                return Ok(AuthUser(claims));
            }

            let (claims, source) = match resolve_request_auth(
                &parts.headers,
                state.auth_service.as_ref(),
                state.actor_repo.as_ref(),
            )
            .await
            {
                AuthResolution::Authenticated(claims, source) => (claims, source),
                AuthResolution::Missing => {
                    return Err(AuthError::unauthorized("Missing authentication"));
                }
                AuthResolution::Invalid(err) => return Err(AuthError::unauthorized(err)),
            };

            check_cookie_csrf(
                &parts.method,
                parts.uri.path(),
                &parts.headers,
                source,
                state.frontend_url.as_deref(),
            )
            .map_err(AuthError::forbidden)?;

            parts.extensions.insert(claims.clone());
            parts.extensions.insert(source);
            Ok(AuthUser(claims))
        }
    }
}

// ── MaybeAuth (optionnel) ────────────────────────────────────────────

/// Extracteur d'authentification optionnel.
///
/// Pour les routes accessibles publiquement mais qui peuvent enrichir
/// la réponse si l'utilisateur est authentifié (ex: repos publics/privés).
///
/// Retourne `MaybeAuth(None)` si l'authentification est absente ou invalide
/// (sans repli sur le cookie si un en-tête `Authorization` est présent).
#[derive(Debug, Clone)]
pub struct MaybeAuth(pub Option<AuthClaims>);

impl FromRequestParts<crate::state::SharedState> for MaybeAuth {
    type Rejection = std::convert::Infallible;

    fn from_request_parts(
        parts: &mut Parts,
        state: &crate::state::SharedState,
    ) -> impl std::future::Future<Output = Result<Self, Self::Rejection>> + Send {
        async move {
            if let Some(claims) = parts.extensions.get::<AuthClaims>().cloned() {
                return Ok(MaybeAuth(Some(claims)));
            }

            let claims = match resolve_request_auth(
                &parts.headers,
                state.auth_service.as_ref(),
                state.actor_repo.as_ref(),
            )
            .await
            {
                AuthResolution::Authenticated(claims, source) => {
                    if check_cookie_csrf(
                        &parts.method,
                        parts.uri.path(),
                        &parts.headers,
                        source,
                        state.frontend_url.as_deref(),
                    )
                    .is_ok()
                    {
                        parts.extensions.insert(claims.clone());
                        parts.extensions.insert(source);
                        Some(claims)
                    } else {
                        None
                    }
                }
                AuthResolution::Missing | AuthResolution::Invalid(_) => None,
            };

            Ok(MaybeAuth(claims))
        }
    }
}

// ── Bouclier Global — require_auth_layer (Phase 27-pre / P6) ─────────

/// Middleware Axum — Bouclier Global.
///
/// Rejette automatiquement toute requête sans JWT, cookie `shinobi_jwt` ni PAT
/// valide (`401 Unauthorized`), puis applique la garde CSRF (`403 Forbidden`)
/// sur les méthodes mutantes authentifiées par cookie.
/// Appliqué comme `.layer()` sur le routeur privé et sur les méthodes protégées
/// des routes mixtes.
///
/// ## Defense in Depth
/// Ce middleware est le **filet de sécurité global**. Même si un handler
/// oublie l'extracteur `AuthUser`, la requête est déjà rejetée en amont.
/// Les claims validés et `AuthSource` sont placés dans `request.extensions`
/// afin que `AuthUser` les réutilise sans second lookup DB ni seconde vérification JWT.
pub async fn require_auth_layer(
    axum::extract::State(state): axum::extract::State<crate::state::SharedState>,
    mut request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Result<Response, Response> {
    let (claims, source) = match resolve_request_auth(
        request.headers(),
        state.auth_service.as_ref(),
        state.actor_repo.as_ref(),
    )
    .await
    {
        AuthResolution::Authenticated(claims, source) => (claims, source),
        AuthResolution::Missing => {
            return Err(auth_error_response(
                StatusCode::UNAUTHORIZED,
                "Authentification requise",
            ));
        }
        AuthResolution::Invalid(e) => {
            return Err(auth_error_response(
                StatusCode::UNAUTHORIZED,
                format!("Non authentifié: {e}"),
            ));
        }
    };

    check_cookie_csrf(
        request.method(),
        request.uri().path(),
        request.headers(),
        source,
        state.frontend_url.as_deref(),
    )
    .map_err(csrf_forbidden_response)?;

    request.extensions_mut().insert(claims);
    request.extensions_mut().insert(source);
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

    #[tokio::test]
    async fn cookie_auth_resolves_only_without_authorization_and_rejects_pat() {
        let (_bot, actors) = bot_repo();

        // 1. Cookie shinobi_jwt valide (entouré d'autres cookies, plusieurs headers HTTP/2)
        let mut h = HeaderMap::new();
        h.append(header::COOKIE, "not_shinobi_jwt=bad; theme=scroll".parse().unwrap());
        h.append(header::COOKIE, "shinobi_jwt=valid-jwt; foo=bar".parse().unwrap());
        match resolve_request_auth(&h, &MockAuth, &actors).await {
            AuthResolution::Authenticated(claims, source) => {
                assert_eq!(claims.handle, "naruto");
                assert_eq!(source, AuthSource::Cookie);
            }
            _ => panic!("expected cookie auth"),
        }

        // 2. Authorization présent et invalide + cookie valide → AUCUN repli sur le cookie
        let mut h_bad = h.clone();
        h_bad.insert(header::AUTHORIZATION, "Bearer bad-jwt".parse().unwrap());
        assert!(matches!(
            resolve_request_auth(&h_bad, &MockAuth, &actors).await,
            AuthResolution::Invalid(_)
        ));

        // 3. Authorization non-UTF-8 + cookie valide → AUCUN repli sur le cookie
        let mut h_non_utf8 = h.clone();
        h_non_utf8.insert(
            header::AUTHORIZATION,
            axum::http::HeaderValue::from_bytes(b"Bearer \xff\xfe").unwrap(),
        );
        assert!(matches!(
            resolve_request_auth(&h_non_utf8, &MockAuth, &actors).await,
            AuthResolution::Invalid(_)
        ));

        // 4. Authorization valide + cookie valide → source = Authorization
        let mut h_both = h.clone();
        h_both.insert(header::AUTHORIZATION, "Bearer shb_secret123".parse().unwrap());
        match resolve_request_auth(&h_both, &MockAuth, &actors).await {
            AuthResolution::Authenticated(claims, source) => {
                assert_eq!(claims.handle, "ci-bot");
                assert_eq!(source, AuthSource::Authorization);
            }
            _ => panic!("expected authorization auth"),
        }

        // 5. PAT shb_… placé dans le cookie → refusé (verify_jwt uniquement)
        let mut h_pat_cookie = HeaderMap::new();
        h_pat_cookie.insert(header::COOKIE, "shinobi_jwt=shb_secret123".parse().unwrap());
        assert!(matches!(
            resolve_request_auth(&h_pat_cookie, &MockAuth, &actors).await,
            AuthResolution::Invalid(_)
        ));

        // 6. Aucun en-tête ni cookie → Missing
        assert!(matches!(
            resolve_request_auth(&HeaderMap::new(), &MockAuth, &actors).await,
            AuthResolution::Missing
        ));

        // 7. Cookie vide ignoré → Missing
        let mut h_empty = HeaderMap::new();
        h_empty.insert(header::COOKIE, "shinobi_jwt=   ; theme=ninja".parse().unwrap());
        assert!(matches!(
            resolve_request_auth(&h_empty, &MockAuth, &actors).await,
            AuthResolution::Missing
        ));
    }

    #[test]
    fn cookie_formatting_and_secure_policy() {
        assert_eq!(
            build_session_cookie("tok", 604_800, false),
            "shinobi_jwt=tok; HttpOnly; Path=/; SameSite=Lax; Max-Age=604800"
        );
        assert_eq!(
            build_session_cookie("tok", 604_800, true),
            "shinobi_jwt=tok; HttpOnly; Path=/; SameSite=Lax; Max-Age=604800; Secure"
        );
        assert_eq!(
            build_clear_cookie(false),
            "shinobi_jwt=; HttpOnly; Path=/; SameSite=Lax; Max-Age=0"
        );
        assert_eq!(
            build_clear_cookie(true),
            "shinobi_jwt=; HttpOnly; Path=/; SameSite=Lax; Max-Age=0; Secure"
        );

        let mut h_http = HeaderMap::new();
        assert!(!should_set_secure_cookie(&h_http, CookieSecure::Auto));
        assert!(should_set_secure_cookie(&h_http, CookieSecure::Always));
        assert!(!should_set_secure_cookie(&h_http, CookieSecure::Never));

        h_http.insert("x-forwarded-proto", "https, http".parse().unwrap());
        assert!(should_set_secure_cookie(&h_http, CookieSecure::Auto));
        assert!(!should_set_secure_cookie(&h_http, CookieSecure::Never));

        assert_eq!(CookieSecure::parse(None), Some(CookieSecure::Auto));
        assert_eq!(CookieSecure::parse(Some("  ")), Some(CookieSecure::Auto));
        assert_eq!(CookieSecure::parse(Some("AUTO")), Some(CookieSecure::Auto));
        assert_eq!(CookieSecure::parse(Some("true")), Some(CookieSecure::Always));
        assert_eq!(CookieSecure::parse(Some("1")), Some(CookieSecure::Always));
        assert_eq!(CookieSecure::parse(Some("false")), Some(CookieSecure::Never));
        assert_eq!(CookieSecure::parse(Some("0")), Some(CookieSecure::Never));
        assert_eq!(CookieSecure::parse(Some("invalid")), None);
    }

    #[test]
    fn csrf_origin_and_sec_fetch_site_checks() {
        let frontend = Some("https://jjshinobi.dev/");

        // 1. Cloudflare → Next.js → Taijutsu (same-origin + X-Forwarded-*)
        let mut h_cf = HeaderMap::new();
        h_cf.insert("sec-fetch-site", "same-origin".parse().unwrap());
        h_cf.insert(header::ORIGIN, "https://jjshinobi.dev".parse().unwrap());
        h_cf.insert("x-forwarded-host", "jjshinobi.dev".parse().unwrap());
        h_cf.insert("x-forwarded-proto", "https".parse().unwrap());
        h_cf.insert(header::HOST, "localhost:3000".parse().unwrap());
        assert!(verify_csrf_origin(&h_cf, frontend).is_ok());

        // 2. Dev local http://localhost:3001 via Next.js rewrite (même avec FRONTEND_URL=https://jjshinobi.dev)
        let mut h_local = HeaderMap::new();
        h_local.insert("sec-fetch-site", "same-origin".parse().unwrap());
        h_local.insert(header::ORIGIN, "http://localhost:3001".parse().unwrap());
        h_local.insert("x-forwarded-host", "localhost:3001".parse().unwrap());
        h_local.insert(header::HOST, "localhost:3000".parse().unwrap());
        assert!(verify_csrf_origin(&h_local, frontend).is_ok());

        // 3. Port par défaut normalisé (:443 == https)
        let mut h_port = HeaderMap::new();
        h_port.insert(header::ORIGIN, "https://jjshinobi.dev:443".parse().unwrap());
        assert!(verify_csrf_origin(&h_port, frontend).is_ok());

        // 4. Direct localhost:3000 (sans X-Forwarded-Host) avec Origin explicite
        let mut h_direct = HeaderMap::new();
        h_direct.insert(header::ORIGIN, "http://localhost:3000".parse().unwrap());
        h_direct.insert(header::HOST, "localhost:3000".parse().unwrap());
        assert!(verify_csrf_origin(&h_direct, frontend).is_ok());

        // 5. Sous-domaine frère (same-site) → 403
        let mut h_sub = HeaderMap::new();
        h_sub.insert("sec-fetch-site", "same-site".parse().unwrap());
        h_sub.insert(header::ORIGIN, "https://api.jjshinobi.dev".parse().unwrap());
        assert!(verify_csrf_origin(&h_sub, frontend).is_err());

        // 6. Cross-site → 403
        let mut h_cross = HeaderMap::new();
        h_cross.insert("sec-fetch-site", "cross-site".parse().unwrap());
        h_cross.insert(header::ORIGIN, "https://evil.example".parse().unwrap());
        assert!(verify_csrf_origin(&h_cross, frontend).is_err());

        // 7. Origin: null (iframe sandboxé) → 403
        let mut h_null = HeaderMap::new();
        h_null.insert(header::ORIGIN, "null".parse().unwrap());
        assert!(verify_csrf_origin(&h_null, frontend).is_err());

        // 8. Sans Origin ni Sec-Fetch-Site → 403
        assert!(verify_csrf_origin(&HeaderMap::new(), frontend).is_err());

        // 9. Méthodes sûres exemptées et AuthSource::Authorization exempté
        assert!(check_cookie_csrf(&Method::GET, "/api/v1/auth/me", &HeaderMap::new(), AuthSource::Cookie, frontend).is_ok());
        assert!(check_cookie_csrf(&Method::POST, "/api/v1/repos", &HeaderMap::new(), AuthSource::Authorization, frontend).is_ok());
        assert!(check_cookie_csrf(&Method::POST, "/api/v1/repos", &HeaderMap::new(), AuthSource::Cookie, frontend).is_err());
    }
}


