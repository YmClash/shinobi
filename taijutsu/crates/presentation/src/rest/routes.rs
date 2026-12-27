//! Routes REST — Routeurs Axum pour l'API HTTP.
//!
//! Point d'entrée HTTP du système SHINOBI.
//! Les use cases sont injectés via `SharedState` (Axum State extractor).

use axum::extract::{DefaultBodyLimit, Multipart, Path, Query, State};
use axum::handler::Handler;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::{Json, Router, routing::get, routing::post, routing::patch};
use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tracing::{info, warn};
use uuid::Uuid;
use std::sync::Arc;

use application::use_cases::create_operation::CreateOperationCommand;
use application::use_cases::create_repository::CreateRepositoryCommand;
use application::use_cases::import_github_repo::ImportGitHubRepoCommand;
use application::use_cases::list_operations::ListFilter;
use application::use_cases::search_chunks::ChunkSearchFilter;
use application::use_cases::sensei_chat::{ChatMessage, SenseiChatRequest};
use domain::entities::operation::Operation;
use domain::entities::repository::Visibility;
use domain::entities::mention::extract_mentions;
use domain::errors::DomainError;
use domain::ports::chunk_repository::{SimilarChunk, StoredChunk};
use domain::ports::review_repository::OperationReview;
use domain::ports::vcs_engine::{EntryKind, RefKind};

use crate::errors::AppError;
use crate::rest::auth_middleware::{AuthUser, MaybeAuth};
use crate::state::SharedState;

// ─── Types Request / Response ────────────────────

/// Réponse du health check.
#[derive(Debug, Serialize)]
pub struct HealthResponse {
    pub status: String,
    pub service: String,
    pub version: String,
}

/// Corps de la requête POST /api/v1/repos/{owner}/{repo}/operations.
///
/// Phase S8-Ch1 : `author_id` est toujours dérivé de `AuthUser` côté serveur
/// (tout champ `author_id` legacy envoyé par un ancien client est ignoré).
#[derive(Debug, Deserialize)]
pub struct CreateOperationBody {
    /// Identifiant du dépôt cible (Phase 10B — multi-tenant).
    /// Défaut: DEFAULT_REPO_ID pour la rétro-compatibilité MVP.
    #[serde(default)]
    pub repository_id: Option<Uuid>,
    pub description: String,
    #[serde(default)]
    pub parent_ids: Vec<Uuid>,
    /// Fichiers à inclure dans l'opération (optionnel).
    #[serde(default)]
    pub files: Vec<FileEntryBody>,
}

/// Entrée de fichier dans le body de la requête.
#[derive(Debug, Deserialize)]
pub struct FileEntryBody {
    /// Chemin du fichier (ex: "src/main.rs").
    pub path: String,
    /// Contenu encodé en base64 (RFC 4648).
    pub content_b64: String,
}

/// Paramètres de query pour GET /api/v1/operations.
#[derive(Debug, Deserialize)]
pub struct ListOperationsQuery {
    pub limit: Option<usize>,
    pub author_id: Option<Uuid>,
    /// Identifiant du dépôt (Phase 10B — multi-tenant).
    /// Défaut: DEFAULT_REPO_ID pour la rétro-compatibilité MVP.
    pub repository_id: Option<Uuid>,
    /// Phase D6-fix2 — Filtrer par SHA exact de commit (résolution tête de branche).
    pub content_id: Option<String>,
}

/// Paramètres de query pour GET /api/v1/operations/:id/chunks.
#[derive(Debug, Deserialize)]
pub struct ChunksQuery {
    /// Filtre optionnel par chemin de fichier (ex: "src/main.rs").
    pub file: Option<String>,
}

/// Paramètres de query pour GET /api/v1/chunks/search.
#[derive(Debug, Deserialize)]
pub struct SearchChunksQuery {
    /// Nom du symbole recherché.
    pub name: String,
}

/// Body de la requête POST /api/v1/chunks/semantic-search.
#[derive(Debug, Deserialize)]
pub struct SemanticSearchBody {
    /// Requête en langage naturel.
    pub query: String,
    /// Nombre maximum de résultats (défaut: 10).
    #[serde(default = "default_limit")]
    pub limit: usize,
    /// Score minimum de similarité (0.0 à 1.0, défaut: 0.5).
    #[serde(default = "default_threshold")]
    pub threshold: f32,
}

fn default_limit() -> usize {
    10
}
fn default_threshold() -> f32 {
    0.5
}

/// Réponse JSON pour une opération.
#[derive(Debug, Serialize)]
pub struct OperationJson {
    pub id: Uuid,
    pub author_id: Uuid,
    /// Identifiant du dépôt multi-tenant (Phase 10B).
    pub repository_id: Uuid,
    pub content_id: String,
    /// CID IPFS distribué — null si non synchronisé (Genjutsu).
    pub ipfs_content_id: Option<String>,
    pub description: String,
    pub parent_ids: Vec<Uuid>,
    pub created_at: DateTime<Utc>,
}

impl From<Operation> for OperationJson {
    fn from(op: Operation) -> Self {
        Self {
            id: op.id,
            author_id: op.author_id,
            repository_id: op.repository_id,
            content_id: op.content_id.into_inner(),
            ipfs_content_id: op.ipfs_content_id.map(|cid| cid.into_inner()),
            description: op.description,
            parent_ids: op.parent_ids,
            created_at: op.created_at,
        }
    }
}

/// Réponse JSON pour un fragment sémantique.
#[derive(Debug, Serialize)]
pub struct ChunkJson {
    pub kind: String,
    pub name: Option<String>,
    pub content: String,
    pub start_line: usize,
    pub end_line: usize,
    pub file_path: String,
    pub language: String,
}

impl From<StoredChunk> for ChunkJson {
    fn from(chunk: StoredChunk) -> Self {
        Self {
            kind: chunk.kind,
            name: chunk.name,
            content: chunk.content,
            start_line: chunk.start_line,
            end_line: chunk.end_line,
            file_path: chunk.file_path,
            language: chunk.language,
        }
    }
}

/// Réponse JSON pour un fragment sémantique avec score de similarité (Phase 7A).
#[derive(Debug, Serialize)]
pub struct SemanticChunkJson {
    pub kind: String,
    pub name: Option<String>,
    pub content: String,
    pub start_line: usize,
    pub end_line: usize,
    pub file_path: String,
    pub language: String,
    pub similarity: f32,
}

impl From<SimilarChunk> for SemanticChunkJson {
    fn from(similar: SimilarChunk) -> Self {
        Self {
            kind: similar.chunk.kind,
            name: similar.chunk.name,
            content: similar.chunk.content,
            start_line: similar.chunk.start_line,
            end_line: similar.chunk.end_line,
            file_path: similar.chunk.file_path,
            language: similar.chunk.language,
            similarity: similar.similarity,
        }
    }
}

/// Réponse JSON pour une code review IA (Phase 9 — Oracle).
#[derive(Debug, Serialize)]
pub struct ReviewJson {
    pub id: Uuid,
    pub reviewer: String,
    pub model: String,
    pub summary: String,
    pub content: String,
    pub score: Option<f32>,
    pub duration_ms: u64,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

impl From<OperationReview> for ReviewJson {
    fn from(review: OperationReview) -> Self {
        Self {
            id: review.id,
            reviewer: review.reviewer,
            model: review.model,
            summary: review.summary,
            content: review.content,
            score: review.score,
            duration_ms: review.duration_ms,
            created_at: review.created_at,
        }
    }
}

// ─── Routeur ─────────────────────────────────────

/// Construit le routeur Axum principal avec les use cases injectés.
///
/// ## Architecture Bouclier Global (Phase 27-pre)
///
/// Le routeur est scindé en 3 couches :
///
/// 1. **Public** — Aucune authentification (`/health`, `/auth/login`, `/auth/register`, profil)
/// 2. **Semi-public** — Auth optionnelle (`MaybeAuth`) pour enrichir les réponses
///    (listing repos, tree, MR en lecture). Les routes mixtes (GET public + POST privé)
///    utilisent `.route_layer()` pour protéger uniquement les POST.
/// 3. **Privé** — Auth obligatoire via `require_auth_layer` middleware layer.
///    Tout handler dans ce routeur est **protégé par défaut**.
///
/// ## Routes Fédérées (Phase 10C)
/// Les routes `/api/v1/repos/:owner/:repo/operations/...` résolvent le
/// couple `(owner, repo)` en `repository_id` via `ResolveRepoUseCase`,
/// puis délèguent aux use cases existants.
pub fn create_router(state: SharedState) -> Router {
    // ── Prometheus Middleware ───────────────────────
    let (prometheus_layer, metric_handle) = axum_prometheus::PrometheusMetricLayer::pair();

    // Closure pour créer le route_layer auth (réutilisé sur routes mixtes)
    let auth_layer = || {
        axum::middleware::from_fn_with_state(
            state.clone(),
            crate::rest::auth_middleware::require_auth_layer,
        )
    };

    // ═══════════════════════════════════════════════════════════
    // COUCHE 1 : Routes Publiques — Aucune authentification
    // ═══════════════════════════════════════════════════════════
    let public = Router::new()
        // Health & status
        .route("/health", get(health_check))
        .route("/api/v1/status", get(status))
        // Auth (pré-authentification + déconnexion idempotente protégée CSRF)
        .route("/api/v1/auth/register", post(crate::rest::auth_routes::register_handler))
        .route("/api/v1/auth/login", post(crate::rest::auth_routes::login_handler))
        .route("/api/v1/auth/logout", post(crate::rest::auth_routes::logout_handler))
        // GitHub OAuth (pré-authentification)
        .route("/api/v1/auth/github", get(crate::rest::auth_routes::github_auth_url_handler))
        .route("/api/v1/auth/github/callback", post(crate::rest::auth_routes::github_callback_handler))
        // Profil public acteur (Phase 37A — déplacé en semi-public pour MaybeAuth)
        // Route supprimée ici — voir semi_public ci-dessous
        // Métriques Prometheus
        .route(
            "/metrics",
            get(move || async move { metric_handle.render() }),
        )
        // ── Phase 27 — ForgeFed Discovery ────────────────────
        .route("/.well-known/webfinger", get(crate::rest::federation::webfinger_handler))
        .route("/.well-known/nodeinfo", get(crate::rest::federation::nodeinfo_wellknown_handler))
        .route("/nodeinfo/2.1", get(crate::rest::federation::nodeinfo_handler))
        // ActivityPub Actor (content negotiation)
        .route("/actors/{handle}", get(crate::rest::federation::actor_ap_handler))
        // ActivityPub Inbox (POST — signature HTTP, pas JWT)
        .route("/actors/{handle}/inbox", post(crate::rest::federation::inbox_handler))
        // ActivityPub Outbox, Followers, Following (GET — lecture publique)
        .route("/actors/{handle}/outbox", get(crate::rest::federation::outbox_handler))
        .route("/actors/{handle}/followers", get(crate::rest::federation::followers_handler))
        .route("/actors/{handle}/following", get(crate::rest::federation::following_handler))
        // ForgeFed Repository Profile (Phase 27-ter)
        .route("/repos/{owner}/{repo}", get(crate::rest::federation::repo_ap_handler));

    // ═══════════════════════════════════════════════════════════
    // COUCHE 2 : Routes Semi-publiques — MaybeAuth (auth optionnelle)
    //
    // Accessible sans JWT. Le handler utilise MaybeAuth pour enrichir
    // la réponse si un JWT valide est présent (ex: repos privés visibles
    // uniquement par le propriétaire).
    //
    // Les routes MIXTES (GET semi-public + POST privé) utilisent
    // .route_layer() pour protéger uniquement les POST — évite le
    // panic Axum sur .merge() avec chemins dupliqués.
    // ═══════════════════════════════════════════════════════════
    let semi_public = Router::new()
        // Phase 37A — Profil public acteur (MaybeAuth pour Vegapunk Tweak)
        .route(
            "/api/v1/actors/{handle}/profile",
            get(actor_profile_handler),
        )
        // Listing repos (filtrage visibilité selon auth)
        .route(
            "/api/v1/actors/{handle}/repos",
            get(list_repositories_handler),
        )
        // Détail repo
        .route("/api/v1/repos/{owner}/{repo}", get(get_repository_handler))
        // ── Routes mixtes : Operations (GET=MaybeAuth, POST=AuthUser) ──
        .route(
            "/api/v1/repos/{owner}/{repo}/operations",
            get(federated_list_operations)
                .post(federated_create_operation.layer(auth_layer())),
        )
        // Opérations en lecture (détail, diff, reviews, ipfs, chunks)
        .route(
            "/api/v1/repos/{owner}/{repo}/operations/{id}",
            get(federated_get_operation),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/operations/{id}/diff",
            get(federated_get_diff),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/operations/{id}/reviews",
            get(federated_get_reviews),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/operations/{id}/ipfs",
            get(federated_get_ipfs),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/operations/{id}/chunks",
            get(federated_get_chunks),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/operations/{id}/diff-content",
            get(federated_get_diff_content),
        )
        // Explorateur de Code (lecture seule — {*revision} accepte les branches avec `/`, ex. feat/d6-test)
        .route(
            "/api/v1/repos/{owner}/{repo}/tree/{*revision}",
            get(explorer_tree_handler),
        )
        // Phase P5 — Contenu brut sécurisé (images relatives README, anti-XSS SVG/HTML)
        .route(
            "/api/v1/repos/{owner}/{repo}/raw/{*revision}",
            get(explorer_raw_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/refs",
            get(explorer_refs_handler),
        )
        // ── Routes mixtes : Merge Requests (GET=MaybeAuth, POST=AuthUser) ──
        .route(
            "/api/v1/repos/{owner}/{repo}/mrs",
            get(list_mrs_handler)
                .post(create_mr_handler.layer(auth_layer())),
        )
        // MR en lecture
        .route(
            "/api/v1/repos/{owner}/{repo}/mrs/{number}",
            get(get_mr_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/mrs/{number}/diff",
            get(mr_diff_handler),
        )
        // ── Phase 43 — Swarm (GET=MaybeAuth, POST=AuthUser) 🐝⚖️ ──
        .route(
            "/api/v1/repos/{owner}/{repo}/mrs/{number}/swarm",
            get(crate::rest::swarm_routes::get_swarm_handler)
                .post(crate::rest::swarm_routes::invoke_swarm_handler.layer(auth_layer())),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/mrs/{number}/swarm/runs",
            get(crate::rest::swarm_routes::list_swarm_runs_handler),
        )
        // ── Phase 43-D — Merge Guards 🛡️ (MaybeAuth : can_bypass si owner) ──
        .route(
            "/api/v1/repos/{owner}/{repo}/mrs/{number}/merge-guard",
            get(crate::rest::merge_guard_routes::get_merge_guard_handler),
        )
        // Pré-diff entre branches (formulaire New MR)
        .route(
            "/api/v1/repos/{owner}/{repo}/diff-between",
            get(diff_between_handler),
        )
        // ── Phase 28C — ANBU Checkpoints (GET=MaybeAuth, POST=Multipart+AuthUser) ──
        .route(
            "/api/v1/repos/{owner}/{repo}/checkpoints",
            get(list_checkpoints_handler)
                .post(create_checkpoint_handler.layer(auth_layer()))
                .layer(DefaultBodyLimit::max(250 * 1024 * 1024)), // 250 MB
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/checkpoints/{checkpoint_id}",
            get(get_checkpoint_handler),
        )
        // ── Phase 33 — Issues/Tickets (GET=MaybeAuth, POST=AuthUser) ──
        .route(
            "/api/v1/repos/{owner}/{repo}/issues",
            get(list_issues_handler)
                .post(create_issue_handler.layer(auth_layer())),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/issues/{number}",
            get(get_issue_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/labels",
            get(list_labels_handler),
        );

    // ═══════════════════════════════════════════════════════════
    // COUCHE 3 : Routes Privées — require_auth_layer (Bouclier Global)
    //
    // TOUTES les routes ici sont protégées par le middleware global.
    // Même si un handler oublie AuthUser, la requête est déjà rejetée.
    // ═══════════════════════════════════════════════════════════
    let private = Router::new()
        // Profil authentifié
        .route("/api/v1/auth/me", get(crate::rest::auth_routes::me_handler))
        // Personal Access Tokens
        .route("/api/v1/auth/tokens",
            post(crate::rest::auth_routes::create_pat_handler)
                .get(crate::rest::auth_routes::list_pats_handler),
        )
        // Création de dépôt
        .route("/api/v1/repos", post(create_repository_handler))
        // GitHub Import
        .route("/api/v1/repos/import-github", post(import_github_handler))
        .route("/api/v1/github/preview", get(github_preview_handler))
        // GitHub Bulk Import (Le Clonage Massif)
        .route("/api/v1/github/my-repos", get(list_github_repos_handler))
        .route("/api/v1/github/bulk-import", post(bulk_import_github_handler))
        // Soft Delete (Corbeille)
        .route(
            "/api/v1/repos/{owner}/{repo}/archive",
            post(archive_repository_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/restore",
            post(restore_repository_handler),
        )
        .route(
            "/api/v1/actors/{handle}/trash",
            get(list_trash_handler),
        )
        // Phase 37B — Fork Local (Le Dédoublement)
        .route(
            "/api/v1/repos/{owner}/{repo}/fork",
            post(fork_repository_handler),
        )
        // Phase 27-quater — Inbox Activities (Private: JWT required)
        .route(
            "/api/v1/actors/{handle}/inbox/activities",
            get(crate::rest::federation::inbox_list_handler),
        )
        // Service Accounts
        .route(
            "/api/v1/auth/service-accounts",
            post(crate::rest::auth_routes::create_service_account_handler)
                .get(crate::rest::auth_routes::list_service_accounts_handler),
        )
        .route(
            "/api/v1/auth/service-accounts/{id}",
            axum::routing::delete(crate::rest::auth_routes::delete_service_account_handler),
        )
        // MR mutations (review, merge, close)
        .route(
            "/api/v1/repos/{owner}/{repo}/mrs/{number}/reviews",
            post(review_mr_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/mrs/{number}/merge",
            post(merge_mr_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/mrs/{number}/close",
            post(close_mr_handler),
        )
        // Phase 33 — Issue mutations (auth obligatoire)
        .route(
            "/api/v1/repos/{owner}/{repo}/issues/{number}/close",
            post(close_issue_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/issues/{number}/reopen",
            post(reopen_issue_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/issues/{number}/comments",
            post(comment_issue_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/issues/{number}/labels",
            post(add_issue_label_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/issues/{number}/labels/{label_id}",
            axum::routing::delete(remove_issue_label_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/labels",
            post(create_label_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/labels/{label_id}",
            axum::routing::delete(delete_label_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/issues/{number}/update",
            post(update_issue_handler),
        )
        // Sensei Chat IA (🔒 verrouillé — coût GPU)
        .route("/api/v1/sensei/chat", post(sensei_chat_handler))
        .route("/api/v1/sensei/models", get(sensei_models_handler))
        .route("/api/v1/sensei/warmup", post(sensei_warmup_handler))
        // Chunks & Semantic Search (🔒 verrouillé — pgvector + ONNX)
        .route("/api/v1/chunks/search", get(search_chunks_handler))
        .route(
            "/api/v1/chunks/semantic-search",
            post(semantic_search_handler),
        )
        .route("/api/v1/reviews/scores", get(get_score_history_handler))
        // Phase 38 — Notifications (Le Carillon) 🔔
        .route("/api/v1/notifications", get(list_notifications_handler))
        .route("/api/v1/notifications/unread-count", get(unread_count_handler))
        .route("/api/v1/notifications/{id}/read", patch(mark_read_handler))
        .route("/api/v1/notifications/read-all", patch(mark_all_read_handler))
        // Phase 39 — Commit Status API (Le Pont CI/CD) 🌉
        .route(
            "/api/v1/repos/{owner}/{repo}/statuses/{commit_id}",
            post(crate::rest::commit_status_routes::create_commit_status_handler)
                .get(crate::rest::commit_status_routes::list_commit_statuses_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/statuses/{commit_id}/combined",
            get(crate::rest::commit_status_routes::combined_commit_status_handler),
        )
        // Phase 40 — Jutsu Runner : Pipelines CI/CD natifs 🥷⚡
        .route(
            "/api/v1/repos/{owner}/{repo}/pipelines",
            get(crate::rest::pipeline_routes::list_pipelines_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/pipelines/trigger",
            post(crate::rest::pipeline_routes::trigger_pipeline_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/pipelines/{pipeline_id}",
            get(crate::rest::pipeline_routes::get_pipeline_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/pipelines/{pipeline_id}/stages",
            get(crate::rest::pipeline_routes::list_pipeline_stages_handler),
        )
        // Phase 42-pre-Fix — Réglages du dépôt (confidentialité IA, owner only) 🔒
        .route(
            "/api/v1/repos/{owner}/{repo}/settings",
            patch(crate::rest::repo_settings_routes::update_repo_settings_handler),
        )
        // Session 8 Ch3 — Journal d'audit du dépôt (owner humain uniquement) 📒
        .route(
            "/api/v1/repos/{owner}/{repo}/audit-events",
            get(crate::rest::repo_settings_routes::list_repo_audit_events_handler),
        )
        // Phase 42-pre V2 — Catalogue des fournisseurs LLM actifs (identifiants logiques) 🧠
        .route(
            "/api/v1/llm/providers",
            get(crate::rest::repo_settings_routes::list_llm_providers_handler),
        )
        // Phase 41-B — Kage Bunshin (Auto-Healing) 🥷⚡
        .route(
            "/api/v1/repos/{owner}/{repo}/pipelines/{pipeline_id}/heals",
            get(crate::rest::pipeline_routes::list_heals_handler),
        )
        // Phase 34 — Webhooks (Chakra チャクラ) 🔔
        .route(
            "/api/v1/repos/{owner}/{repo}/hooks",
            post(crate::rest::webhook_routes::create_webhook_handler)
                .get(crate::rest::webhook_routes::list_webhooks_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/hooks/{id}",
            get(crate::rest::webhook_routes::get_webhook_handler)
                .patch(crate::rest::webhook_routes::update_webhook_handler)
                .delete(crate::rest::webhook_routes::delete_webhook_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/hooks/{id}/deliveries",
            get(crate::rest::webhook_routes::list_deliveries_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/hooks/{id}/ping",
            post(crate::rest::webhook_routes::ping_webhook_handler),
        )
        .route(
            "/api/v1/repos/{owner}/{repo}/hooks/{id}/regenerate-secret",
            post(crate::rest::webhook_routes::regenerate_secret_handler),
        )
        // ── Bouclier Global : middleware auth sur TOUTES les routes privées ──
        .layer(auth_layer());

    // ═══════════════════════════════════════════════════════════
    // ASSEMBLAGE — Les 3 couches fusionnées
    // ═══════════════════════════════════════════════════════════
    public
        .merge(semi_public)
        .merge(private)
        .with_state(state)
        .layer(prometheus_layer)
}

// ─── Handlers ────────────────────────────────────

/// Health check — `GET /health`
async fn health_check() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "operational".to_string(),
        service: "taijutsu".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
    })
}

/// Status — `GET /api/v1/status`
async fn status() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "service": "taijutsu",
        "version": env!("CARGO_PKG_VERSION"),
        "components": {
            "vcs_engine": "jujutsu (ACL)",
            "protocol": "ninpo (gRPC)",
            "persistence": "fūinjutsu (PostgreSQL + Redis)",
            "tensai": "semantic chunking (Tree-sitter + ChunkRepository)",
        },
        "status": "operational"
    }))
}

// ─── Handlers Globaux (cross-repo) ────────────────

/// Rechercher des symboles par nom — `GET /api/v1/chunks/search?name=User`
///
/// Phase 42-pre V2 (3A) : filtré par visibilité (dépôts publics ou dépôts
/// privés accessibles à l'acteur connecté / son parent humain).
async fn search_chunks_handler(
    auth: AuthUser,
    State(state): State<SharedState>,
    Query(params): Query<SearchChunksQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    info!(
        name = %params.name,
        actor_id = %auth.0.actor_id(),
        "REST: SearchChunks reçu (Tensai)"
    );

    let actor_ids = effective_actor_ids(&state, auth.0.actor_id()).await;
    let result = state
        .search_chunks
        .execute_by_name_visible(&params.name, &actor_ids)
        .await?;
    let chunks_json: Vec<ChunkJson> = result.chunks.into_iter().map(ChunkJson::from).collect();

    Ok(Json(serde_json::json!({
        "query": params.name,
        "chunks": chunks_json,
        "count": result.count,
    })))
}

/// Recherche sémantique RAG — `POST /api/v1/chunks/semantic-search`
///
/// Transforme la requête en langage naturel en embedding vectoriel,
/// puis exécute une recherche par similarité cosinus via pgvector.
/// Phase 42-pre V2 (3A) : filtrée par visibilité des dépôts.
async fn semantic_search_handler(
    auth: AuthUser,
    State(state): State<SharedState>,
    Json(body): Json<SemanticSearchBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    info!(
        query = %body.query,
        limit = body.limit,
        threshold = body.threshold,
        actor_id = %auth.0.actor_id(),
        "REST: SemanticSearch reçu (Tensai RAG)"
    );

    let actor_ids = effective_actor_ids(&state, auth.0.actor_id()).await;
    let result = state
        .search_chunks
        .execute_semantic_visible(&body.query, body.limit, body.threshold, &actor_ids)
        .await?;

    let chunks_json: Vec<SemanticChunkJson> = result
        .chunks
        .into_iter()
        .map(SemanticChunkJson::from)
        .collect();

    Ok(Json(serde_json::json!({
        "query": body.query,
        "chunks": chunks_json,
        "count": result.count,
    })))
}

// ─── Handler Score History (Phase 9.2) ───────────────

/// Paramètres de query pour GET /api/v1/reviews/scores.
#[derive(Debug, Deserialize)]
pub struct ScoreHistoryQuery {
    /// Nombre de scores à récupérer (défaut: 10).
    #[serde(default = "default_score_limit")]
    pub limit: usize,
}

fn default_score_limit() -> usize {
    10
}

/// Récupérer l'historique des scores Oracle — `GET /api/v1/reviews/scores?limit=10`
///
/// Phase 42-pre V2 (3A) : limité aux dépôts visibles par l'utilisateur connecté.
async fn get_score_history_handler(
    auth: AuthUser,
    State(state): State<SharedState>,
    Query(params): Query<ScoreHistoryQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    info!(
        limit = params.limit,
        actor_id = %auth.0.actor_id(),
        "REST: GetScoreHistory reçu (Sparkline)"
    );

    let actor_ids = effective_actor_ids(&state, auth.0.actor_id()).await;
    let result = state
        .get_score_history
        .execute_visible(params.limit, &actor_ids)
        .await?;

    Ok(Json(serde_json::json!({
        "scores": result.scores,
        "count": result.count,
        "average": result.average,
        "trend": result.trend,
    })))
}

// ── Helpers ───────────────────────────────────────────────────────

/// Décode une chaîne base64 (RFC 4648) en bytes bruts.
///
/// Implémentation inline — cohérente avec l'encodeur dans `create_operation.rs`.
/// Évite l'ajout du crate `base64` pour une seule fonction.
fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    const DECODE_TABLE: [u8; 128] = {
        let mut table = [255u8; 128];
        let mut i = 0u8;
        while i < 26 {
            table[(b'A' + i) as usize] = i;
            table[(b'a' + i) as usize] = i + 26;
            i += 1;
        }
        let mut d = 0u8;
        while d < 10 {
            table[(b'0' + d) as usize] = d + 52;
            d += 1;
        }
        table[b'+' as usize] = 62;
        table[b'/' as usize] = 63;
        table
    };

    let input = input.trim();
    let mut result = Vec::with_capacity(input.len() * 3 / 4);
    let bytes: Vec<u8> = input.bytes().filter(|&b| b != b'=').collect();

    for chunk in bytes.chunks(4) {
        let mut buf = [0u32; 4];
        for (i, &b) in chunk.iter().enumerate() {
            if b >= 128 || DECODE_TABLE[b as usize] == 255 {
                return Err(format!("Invalid base64 character: {}", b as char));
            }
            buf[i] = DECODE_TABLE[b as usize] as u32;
        }
        let triple = (buf[0] << 18) | (buf[1] << 12) | (buf[2] << 6) | buf[3];
        result.push(((triple >> 16) & 0xFF) as u8);
        if chunk.len() > 2 {
            result.push(((triple >> 8) & 0xFF) as u8);
        }
        if chunk.len() > 3 {
            result.push((triple & 0xFF) as u8);
        }
    }

    Ok(result)
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// ─── Phase 10C — Handlers Fédérés (/api/v1/repos/:owner/:repo)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// Phase 10D — Forge Sociale (POST /api/v1/repos)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Corps de la requête POST /api/v1/repos.
///
/// 🔒 `owner_id` n'est plus dans le body — il est extrait du JWT.
#[derive(Debug, Deserialize)]
pub struct CreateRepoBody {
    pub name: String,
    pub display_name: String,
    #[serde(default)]
    pub description: Option<String>,
    /// "public" ou "private" (défaut: "public").
    #[serde(default = "default_visibility")]
    pub visibility: String,
}

fn default_visibility() -> String {
    "public".to_string()
}

/// Réponse JSON pour un dépôt créé.
#[derive(Debug, Serialize)]
pub struct RepositoryJson {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub name: String,
    pub display_name: String,
    pub description: Option<String>,
    pub visibility: String,
    pub default_branch: String,
    pub created_at: DateTime<Utc>,
    /// URL Git source (non-null = importé depuis GitHub). Phase 19B.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mirror_source_url: Option<String>,
    /// Timestamp du dernier import miroir. Phase 19B.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mirror_synced_at: Option<DateTime<Utc>>,
    /// UUID du dépôt parent si c'est un fork (Phase 37B).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forked_from_id: Option<Uuid>,
    /// Nombre de forks de ce repo (Phase 37B). Peuplé on-the-fly.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fork_count: Option<u64>,
    /// Handle du propriétaire du repo parent (Phase 37B). Peuplé on-the-fly.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forked_from_owner: Option<String>,
    /// Nom (slug) du repo parent (Phase 37B). Peuplé on-the-fly.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forked_from_name: Option<String>,
    /// Opt-in confidentialité IA : envoi du code à un LLM externe autorisé ?
    pub allow_external_llm: bool,
    /// Phase 43-D — Merge Guards : protection CI active.
    /// **Déprécié** (Phase D1) : `= ci_guard_mode != "off"`.
    pub require_ci_green: bool,
    /// Phase D1 — Mode de la protection CI (`off` | `green_if_present` | `green_required`).
    pub ci_guard_mode: domain::entities::merge_guard::CiGuardMode,
    /// Phase 43-D — Merge Guards : veto du Swarm bloquant.
    pub swarm_veto_blocks: bool,
    /// Phase D2 — Branches protégées contre le push direct.
    pub protected_branches: Vec<String>,
    /// Phase D2 — L'owner peut pousser directement (contournement tracé).
    pub protected_owner_can_push: bool,
    /// Phase 42-pre V2 — Surcharges de routage LLM par tâche (`{}` = routes serveur).
    pub llm_routes: domain::entities::llm_routing::RepoLlmRoutes,
}

impl From<domain::entities::repository::Repository> for RepositoryJson {
    fn from(repo: domain::entities::repository::Repository) -> Self {
        Self {
            id: repo.id,
            owner_id: repo.owner_id,
            name: repo.name,
            display_name: repo.display_name,
            description: repo.description,
            visibility: repo.visibility.as_sql_str().to_string(),
            default_branch: repo.default_branch,
            created_at: repo.created_at,
            mirror_source_url: repo.mirror_source_url,
            mirror_synced_at: repo.mirror_synced_at,
            forked_from_id: repo.forked_from_id,
            fork_count: None,
            forked_from_owner: None,
            forked_from_name: None,
            allow_external_llm: repo.allow_external_llm,
            require_ci_green: repo.merge_guards.require_ci_green(),
            ci_guard_mode: repo.merge_guards.ci_mode,
            swarm_veto_blocks: repo.merge_guards.swarm_veto_blocks,
            protected_branches: repo.branch_protection.patterns.clone(),
            protected_owner_can_push: repo.branch_protection.owner_can_push,
            llm_routes: repo.llm_routes,
        }
    }
}

/// Créer un dépôt — `POST /api/v1/repos`
///
/// 🔒 **Authentification obligatoire** — le `owner_id` est extrait du JWT,
/// jamais du body client (prévient l'usurpation d'identité).
async fn create_repository_handler(
    State(state): State<SharedState>,
    auth: AuthUser,
    Json(body): Json<CreateRepoBody>,
) -> Result<(axum::http::StatusCode, Json<RepositoryJson>), AppError> {
    let owner_id = auth.0.actor_id();

    info!(
        owner_id = %owner_id,
        name = %body.name,
        "REST: CreateRepository reçu (Forge Sociale — Auth)"
    );

    let visibility = Visibility::from_sql_str(&body.visibility).unwrap_or(Visibility::Public);

    let cmd = CreateRepositoryCommand {
        owner_id,
        name: body.name,
        display_name: body.display_name,
        description: body.description,
        visibility,
    };

    let repo = state.create_repository.execute(cmd).await?;

    Ok((
        axum::http::StatusCode::CREATED,
        Json(RepositoryJson::from(repo)),
    ))
}

/// Lister les dépôts d'un acteur — `GET /api/v1/actors/{handle}/repos`
///
/// ## Visibilité (Phase 23)
/// - Si le visiteur est le propriétaire (JWT match) → tous les repos
/// - Sinon (anonyme ou autre utilisateur) → repos publics uniquement
async fn list_repositories_handler(
    State(state): State<SharedState>,
    Path(handle): Path<String>,
    auth: MaybeAuth,
) -> Result<Json<serde_json::Value>, AppError> {
    info!(handle = %handle, "REST: ListRepositories reçu");

    let repos = state.list_repositories.execute(&handle).await?;

    // Phase 23 : filtrer par visibilité selon l'identité du visiteur
    let filtered_repos: Vec<domain::entities::repository::Repository> = match &auth.0 {
        Some(claims) => {
            // Vérifier si le visiteur est le propriétaire
            let is_owner = repos.first().map_or(false, |r| r.owner_id == claims.actor_id());
            if is_owner {
                repos // Propriétaire voit tout
            } else {
                // Phase 25 : si le visiteur est un AI agent, vérifier aussi via parent_id
                let mut visible = Vec::new();
                let actor_id = claims.actor_id();

                // Récupérer l'acteur pour vérifier l'héritage AI
                let parent_id_opt = if let Ok(Some(actor)) = state.actor_repo.find_by_id(&actor_id).await {
                    if actor.is_ai() { actor.parent_id } else { None }
                } else {
                    None
                };

                // Vérifier si le visiteur (ou son parent) est le propriétaire
                let is_parent_owner = parent_id_opt.map_or(false, |pid| {
                    repos.first().map_or(false, |r| r.owner_id == pid)
                });
                if is_parent_owner {
                    let repos_json: Vec<RepositoryJson> =
                        repos.into_iter().map(RepositoryJson::from).collect();
                    let count = repos_json.len();
                    return Ok(Json(serde_json::json!({
                        "owner": handle,
                        "repositories": repos_json,
                        "count": count,
                    })));
                }

                for repo in repos {
                    if repo.is_public() {
                        visible.push(repo);
                    } else if state.repo_repo.is_collaborator(&actor_id, &repo.id).await.unwrap_or(false) {
                        visible.push(repo);
                    } else if let Some(pid) = parent_id_opt {
                        // Phase 25 : héritage RBAC du parent
                        if state.repo_repo.is_collaborator(&pid, &repo.id).await.unwrap_or(false) {
                            visible.push(repo);
                        }
                    }
                }
                visible
            }
        }
        None => {
            // Anonyme : publics uniquement (Option A)
            repos.into_iter().filter(|r| r.is_public()).collect()
        }
    };

    let repos_json: Vec<RepositoryJson> = filtered_repos.into_iter().map(RepositoryJson::from).collect();

    Ok(Json(serde_json::json!({
        "owner": handle,
        "repositories": repos_json,
        "count": repos_json.len(),
    })))
}

/// Détail d'un dépôt — `GET /api/v1/repos/{owner}/{repo}`
///
/// ## Visibilité (Phase 23)
/// Retourne 404 si le repo est privé et que le visiteur n'est pas autorisé.
async fn get_repository_handler(
    State(state): State<SharedState>,
    Path((owner, repo)): Path<(String, String)>,
    auth: MaybeAuth,
) -> Result<Json<RepositoryJson>, AppError> {
    info!(owner = %owner, repo = %repo, "REST: GetRepository reçu");

    let repository = resolve_repo_with_access_check(&state, &owner, &repo, &auth).await?;

    // Phase 37B + 37D : compter les forks (local + distant agrégé)
    let local_forks = state.repo_repo.count_forks(&repository.id).await.unwrap_or(0);
    let remote_forks = state.federation_repo.count_remote_forks(&repository.id).await.unwrap_or(0);
    let fork_count = local_forks + remote_forks as u64;
    let mut json = RepositoryJson::from(repository);
    json.fork_count = Some(fork_count);

    // Phase 37B : résoudre le parent owner/name si c'est un fork
    if let Some(parent_id) = json.forked_from_id {
        if let Ok(Some(parent)) = state.repo_repo.find_by_id(&parent_id).await {
            json.forked_from_name = Some(parent.name.clone());
            if let Ok(Some(parent_actor)) = state.actor_repo.find_by_id(&parent.owner_id).await {
                json.forked_from_owner = Some(parent_actor.handle.clone());
            }
        }
    }

    Ok(Json(json))
}

/// Forker un dépôt — `POST /api/v1/repos/{owner}/{repo}/fork`
///
/// 🔒 **Authentification obligatoire** — le forker_id est extrait du JWT.
/// Crée un clone complet du dépôt source dans le namespace de l'acteur.
///
/// ## Phase 37B — Fork Local (Le Dédoublement)
/// - GitHub-style : même slug que le parent
/// - Garde anti-doublon : un owner ne peut forker qu'une fois le même repo
/// - Rollback PG automatique si le clone VCS échoue
async fn fork_repository_handler(
    State(state): State<SharedState>,
    Path((owner, repo)): Path<(String, String)>,
    auth: AuthUser,
) -> Result<(axum::http::StatusCode, Json<RepositoryJson>), AppError> {
    let forker_id = auth.0.actor_id();

    info!(
        source = %format!("{}/{}", owner, repo),
        forker_id = %forker_id,
        "REST: ForkRepository reçu (Phase 37B)"
    );

    let fork = state
        .fork_repository
        .execute(&owner, &repo, &forker_id)
        .await?;

    Ok((
        axum::http::StatusCode::CREATED,
        Json(RepositoryJson::from(fork)),
    ))
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Paramètres de chemin fédérés : `(owner, repo)`.
#[derive(Debug, Deserialize)]
struct RepoPath {
    owner: String,
    repo: String,
}

/// Paramètres de chemin fédérés avec ID d'opération.
#[derive(Debug, Deserialize)]
struct RepoOperationPath {
    owner: String,
    repo: String,
    id: Uuid,
}

// ── Phase 23 : Garde de visibilité centralisé ─────────────────────────

/// Retourne les UUID d'acteurs dont l'appelant hérite les droits de lecture
/// (lui-même + `parent_id` humain si c'est un Service Account IA — Phase 25).
async fn effective_actor_ids(state: &SharedState, actor_id: Uuid) -> Vec<Uuid> {
    let mut ids = vec![actor_id];
    if let Ok(Some(actor)) = state.actor_repo.find_by_id(&actor_id).await {
        if actor.is_ai() {
            if let Some(parent_id) = actor.parent_id {
                ids.push(parent_id);
            }
        }
    }
    ids
}

/// Vérifie si l'appelant (`MaybeAuth`) a le droit de lecture sur un dépôt donné.
///
/// - Dépôt public → `true`
/// - Dépôt privé → `owner`, collaborateur direct, ou agent IA héritant de son `parent_id` (Phase 25)
pub(crate) async fn can_read_repository(
    repo_repo: &dyn domain::ports::repo_repository::RepoRepository,
    actor_repo: &dyn domain::ports::actor_repository::ActorRepository,
    repository: &domain::entities::repository::Repository,
    auth: &MaybeAuth,
) -> bool {
    // Repo public : accès libre
    if repository.is_public() {
        return true;
    }

    // Repo privé : vérifier l'identité
    let Some(claims) = &auth.0 else {
        return false;
    };

    let actor_id = claims.actor_id();
    if actor_id == repository.owner_id {
        return true; // Propriétaire
    }
    if repo_repo
        .is_collaborator(&actor_id, &repository.id)
        .await
        .unwrap_or(false)
    {
        return true; // Collaborateur
    }

    // Phase 25 : Héritage RBAC — si l'acteur est un AI agent,
    // vérifier les droits de son parent humain.
    if let Ok(Some(actor)) = actor_repo.find_by_id(&actor_id).await {
        if actor.is_ai() {
            if let Some(parent_id) = actor.parent_id {
                if parent_id == repository.owner_id {
                    return true; // Parent est owner
                }
                if repo_repo
                    .is_collaborator(&parent_id, &repository.id)
                    .await
                    .unwrap_or(false)
                {
                    return true; // Parent est collaborateur
                }
            }
        }
    }

    false
}

/// Résout un repo et vérifie l'accès en lecture.
///
/// - Repo public → OK pour tous (même anonyme)
/// - Repo privé → nécessite JWT valide + owner/collaborateur
/// - Non autorisé → 404 (pas 403, pour ne pas révéler l'existence)
pub(crate) async fn resolve_repo_with_access_check(
    state: &SharedState,
    owner: &str,
    repo: &str,
    auth: &MaybeAuth,
) -> Result<domain::entities::repository::Repository, AppError> {
    let repository = state.resolve_repo.execute(owner, repo).await?;

    if can_read_repository(
        state.repo_repo.as_ref(),
        state.actor_repo.as_ref(),
        &repository,
        auth,
    )
    .await
    {
        Ok(repository)
    } else {
        // Non autorisé ou anonyme sur repo privé → 404 (ne pas révéler l'existence)
        Err(AppError::from(DomainError::NotFound {
            entity_type: "Repository",
            id: uuid::Uuid::nil(),
        }))
    }
}

/// Phase S8-Ch1 — Vérifie que l'acteur authentifié détient un rôle écriture
/// effectif sur le dépôt (`owner | maintainer | contributor`, y compris
/// Service Account IA hérité plafonné ; bloque `viewer` et non-collaborateurs).
pub(crate) async fn require_repo_write_access(
    state: &SharedState,
    auth: &AuthUser,
    repository: &domain::entities::repository::Repository,
    action: &str,
) -> Result<(), AppError> {
    let role = application::use_cases::manage_commit_statuses::resolve_effective_repo_role(
        state.actor_repo.as_ref(),
        state.repo_repo.as_ref(),
        &auth.0.actor_id(),
        repository,
    )
    .await?;
    application::use_cases::manage_commit_statuses::check_repo_write_role(
        role.as_deref(),
        action,
    )?;
    Ok(())
}

/// Phase S8-Ch1 — Garde anti-IDOR cross-repo sur un checkpoint ANBU :
/// retourne `NotFound` si le checkpoint est absent ou appartient à un autre dépôt.
pub(crate) fn filter_checkpoint_for_repo(
    checkpoint: Option<domain::entities::anbu_checkpoint::AnbuCheckpoint>,
    repo_id: &Uuid,
    checkpoint_id: &Uuid,
) -> Result<domain::entities::anbu_checkpoint::AnbuCheckpoint, DomainError> {
    match checkpoint {
        Some(cp) if cp.repository_id == *repo_id => Ok(cp),
        _ => Err(DomainError::NotFound {
            entity_type: "Checkpoint",
            id: *checkpoint_id,
        }),
    }
}

/// Créer une opération — `POST /api/v1/repos/:owner/:repo/operations`
async fn federated_create_operation(
    State(state): State<SharedState>,
    Path(path): Path<RepoPath>,
    auth: AuthUser,
    Json(body): Json<CreateOperationBody>,
) -> Result<(axum::http::StatusCode, Json<OperationJson>), AppError> {
    let author_id = auth.0.actor_id();
    info!(
        owner = %path.owner,
        repo = %path.repo,
        author_id = %author_id,
        "REST Fédéré: CreateOperation"
    );

    let maybe_auth = MaybeAuth(Some(auth.0.clone()));
    let repository = resolve_repo_with_access_check(&state, &path.owner, &path.repo, &maybe_auth).await?;
    require_repo_write_access(&state, &auth, &repository, "créer une opération").await?;

    let files: Vec<(String, Vec<u8>)> = body
        .files
        .iter()
        .filter_map(|f| match decode_base64(&f.content_b64) {
            Ok(bytes) => Some((f.path.clone(), bytes)),
            Err(e) => {
                warn!(path = %f.path, error = %e, "⚠️ Décodage base64 échoué — fichier ignoré");
                None
            }
        })
        .collect();

    let cmd = CreateOperationCommand {
        author_id,
        repository_id: repository.id,
        description: body.description,
        parent_ids: body.parent_ids,
        files,
    };

    let result = state.create_operation.execute(cmd).await?;
    Ok((
        axum::http::StatusCode::CREATED,
        Json(OperationJson::from(result.operation)),
    ))
}

/// Lister les opérations — `GET /api/v1/repos/:owner/:repo/operations`
async fn federated_list_operations(
    State(state): State<SharedState>,
    Path(path): Path<RepoPath>,
    Query(params): Query<ListOperationsQuery>,
    auth: MaybeAuth,
) -> Result<Json<serde_json::Value>, AppError> {
    info!(
        owner = %path.owner,
        repo = %path.repo,
        "REST Fédéré: ListOperations"
    );

    let repository = resolve_repo_with_access_check(&state, &path.owner, &path.repo, &auth).await?;

    let operations = if let Some(sha) = params
        .content_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        state
            .operation_repo
            .find_by_content_id(&repository.id, sha)
            .await?
            .into_iter()
            .collect()
    } else {
        let filter = if let Some(author_id) = params.author_id {
            ListFilter::ByAuthor { author_id }
        } else {
            ListFilter::Recent {
                repo_id: repository.id,
                limit: params.limit.unwrap_or(50),
            }
        };
        state.list_operations.execute(filter).await?
    };

    // Phase 17 : total_count absolu via COUNT(*) — indépendant du limit
    let total_count = state.operation_repo.count_by_repo(&repository.id).await.unwrap_or(operations.len() as i64);

    let operations_json: Vec<OperationJson> =
        operations.into_iter().map(OperationJson::from).collect();

    Ok(Json(serde_json::json!({
        "operations": operations_json,
        "count": operations_json.len(),
        "total_count": total_count,
    })))
}

/// Retrouver une opération — `GET /api/v1/repos/:owner/:repo/operations/:id`
async fn federated_get_operation(
    State(state): State<SharedState>,
    Path(path): Path<RepoOperationPath>,
    auth: MaybeAuth,
) -> Result<Json<OperationJson>, AppError> {
    info!(
        owner = %path.owner,
        repo = %path.repo,
        id = %path.id,
        "REST Fédéré: GetOperation"
    );

    let _repository = resolve_repo_with_access_check(&state, &path.owner, &path.repo, &auth).await?;

    let operation = state.get_operation.execute(path.id).await?;
    Ok(Json(OperationJson::from(operation)))
}

/// Récupérer le diff — `GET /api/v1/repos/:owner/:repo/operations/:id/diff`
async fn federated_get_diff(
    State(state): State<SharedState>,
    Path(path): Path<RepoOperationPath>,
    auth: MaybeAuth,
) -> Result<Json<serde_json::Value>, AppError> {
    let _repository = resolve_repo_with_access_check(&state, &path.owner, &path.repo, &auth).await?;

    let result = state.get_operation_diff.execute(path.id).await?;

    Ok(Json(serde_json::json!({
        "operation_id": result.operation_id,
        "content_id": result.content_id,
        "changed_files": result.changed_files,
        "count": result.changed_files.len(),
    })))
}

/// Récupérer les reviews — `GET /api/v1/repos/:owner/:repo/operations/:id/reviews`
async fn federated_get_reviews(
    State(state): State<SharedState>,
    Path(path): Path<RepoOperationPath>,
    auth: MaybeAuth,
) -> Result<Json<serde_json::Value>, AppError> {
    let _repository = resolve_repo_with_access_check(&state, &path.owner, &path.repo, &auth).await?;

    let result = state.get_reviews.execute(path.id).await?;
    let reviews_json: Vec<ReviewJson> = result.reviews.into_iter().map(ReviewJson::from).collect();

    Ok(Json(serde_json::json!({
        "operation_id": path.id,
        "reviews": reviews_json,
        "count": result.count,
    })))
}

/// Récupérer le contenu IPFS — `GET /api/v1/repos/:owner/:repo/operations/:id/ipfs`
async fn federated_get_ipfs(
    State(state): State<SharedState>,
    Path(path): Path<RepoOperationPath>,
    auth: MaybeAuth,
) -> Result<Json<serde_json::Value>, AppError> {
    let _repository = resolve_repo_with_access_check(&state, &path.owner, &path.repo, &auth).await?;

    let result = state.get_ipfs_content.execute(path.id).await?;

    Ok(Json(serde_json::json!({
        "operation_id": result.operation_id,
        "ipfs_cid": result.ipfs_cid,
        "blob_size": result.blob_size,
        "files": result.files,
        "count": result.files.len(),
    })))
}

/// Récupérer les chunks — `GET /api/v1/repos/:owner/:repo/operations/:id/chunks`
async fn federated_get_chunks(
    State(state): State<SharedState>,
    Path(path): Path<RepoOperationPath>,
    Query(params): Query<ChunksQuery>,
    auth: MaybeAuth,
) -> Result<Json<serde_json::Value>, AppError> {
    let _repository = resolve_repo_with_access_check(&state, &path.owner, &path.repo, &auth).await?;

    let filter = match params.file {
        Some(file_path) => ChunkSearchFilter::ByFile {
            operation_id: path.id,
            file_path,
        },
        None => ChunkSearchFilter::ByOperation {
            operation_id: path.id,
        },
    };

    let result = state.search_chunks.execute(filter).await?;
    let chunks_json: Vec<ChunkJson> = result.chunks.into_iter().map(ChunkJson::from).collect();

    Ok(Json(serde_json::json!({
        "operation_id": path.id,
        "chunks": chunks_json,
        "count": result.count,
    })))
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// ─── Phase 17 — Diff Colorisé (line-by-line)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Diff ligne par ligne — `GET /api/v1/repos/:owner/:repo/operations/:id/diff-content`
///
/// Retourne le diff structuré avec hunks, lignes add/remove/context,
/// numéros de ligne et flag too_large pour la protection du DOM.
async fn federated_get_diff_content(
    State(state): State<SharedState>,
    Path(path): Path<RepoOperationPath>,
    auth: MaybeAuth,
) -> Result<Json<serde_json::Value>, AppError> {
    info!(
        owner = %path.owner,
        repo = %path.repo,
        id = %path.id,
        "REST Fédéré: GetDiffContent (Phase 17)"
    );

    let repository = resolve_repo_with_access_check(&state, &path.owner, &path.repo, &auth).await?;

    // Retrouver l'opération pour obtenir le content_id
    let operation = state.get_operation.execute(path.id).await?;

    // Calculer le diff ligne par ligne via le VcsEngine
    let content_id = domain::entities::content_id::ContentId::new(
        operation.content_id.into_inner(),
    );
    let file_diffs = state
        .vcs_engine
        .diff_content(&repository.id, &content_id)
        .await?;

    // Calculer les stats globales
    let total_additions: u32 = file_diffs.iter().map(|f| f.additions).sum();
    let total_deletions: u32 = file_diffs.iter().map(|f| f.deletions).sum();
    let files_changed = file_diffs.len();

    Ok(Json(serde_json::json!({
        "operation_id": path.id,
        "files": file_diffs,
        "stats": {
            "files_changed": files_changed,
            "additions": total_additions,
            "deletions": total_deletions,
        }
    })))
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// ─── Phase 6 — Explorateur de Code (lecture seule)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Paramètres de chemin pour l'explorateur.
#[derive(Debug, Deserialize)]
struct RepoRevPath {
    owner: String,
    repo: String,
    revision: String,
}

/// Query string pour les routes explorer : `?path=src/main.rs`
#[derive(Debug, Deserialize)]
struct ExplorerPathQuery {
    /// Chemin relatif à explorer (défaut : racine "")
    #[serde(default)]
    path: String,
}

/// Encode des bytes en base64 (RFC 4648, sans padding strict requis).
fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::with_capacity((input.len() + 2) / 3 * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        result.push(TABLE[((n >> 18) & 63) as usize] as char);
        result.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            result.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            result.push('=');
        }
        if chunk.len() > 2 {
            result.push(TABLE[(n & 63) as usize] as char);
        } else {
            result.push('=');
        }
    }
    result
}

/// Explorateur unifié — `GET /api/v1/repos/{owner}/{repo}/tree/{*revision}?path=`
///
/// Retourne une réponse JSON discriminante :
/// - `kind: "directory"` → liste des entrées (dossiers + fichiers)
/// - `kind: "file"` → contenu du fichier en base64 + langage Shiki
///
/// Un seul appel suffit au frontend pour décider du composant à afficher.
async fn explorer_tree_handler(
    State(state): State<SharedState>,
    Path(path): Path<RepoRevPath>,
    Query(params): Query<ExplorerPathQuery>,
    auth: MaybeAuth,
) -> Result<Json<serde_json::Value>, AppError> {
    let revision = path.revision.trim_start_matches('/');
    info!(
        owner = %path.owner,
        repo = %path.repo,
        revision = %revision,
        query_path = %params.path,
        "Phase 6: explorer_tree"
    );

    // Phase 23 : check visibilité
    let repository = resolve_repo_with_access_check(&state, &path.owner, &path.repo, &auth).await?;

    let file_path = params.path.trim_matches('/').to_string();

    // 1. Tenter le listing de répertoire
    match state
        .get_tree
        .execute(&path.owner, &path.repo, revision, &file_path)
        .await
    {
        Ok(result) => {
            let entries_json: Vec<serde_json::Value> = result
                .entries
                .iter()
                .map(|e| {
                    serde_json::json!({
                        "name": e.name,
                        "path": e.path,
                        "kind": if e.kind == EntryKind::Directory { "directory" } else { "file" },
                        "size": e.size,
                    })
                })
                .collect();

            // Phase D6-fix2 — Métadonnées du commit pointé par `revision` (lu depuis le VCS)
            // pour que `/tree/<branche>` affiche le vrai commit de la branche même si aucune
            // `Operation` n'existe encore en BDD pour ce SHA (ex. branche héritée d'un fork).
            let head_commit = resolve_revision_head_commit(
                state.vcs_engine.as_ref(),
                &repository.id,
                &result.revision,
            )
            .await;

            return Ok(Json(serde_json::json!({
                "kind": "directory",
                "revision": result.revision,
                "path": result.path,
                "entries": entries_json,
                "count": entries_json.len(),
                "head_commit": head_commit,
            })));
        }
        Err(DomainError::IsFile { .. }) => {
            // 2. C'est un fichier — lire le contenu
            let content = state
                .get_blob
                .execute(&path.owner, &path.repo, revision, &file_path)
                .await?;

            let size = content.len() as u64;
            let content_b64 = encode_base64(&content);
            // Détecter si le contenu est du texte valide UTF-8
            let is_text = std::str::from_utf8(&content).is_ok();
            let language =
                infrastructure::vcs::jujutsu_engine::JujutsuEngine::language_for_path(&file_path);

            return Ok(Json(serde_json::json!({
                "kind": "file",
                "revision": revision,
                "path": file_path,
                "size": size,
                "is_text": is_text,
                "language": language,
                "content_b64": content_b64,
            })));
        }
        Err(e) => return Err(AppError::from(e)),
    }
}

// ── Phase P5 — Route raw sécurisée (images relatives README & téléchargement) ──

/// Plafond de lecture brute (10 Mio) appliqué en streaming via `.take(limit + 1)`.
const MAX_RAW_BLOB_BYTES: u64 = 10 * 1024 * 1024;
const RAW_CSP_STRICT: &str = "default-src 'none'; sandbox";
/// Garde-fou #1 : autorise les `<style>` internes des SVG (Mermaid/Excalidraw/Draw.io)
/// dans `<img>` tout en bloquant strictement scripts et ressources externes.
const RAW_CSP_SVG: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";

/// Politique d'en-têtes HTTP d'un blob servi par `GET …/raw/{*revision}`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RawResponsePolicy {
    content_type: &'static str,
    disposition: String,
    csp: &'static str,
}

/// Décodage pourcent prudent d'une passe (UTF-8 strict ; rejette `%XX` invalide).
fn percent_decode_once(input: &str) -> Result<String, DomainError> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(DomainError::BusinessRule("Encodage URL invalide dans le chemin".into()));
            }
            let hex_str = std::str::from_utf8(&bytes[i + 1..i + 3])
                .map_err(|_| DomainError::BusinessRule("Encodage URL invalide dans le chemin".into()))?;
            let decoded = u8::from_str_radix(hex_str, 16)
                .map_err(|_| DomainError::BusinessRule("Encodage URL invalide dans le chemin".into()))?;
            out.push(decoded);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out)
        .map_err(|_| DomainError::BusinessRule("Chemin UTF-8 invalide après décodage".into()))
}

/// Valide et normalise le paramètre `path` de la route `raw` (défense en profondeur P5).
///
/// Rejette :
/// - chemin vide ;
/// - caractères de contrôle / NUL / backslashes `\` (avant et après décodage pourcent) ;
/// - path-traversal `..` (y compris `%2e%2e` ou double-encodé `%252e%252e`) ;
/// - internals VCS `.jj` / `.git` (insensible à la casse).
fn validate_raw_path(raw: &str) -> Result<String, DomainError> {
    if raw.chars().any(|c| c.is_control() || c == '\\') {
        return Err(DomainError::BusinessRule("Chemin de fichier invalide".into()));
    }

    // Décodage défensif (max 2 passes pour déjouer `%2e%2e` et `%252e%252e` tout en supportant `%20`).
    let mut current = raw.to_string();
    for _ in 0..2 {
        if !current.contains('%') {
            break;
        }
        let next = percent_decode_once(&current)?;
        if next == current {
            break;
        }
        current = next;
    }

    if current.chars().any(|c| c.is_control() || c == '\\') {
        return Err(DomainError::BusinessRule("Chemin de fichier invalide".into()));
    }

    let trimmed = current.trim_matches('/');
    if trimmed.is_empty() {
        return Err(DomainError::BusinessRule("Paramètre 'path' requis".into()));
    }

    let mut clean_segments: Vec<&str> = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(DomainError::BusinessRule(
                "Traversée de répertoire ('..') interdite".into(),
            ));
        }
        if seg.eq_ignore_ascii_case(".jj") || seg.eq_ignore_ascii_case(".git") {
            return Err(DomainError::BusinessRule(
                "Accès aux métadonnées VCS interdit".into(),
            ));
        }
        clean_segments.push(seg);
    }

    if clean_segments.is_empty() {
        return Err(DomainError::BusinessRule("Paramètre 'path' requis".into()));
    }

    Ok(clean_segments.join("/"))
}

/// Nettoie un nom de fichier pour `Content-Disposition` (anti header-injection / CRLF / quotes).
fn sanitize_disposition_filename(path: &str) -> String {
    let base = path.rsplit('/').next().unwrap_or("file");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('.');
    if trimmed.is_empty() {
        "file".to_string()
    } else {
        trimmed.chars().take(120).collect()
    }
}

/// Détermine `Content-Type`, `Content-Disposition` et `Content-Security-Policy`
/// sûrs pour un fichier servi par `raw` (Option 1A + Garde-fou #1) :
/// - Images raster (`png`/`jpg`/`gif`/`webp`/`avif`/`ico`) → `image/*`, `inline`, CSP strict.
/// - `.svg` → `image/svg+xml`, `attachment` (téléchargement si ouvert en onglet, affiché dans `<img>`),
///   CSP `default-src 'none'; style-src 'unsafe-inline'; sandbox`.
/// - HTML / XHTML / XML / JS / CSS / PDF / autres → **jamais** inline exécutable :
///   `application/octet-stream` (ou `text/plain` pour texte sûr hors HTML/XML/JS) + `attachment` + CSP strict.
fn classify_raw_content(path: &str, content: &[u8]) -> RawResponsePolicy {
    let ext = path
        .rsplit('.')
        .next()
        .filter(|_| path.contains('.'))
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let filename = sanitize_disposition_filename(path);

    let raster_mime = match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "avif" => Some("image/avif"),
        "ico" => Some("image/x-icon"),
        _ => None,
    };

    if let Some(mime) = raster_mime {
        return RawResponsePolicy {
            content_type: mime,
            disposition: format!("inline; filename=\"{filename}\""),
            csp: RAW_CSP_STRICT,
        };
    }

    if ext == "svg" {
        return RawResponsePolicy {
            content_type: "image/svg+xml",
            disposition: format!("attachment; filename=\"{filename}\""),
            csp: RAW_CSP_SVG,
        };
    }

    // Tout format actif/navigable (HTML, XHTML, XML, JS, CSS, PDF, SWF, MHTML…) → octet-stream + attachment.
    let active_or_binary_ext = matches!(
        ext.as_str(),
        "html" | "htm" | "xhtml" | "xml" | "xsl" | "xslt" | "svgz"
            | "js" | "mjs" | "cjs" | "css" | "pdf" | "swf" | "mhtml" | "mht" | "wasm"
    );

    let is_plain_text = !active_or_binary_ext
        && !content.contains(&0)
        && std::str::from_utf8(content).is_ok();

    RawResponsePolicy {
        content_type: if is_plain_text {
            "text/plain; charset=utf-8"
        } else {
            "application/octet-stream"
        },
        disposition: format!("attachment; filename=\"{filename}\""),
        csp: RAW_CSP_STRICT,
    }
}

/// Calcule `Cache-Control` : `private, no-store` sur dépôt privé, `immutable` sur SHA-1 public.
fn raw_cache_control(is_public: bool, revision: &str) -> &'static str {
    if !is_public {
        return "private, no-store";
    }
    let is_sha = revision.len() == 40 && revision.chars().all(|c| c.is_ascii_hexdigit());
    if is_sha {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=300"
    }
}

/// Contenu brut sécurisé — `GET /api/v1/repos/{owner}/{repo}/raw/{*revision}?path=`
///
/// Sert les fichiers du dépôt (notamment les images relatives des `README.md`) avec :
/// - contrôle d'accès dépôt privé (`404` aux tiers ; `MaybeAuth` lit désormais le cookie
///   `HttpOnly` `shinobi_jwt` globalement en l'absence d'`Authorization`, Phase P6) ;
/// - plafond streaming 10 Mio (`413`) et `404` sur fichier absent ;
/// - en-têtes anti-XSS (`nosniff`, `CSP: sandbox`, `attachment` sur SVG/HTML/JS/binaires).
async fn explorer_raw_handler(
    State(state): State<SharedState>,
    Path(path): Path<RepoRevPath>,
    Query(params): Query<ExplorerPathQuery>,
    auth: MaybeAuth,
) -> Result<axum::response::Response, AppError> {
    let revision = path.revision.trim_start_matches('/');

    // Contrôle visibilité AVANT validation fine du chemin (un tiers sur dépôt privé obtient toujours 404).
    let repository =
        resolve_repo_with_access_check(&state, &path.owner, &path.repo, &auth).await?;

    let clean_path = validate_raw_path(&params.path)?;

    let content = state
        .get_blob
        .execute_for_repo_limited(&repository.id, revision, &clean_path, MAX_RAW_BLOB_BYTES)
        .await?;

    let policy = classify_raw_content(&clean_path, &content);
    let cache_control = raw_cache_control(repository.is_public(), revision);

    info!(
        owner = %path.owner,
        repo = %path.repo,
        revision = %revision,
        path = %clean_path,
        bytes = content.len(),
        content_type = %policy.content_type,
        "🖼️ Phase P5: explorer_raw servi"
    );

    let mut builder = axum::response::Response::builder()
        .status(axum::http::StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, policy.content_type)
        .header(axum::http::header::CONTENT_DISPOSITION, policy.disposition)
        .header(axum::http::header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(axum::http::header::CONTENT_SECURITY_POLICY, policy.csp)
        .header("cross-origin-resource-policy", "same-origin")
        .header(axum::http::header::REFERRER_POLICY, "no-referrer")
        .header(axum::http::header::CACHE_CONTROL, cache_control);

    if !repository.is_public() {
        builder = builder.header(axum::http::header::VARY, "Cookie, Authorization");
    }

    builder
        .body(axum::body::Body::from(content))
        .map_err(|e| AppError::from(DomainError::Internal(format!("raw response build error: {e}"))))
}

/// Phase D6-fix2 — Résout le SHA et la description du commit pointé par une
/// révision (branche, tag ou SHA-1 40 hex) dans le store VCS (non-fatal).
async fn resolve_revision_head_commit(
    vcs: &dyn domain::ports::vcs_engine::VcsEngine,
    repo_id: &Uuid,
    revision: &str,
) -> Option<serde_json::Value> {
    let sha = if revision.len() == 40 && revision.chars().all(|c| c.is_ascii_hexdigit()) {
        revision.to_string()
    } else {
        let refs = vcs.list_refs(repo_id).await.ok()?;
        refs.into_iter()
            .find(|r| r.name == revision)
            .map(|r| r.target)?
    };

    let description = vcs
        .commit_meta(repo_id, &sha)
        .await
        .ok()
        .flatten()
        .map(|m| m.description.trim().to_string())
        .filter(|d| !d.is_empty());

    Some(serde_json::json!({
        "sha": sha,
        "description": description.unwrap_or_default(),
    }))
}

/// Références — `GET /api/v1/repos/{owner}/{repo}/refs`
///
/// Retourne les branches et tags séparés pour alimenter le BranchSelector.
async fn explorer_refs_handler(
    State(state): State<SharedState>,
    Path((owner, repo)): Path<(String, String)>,
    auth: MaybeAuth,
) -> Result<Json<serde_json::Value>, AppError> {
    info!(owner = %owner, repo = %repo, "Phase 6: explorer_refs");

    // Phase 23 : check visibilité
    let _repository = resolve_repo_with_access_check(&state, &owner, &repo, &auth).await?;

    // Lazy-init : s'assurer que le workspace VCS est chargé en mémoire.
    // init_workspace() est idempotent (re-open si déjà initialisé).
    // Sans ceci, list_refs crashe après un restart serveur si le repo
    // n'a pas encore été accédé via git push/pull/clone.
    state.vcs_engine.init_workspace(&_repository.owner_id, &_repository.id).await?;

    let refs = state.list_refs.execute(&owner, &repo).await?;

    let branches: Vec<serde_json::Value> = refs
        .iter()
        .filter(|r| r.kind == RefKind::Branch)
        .map(|r| serde_json::json!({ "name": r.name, "target": r.target }))
        .collect();

    let tags: Vec<serde_json::Value> = refs
        .iter()
        .filter(|r| r.kind == RefKind::Tag)
        .map(|r| serde_json::json!({ "name": r.name, "target": r.target }))
        .collect();

    Ok(Json(serde_json::json!({
        "branches": branches,
        "tags": tags,
        "total": refs.len(),
    })))
}

// ═══════════════════════════════════════════════════════════════════
//  Phase 15 — Sensei (先生) : Chat IA Streaming (SSE)
// ═══════════════════════════════════════════════════════════════════

/// Corps de la requête `POST /api/v1/sensei/chat`.
#[derive(Debug, Deserialize)]
struct SenseiChatBody {
    /// Question de l'utilisateur.
    query: String,
    /// Chemin du fichier ouvert dans l'explorateur.
    file_path: String,
    /// Contenu du fichier (tronqué à ~3000 chars côté frontend).
    file_content: Option<String>,
    /// Langage du fichier (ex: "rust", "typescript").
    language: Option<String>,
    /// Owner du dépôt (ex: "system").
    owner: String,
    /// Nom du dépôt (ex: "hello-world").
    repo: String,
    /// Historique de la conversation (multi-tour).
    #[serde(default)]
    history: Vec<SenseiHistoryMessage>,
}

/// Message dans l'historique de conversation (sérialisation JSON).
#[derive(Debug, Deserialize)]
struct SenseiHistoryMessage {
    role: String,
    content: String,
}

/// Handler SSE pour l'agent Sensei.
///
/// `POST /api/v1/sensei/chat` → `text/event-stream`
///
/// ## Événements SSE émis
///
/// 1. `data: {"type":"context","sources":[...],"oracle_score":85,"oracle_summary":"...","llm_provider":"ollama","llm_model":"smollm2:1.7b","privacy_mode":"local_fallback"}`
/// 2. `data: {"type":"token","content":"Cette"}`
/// 3. `data: {"type":"token","content":" fonction"}`
/// 4. ... (un événement par token)
/// 5. `data: {"type":"done","model":"qwen2.5-coder:7b","duration_ms":3200}`
///
/// ## Annulation
/// Le client peut fermer la connexion à tout moment (bouton Stop).
/// Le stream se termine proprement grâce au `mpsc::Sender::is_closed()`.
async fn sensei_chat_handler(
    auth: AuthUser,
    State(state): State<SharedState>,
    Json(body): Json<SenseiChatBody>,
) -> Result<Sse<impl futures_util::Stream<Item = Result<Event, std::convert::Infallible>>>, AppError>
{
    info!(
        query = %body.query,
        file_path = %body.file_path,
        owner = %body.owner,
        repo = %body.repo,
        actor_id = %auth.0.actor_id(),
        "Phase 15: sensei_chat SSE"
    );

    // Vérifier que Sensei est disponible.
    let sensei = state.sensei_chat.as_ref().ok_or_else(|| {
        AppError::from(DomainError::Internal(
            "Sensei Agent non disponible — Ollama #2 est désactivé ou inaccessible".to_string(),
        ))
    })?;

    // Convertir les messages de l'historique.
    let history: Vec<ChatMessage> = body
        .history
        .into_iter()
        .map(|m| ChatMessage {
            role: m.role,
            content: m.content,
        })
        .collect();

    // Phase 42 / 42-pre V2 (3A) — Privacy Shield + garde dépôt privé :
    // résout le dépôt en vérifiant les droits de lecture (404 si privé non autorisé).
    let repository = resolve_repo_with_access_check(
        &state,
        &body.owner,
        &body.repo,
        &MaybeAuth(Some(auth.0)),
    )
    .await?;

    // Construire la requête Sensei.
    let request = SenseiChatRequest {
        query: body.query,
        file_path: body.file_path,
        file_content: body.file_content,
        language: body.language,
        owner: body.owner,
        repo: body.repo,
        history,
        repository_id: repository.id,
        allow_external_llm: repository.allow_external_llm,
        llm_route_override: repository
            .llm_routes
            .for_task(domain::entities::llm_routing::LlmTask::Sensei),
    };

    // Exécuter le pipeline Sensei (RAG + Oracle + LLM streaming).
    let (context, rx) = sensei.execute_stream(request).await?;

    // Convertir le Receiver en Stream SSE.
    let context_event = Event::default().data(
        serde_json::to_string(&serde_json::json!({
            "type": "context",
            "sources": context.sources,
            "oracle_score": context.oracle_score,
            "oracle_summary": context.oracle_summary,
            "llm_provider": context.llm_provider,
            "llm_model": context.llm_model,
            "privacy_mode": context.privacy_mode,
        }))
        .unwrap_or_default(),
    );

    // ── Primer SSE : forcer l'envoi immédiat des headers ──────────
    // Ce premier événement "status" oblige Axum à flusher les headers
    // HTTP 200 + Content-Type: text/event-stream instantanément.
    // Le proxy Next.js voit la connexion vivante et attend patiemment
    // que le modèle LLM se charge (~30s cold start).
    let primer_event = Event::default().data(
        serde_json::to_string(&serde_json::json!({
            "type": "status",
            "message": "loading_model"
        }))
        .unwrap_or_default(),
    );

    // Stream : primer → context → tokens LLM.
    let token_stream =
        tokio_stream::wrappers::ReceiverStream::new(rx).map(|chunk| -> Result<Event, std::convert::Infallible> {
            let data = serde_json::to_string(&chunk).unwrap_or_default();
            Ok(Event::default().data(data))
        });

    // Prépendre le primer et le context au stream de tokens.
    let primer_stream = futures_util::stream::once(async move {
        Ok::<Event, std::convert::Infallible>(primer_event)
    });
    let context_stream = futures_util::stream::once(async move {
        Ok::<Event, std::convert::Infallible>(context_event)
    });

    let full_stream = primer_stream.chain(context_stream).chain(token_stream);

    Ok(Sse::new(full_stream).keep_alive(KeepAlive::default()))
}

// ── Sensei Models & Warmup ───────────────────────────────────────────

/// Réponse de GET /api/v1/sensei/models.
#[derive(Debug, Serialize)]
struct SenseiModelsResponse {
    models: Vec<SenseiModelInfo>,
    active: String,
    /// Fournisseur actif (Phase 42-pre — ex: "ollama", "gemini").
    provider: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct SenseiModelInfo {
    name: String,
    /// Taille en octets (0 pour les modèles distants).
    size: u64,
    provider: String,
}

/// Paramètres optionnels de dépôt pour `/api/v1/sensei/models` (Phase 42-pre V2).
#[derive(Debug, Deserialize)]
struct SenseiModelsQuery {
    owner: Option<String>,
    repo: Option<String>,
}

/// Résout le LLM effectif de Sensei : pour `(owner, repo)` si fournis (en
/// appliquant visibilité dépôt privé, `llm_routes` et Privacy Shield), sinon
/// le LLM global configuré sur le serveur.
async fn resolve_sensei_llm_for_repo(
    state: &SharedState,
    auth: &AuthUser,
    owner: Option<&str>,
    repo: Option<&str>,
) -> Result<Option<Arc<dyn domain::ports::llm_service::LlmService>>, AppError> {
    let sensei = state.sensei_chat.as_ref().ok_or_else(|| {
        AppError::from(DomainError::Internal("Sensei non activé".to_string()))
    })?;

    match (owner, repo) {
        (Some(o), Some(r)) if !o.is_empty() && !r.is_empty() => {
            let repository = resolve_repo_with_access_check(
                state,
                o,
                r,
                &MaybeAuth(Some(auth.0.clone())),
            )
            .await?;
            let override_route = repository
                .llm_routes
                .for_task(domain::entities::llm_routing::LlmTask::Sensei);
            match sensei.resolve_llm(repository.allow_external_llm, override_route) {
                application::use_cases::llm_privacy::LlmChoice::Use { llm, .. } => Ok(Some(llm)),
                application::use_cases::llm_privacy::LlmChoice::Denied => Ok(None),
            }
        }
        _ => Ok(Some(sensei.llm().clone())),
    }
}

/// GET /api/v1/sensei/models — Liste les modèles du fournisseur Sensei actif.
///
/// Phase 42-pre : passe par le port `LlmService::list_models()` (Ollama : `/api/tags`,
/// API distantes : modèle configuré).
/// Phase 42-pre V2 : accepte `?owner=&repo=` pour refléter le routage LLM et le
/// Privacy Shield effectifs du dépôt courant (404 si dépôt privé non autorisé).
async fn sensei_models_handler(
    auth: AuthUser,
    State(state): State<SharedState>,
    Query(params): Query<SenseiModelsQuery>,
) -> Result<Json<SenseiModelsResponse>, AppError> {
    let Some(llm) = resolve_sensei_llm_for_repo(
        &state,
        &auth,
        params.owner.as_deref(),
        params.repo.as_deref(),
    )
    .await?
    else {
        return Ok(Json(SenseiModelsResponse {
            models: Vec::new(),
            active: String::new(),
            provider: "denied".to_string(),
        }));
    };

    let models = llm
        .list_models()
        .await
        .map_err(AppError::from)?
        .into_iter()
        .map(|m| SenseiModelInfo {
            name: m.name,
            size: m.size.unwrap_or(0),
            provider: m.provider,
        })
        .collect();

    Ok(Json(SenseiModelsResponse {
        models,
        active: llm.model_name().to_string(),
        provider: llm.provider().to_string(),
    }))
}

/// Corps de POST /api/v1/sensei/warmup.
#[derive(Debug, Deserialize)]
struct SenseiWarmupBody {
    model: String,
    #[serde(default)]
    owner: Option<String>,
    #[serde(default)]
    repo: Option<String>,
}

/// POST /api/v1/sensei/warmup — Pré-charge un modèle (Ollama) ; no-op pour les API distantes.
///
/// Le frontend appelle cette route quand l'utilisateur sélectionne un modèle
/// dans le dropdown. Cela force Ollama à charger le modèle en arrière-plan,
/// éliminant le cold-start (~30s) lors du premier message chat.
async fn sensei_warmup_handler(
    auth: AuthUser,
    State(state): State<SharedState>,
    Json(body): Json<SenseiWarmupBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    let Some(llm) = resolve_sensei_llm_for_repo(
        &state,
        &auth,
        body.owner.as_deref(),
        body.repo.as_deref(),
    )
    .await?
    else {
        return Err(AppError::from(DomainError::Forbidden(
            application::use_cases::sensei_chat::SENSEI_PRIVACY_DENIED.to_string(),
        )));
    };

    info!(model = %body.model, provider = %llm.provider(), "🥷 Sensei — Warmup modèle demandé");

    llm.warmup(&body.model).await.map_err(AppError::from)?;

    info!(model = %body.model, "🥷 Sensei — Modèle prêt ✅");
    Ok(Json(serde_json::json!({
        "status": "ok",
        "model": body.model,
        "provider": llm.provider(),
        "message": "Modèle chargé en RAM"
    })))
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// ── Phase 19B — GitHub Import (Le Pont des Mondes)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Corps de la requête POST /api/v1/repos/import-github.
#[derive(Debug, Deserialize)]
pub struct ImportGitHubBody {
    /// URL du dépôt GitHub (ex: "https://github.com/tokio-rs/tokio").
    pub github_url: String,
    /// Override du nom de repo dans SHINOBI (défaut: nom GitHub).
    #[serde(default)]
    pub name_override: Option<String>,
}

/// Paramètres de query pour GET /api/v1/github/preview.
#[derive(Debug, Deserialize)]
pub struct GitHubPreviewQuery {
    /// URL du dépôt GitHub à prévisualiser.
    pub url: String,
}

/// Importer un dépôt GitHub — `POST /api/v1/repos/import-github`
///
/// Authentifié : nécessite un JWT valide (AuthUser).
/// Le owner_id est extrait automatiquement du token.
async fn import_github_handler(
    auth: crate::rest::auth_middleware::AuthUser,
    State(state): State<SharedState>,
    Json(body): Json<ImportGitHubBody>,
) -> Result<(axum::http::StatusCode, Json<RepositoryJson>), AppError> {
    info!(
        actor_id = %auth.0.actor_id(),
        github_url = %body.github_url,
        "REST: ImportGitHub reçu (Phase 19B — Le Pont des Mondes)"
    );

    let cmd = ImportGitHubRepoCommand {
        owner_id: auth.0.actor_id(),
        github_url: body.github_url,
        name_override: body.name_override,
    };

    let repo = state.import_github_repo.execute(cmd).await?;

    info!(
        repo_id = %repo.id,
        repo_name = %repo.name,
        "REST: Import GitHub terminé avec succès 🌉"
    );

    Ok((
        axum::http::StatusCode::CREATED,
        Json(RepositoryJson::from(repo)),
    ))
}

/// Prévisualiser un dépôt GitHub — `GET /api/v1/github/preview?url=...`
///
/// Authentifié : protège le rate limit GitHub (60 req/h par IP).
async fn github_preview_handler(
    _auth: crate::rest::auth_middleware::AuthUser,
    State(state): State<SharedState>,
    Query(params): Query<GitHubPreviewQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    info!(
        url = %params.url,
        "REST: GitHubPreview reçu (Phase 19B)"
    );

    // Parser l'URL pour extraire owner/repo
    let cleaned = params.url.trim().trim_end_matches('/').trim_end_matches(".git");
    let path = if cleaned.contains("github.com") {
        cleaned.split("github.com").last().unwrap_or("").trim_start_matches('/')
    } else {
        cleaned
    };
    let parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();

    if parts.len() < 2 {
        return Err(AppError::from(DomainError::BusinessRule(format!(
            "URL GitHub invalide: '{}'. Format attendu: https://github.com/owner/repo",
            params.url
        ))));
    }

    let (owner, repo) = (parts[0], parts[1]);

    let info = state
        .github_service
        .fetch_repo_info(owner, repo)
        .await?;

    Ok(Json(serde_json::json!({
        "full_name": info.full_name,
        "name": info.name,
        "description": info.description,
        "clone_url": info.clone_url,
        "default_branch": info.default_branch,
        "stars": info.stars,
        "forks": info.forks,
        "language": info.language,
        "license": info.license,
        "is_private": info.is_private,
    })))
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// ── Phase 20B — Le Clonage Massif (GitHub Bulk Import)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Lister les repos GitHub de l'utilisateur — `GET /api/v1/github/my-repos`
///
/// Authentifié : utilise le github_token stocké de l'acteur connecté.
/// Retourne la liste de repos avec un flag `already_imported`.
async fn list_github_repos_handler(
    auth: crate::rest::auth_middleware::AuthUser,
    State(state): State<SharedState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let actor_id = auth.0.actor_id();
    info!(
        actor_id = %actor_id,
        "REST: ListGitHubRepos (Phase 20B — Le Clonage Massif)"
    );

    let repos = state.list_github_repos.execute(&actor_id).await?;

    Ok(Json(serde_json::json!({
        "repos": repos,
        "count": repos.len(),
    })))
}

/// Corps de la requête POST /api/v1/github/bulk-import.
#[derive(Debug, Deserialize)]
struct BulkImportGitHubBody {
    /// Liste d'URLs GitHub à importer.
    repo_urls: Vec<String>,
}

/// Import massif de repos GitHub — `POST /api/v1/github/bulk-import`
///
/// Authentifié : le owner_id est extrait du JWT.
/// Importe les repos séquentiellement avec status par repo.
async fn bulk_import_github_handler(
    auth: crate::rest::auth_middleware::AuthUser,
    State(state): State<SharedState>,
    Json(body): Json<BulkImportGitHubBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    let actor_id = auth.0.actor_id();
    info!(
        actor_id = %actor_id,
        count = body.repo_urls.len(),
        "REST: BulkImportGitHub (Phase 20B — Le Clonage Massif)"
    );

    let cmd = application::use_cases::bulk_import_github::BulkImportCommand {
        owner_id: actor_id,
        repo_urls: body.repo_urls,
    };

    let result = state.bulk_import_github.execute(cmd).await?;

    Ok(Json(serde_json::json!({
        "results": result.results,
        "imported": result.imported,
        "skipped": result.skipped,
        "failed": result.failed,
        "total": result.results.len(),
    })))
}

// ── Phase 24 — Soft Delete (Corbeille) ────────────────────────────

/// Corps de la requête POST /api/v1/repos/{owner}/{repo}/archive.
#[derive(Debug, Deserialize)]
struct ArchiveRepoBody {
    /// Mot de confirmation tapé par l'utilisateur.
    confirmation_word: String,
    /// Mot de confirmation attendu (généré côté frontend).
    expected_word: String,
}

/// Mettre un dépôt en corbeille — `POST /api/v1/repos/{owner}/{repo}/archive`
///
/// Auth obligatoire (JWT). Seul le propriétaire peut supprimer.
async fn archive_repository_handler(
    auth: crate::rest::auth_middleware::AuthUser,
    State(state): State<SharedState>,
    Path((owner, repo)): Path<(String, String)>,
    Json(body): Json<ArchiveRepoBody>,
) -> Result<axum::http::StatusCode, AppError> {
    info!(
        owner = %owner,
        repo = %repo,
        actor_id = %auth.0.actor_id(),
        "REST: ArchiveRepository (Phase 24 — Soft Delete)"
    );

    let cmd = application::use_cases::delete_repository::SoftDeleteCommand {
        actor_id: auth.0.actor_id(),
        owner,
        repo,
        confirmation_word: body.confirmation_word,
        expected_word: body.expected_word,
    };

    state.delete_repository.execute_soft_delete(cmd).await?;

    Ok(axum::http::StatusCode::NO_CONTENT)
}

/// Restaurer un dépôt depuis la corbeille — `POST /api/v1/repos/{owner}/{repo}/restore`
///
/// Auth obligatoire (JWT). Seul le propriétaire peut restaurer.
async fn restore_repository_handler(
    auth: crate::rest::auth_middleware::AuthUser,
    State(state): State<SharedState>,
    Path((owner, repo)): Path<(String, String)>,
) -> Result<Json<RepositoryJson>, AppError> {
    info!(
        owner = %owner,
        repo = %repo,
        actor_id = %auth.0.actor_id(),
        "REST: RestoreRepository (Phase 24 — Corbeille)"
    );

    let cmd = application::use_cases::delete_repository::RestoreCommand {
        actor_id: auth.0.actor_id(),
        owner,
        repo,
    };

    let repository = state.delete_repository.execute_restore(cmd).await?;
    Ok(Json(RepositoryJson::from(repository)))
}

/// Lister les dépôts en corbeille — `GET /api/v1/actors/{handle}/trash`
///
/// Auth obligatoire (JWT). Retourne les repos soft-deleted du propriétaire
/// avec le temps restant avant purge définitive.
async fn list_trash_handler(
    auth: crate::rest::auth_middleware::AuthUser,
    State(state): State<SharedState>,
    Path(handle): Path<String>,
) -> Result<Json<serde_json::Value>, AppError> {
    info!(
        handle = %handle,
        actor_id = %auth.0.actor_id(),
        "REST: ListTrash (Phase 24 — Corbeille)"
    );

    let repos = state.delete_repository.list_trash(&handle).await?;

    let retention_secs = application::use_cases::purge_trash::TRASH_RETENTION_SECS;

    let trash_json: Vec<serde_json::Value> = repos
        .iter()
        .map(|r| {
            let seconds_left = r.seconds_until_purge(retention_secs).unwrap_or(0);
            serde_json::json!({
                "id": r.id,
                "name": r.name,
                "display_name": r.display_name,
                "description": r.description,
                "visibility": r.visibility.as_sql_str(),
                "deleted_at": r.deleted_at,
                "seconds_until_purge": seconds_left,
            })
        })
        .collect();

    Ok(Json(serde_json::json!({
        "owner": handle,
        "trash": trash_json,
        "count": trash_json.len(),
        "retention_seconds": retention_secs,
    })))
}

// ── Phase 25B — Profil Public Acteur ─────────────────────────────────

/// Profil public d'un acteur — `GET /api/v1/actors/{handle}/profile`
///
/// Retourne les informations publiques d'un acteur (humain ou bot).
/// Pour les bots, inclut le parent_handle.
///
/// ## Phase 37A — Le Visage Public
/// - `MaybeAuth` pour le Vegapunk Tweak (`is_followed_by_current_user`)
/// - `follower_count` : followers fédérés (ActivityPub)
/// - `fediverse_address` : `@handle@domain` pour la découverte Mastodon
/// - `recent_activities` : les 10 dernières activités de l'outbox
///   (filtrées : Create(Repository), Push, Issue uniquement)
async fn actor_profile_handler(
    State(state): State<SharedState>,
    Path(handle): Path<String>,
    auth: MaybeAuth,
) -> Result<Json<serde_json::Value>, AppError> {
    info!(handle = %handle, "REST: GetActorProfile (Phase 37A)");

    // Phase 27-pre : profil spécial pour l'acteur système
    if handle.to_lowercase() == "system" {
        return Ok(Json(serde_json::json!({
            "actor": {
                "id": domain::SYSTEM_ACTOR_ID,
                "handle": "system",
                "display_name": "SHINOBI System",
                "actor_type": "system",
                "bio": "Acteur système interne de la Forge Sociale SHINOBI. Responsable des opérations automatiques, migrations, rattachement des données orphelines et actions fédérées.",
                "avatar_url": null,
                "created_at": null,
            },
            "stats": { "public_repos": 0, "total_repos": 0, "bots_count": 0, "follower_count": 0 },
            "fediverse_address": format!("@system@{}", state.federation_domain),
            "is_followed_by_current_user": false,
            "recent_activities": [],
            "parent": null,
            "is_system": true,
        })));
    }

    // Phase 27-pre : bloquer les autres handles réservés qui n'existent pas
    if domain::entities::actor::is_reserved_handle(&handle) {
        return Err(AppError(DomainError::BusinessRule(
            format!("Le handle '{}' est réservé par le système", handle),
        )));
    }

    let actor = state
        .actor_repo
        .find_by_handle(&handle)
        .await?
        .ok_or_else(|| AppError(DomainError::BusinessRule(
            format!("Acteur '{}' introuvable", handle),
        )))?;

    // Compter les repos publics de cet acteur
    let repos = state.list_repositories.execute(&handle).await.unwrap_or_default();
    let public_repos = repos.iter().filter(|r| r.is_public()).count();

    // Si c'est un bot, récupérer le parent
    let parent_info = if actor.is_ai() {
        if let Some(pid) = actor.parent_id {
            if let Ok(Some(parent)) = state.actor_repo.find_by_id(&pid).await {
                Some(serde_json::json!({
                    "id": parent.id,
                    "handle": parent.handle,
                    "display_name": parent.display_name,
                    "avatar_url": parent.avatar_url,
                }))
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    // Compter les bots si c'est un humain
    let bots_count = if actor.is_human() {
        state.actor_repo.list_service_accounts(&actor.id).await.map(|b| b.len()).unwrap_or(0)
    } else {
        0
    };

    // ── Phase 37A — Enrichissements fédérés ──────────────────────

    // Compteur de followers fédérés
    let follower_count = state
        .federation_repo
        .count_followers(&actor.id)
        .await
        .unwrap_or(0);

    // Adresse Fediverse pour la découverte Mastodon
    let fediverse_address = format!("@{}@{}", actor.handle, state.federation_domain);

    // Vegapunk Tweak : is_followed_by_current_user
    // V1 : toujours false (Follow intra-instance pas implémenté)
    // Future : vérifier si le JWT user suit cet acteur
    let is_followed_by_current_user = false;
    let _ = &auth; // Acknowledge MaybeAuth pour usage futur

    // Timeline d'activités récentes (outbox, filtré)
    // On ne montre que les types intéressants : Push, Create, Update
    let raw_activities = state
        .federation_repo
        .list_activities(&actor.id, 20)
        .await
        .unwrap_or_default();

    let recent_activities: Vec<serde_json::Value> = raw_activities
        .into_iter()
        .filter(|a| {
            matches!(
                a.activity_type.as_str(),
                "Push" | "Create" | "Update" | "Accept"
            )
        })
        .take(10)
        .map(|a| {
            serde_json::json!({
                "type": a.activity_type,
                "object_type": a.object_type,
                "published": a.published_at,
                "object_id": a.object_id,
            })
        })
        .collect();

    // Déterminer si le visiteur est le propriétaire (pour total_repos)
    let is_owner = match &auth.0 {
        Some(claims) => claims.actor_id() == actor.id,
        None => false,
    };

    Ok(Json(serde_json::json!({
        "actor": {
            "id": actor.id,
            "handle": actor.handle,
            "display_name": actor.display_name,
            "actor_type": actor.actor_type,
            "avatar_url": actor.avatar_url,
            "bio": actor.bio,
            "created_at": actor.created_at,
        },
        "stats": {
            "public_repos": public_repos,
            "total_repos": if is_owner { repos.len() } else { public_repos },
            "bots_count": bots_count,
            "follower_count": follower_count,
        },
        "fediverse_address": fediverse_address,
        "is_followed_by_current_user": is_followed_by_current_user,
        "recent_activities": recent_activities,
        "parent": parent_info,
    })))
}

// ── Phase 26A — Merge Requests (Le Katana Croisé) ────────────────────────

/// Référence vers un dépôt source (fork) pour les MR cross-repo (Phase 37E).
#[derive(Debug, Deserialize)]
struct SourceRepoRef {
    pub owner: String,
    pub name: String,
}

/// Requête JSON pour créer une MR.
#[derive(Debug, Deserialize)]
struct CreateMrBody {
    pub title: String,
    pub description: Option<String>,
    pub source_branch: String,
    #[serde(default = "default_target_branch")]
    pub target_branch: String,
    /// Phase 37E — Référence au dépôt source (fork) pour une MR cross-repo.
    /// Si absent, c'est une MR intra-repo classique.
    pub source_repo: Option<SourceRepoRef>,
}

fn default_target_branch() -> String {
    "main".to_string()
}

/// Query params pour filtrer les MR.
#[derive(Debug, Deserialize)]
struct ListMrsQuery {
    pub status: Option<String>,
    #[serde(default = "default_mr_limit")]
    pub limit: usize,
    #[serde(default)]
    pub offset: usize,
}

fn default_mr_limit() -> usize {
    30
}

/// Requête JSON pour reviewer une MR.
#[derive(Debug, Deserialize)]
struct ReviewMrBody {
    pub verdict: String,
    pub body: Option<String>,
}

/// Requête JSON pour merger une MR.
#[derive(Debug, Deserialize)]
struct MergeMrBody {
    #[serde(default = "default_merge_strategy")]
    pub strategy: String,
    /// Phase 43-D — « Merger quand même » (owner uniquement, tracé).
    #[serde(default)]
    pub bypass_guards: bool,
}

fn default_merge_strategy() -> String {
    "fast_forward".to_string()
}

/// Slug résolu `(owner_handle, repo_name)` d'un dépôt visible par l'appelant (Phase P3).
#[derive(Debug, Clone, PartialEq, Eq)]
struct RepoSlug {
    owner: String,
    name: String,
}

/// Résout en lot dédupliqué (`repo_id` et `owner_id -> handle`) les slugs `(owner, name)`
/// des dépôts référencés par des Merge Requests (Phase P3) :
/// - Le dépôt courant déjà autorisé et son propriétaire sont pré-remplis sans requête.
/// - Un dépôt en corbeille (`find_by_id` → `None`) ou privé inaccessible est masqué (`None`).
/// - Chaque `repo_id` et chaque `owner_id` distinct n'est interrogé qu'une seule fois.
async fn resolve_visible_repo_slugs(
    repo_repo: &dyn domain::ports::repo_repository::RepoRepository,
    actor_repo: &dyn domain::ports::actor_repository::ActorRepository,
    current_repo: &domain::entities::repository::Repository,
    current_owner: &str,
    repo_ids: impl IntoIterator<Item = Uuid>,
    auth: &MaybeAuth,
) -> std::collections::HashMap<Uuid, Option<RepoSlug>> {
    let mut slug_cache = std::collections::HashMap::<Uuid, Option<RepoSlug>>::new();
    let mut actor_handle_cache = std::collections::HashMap::<Uuid, Option<String>>::new();

    // Le dépôt courant a déjà passé `resolve_repo_with_access_check` → 0 requête DB.
    slug_cache.insert(
        current_repo.id,
        Some(RepoSlug {
            owner: current_owner.to_string(),
            name: current_repo.name.clone(),
        }),
    );
    actor_handle_cache.insert(current_repo.owner_id, Some(current_owner.to_string()));

    let mut distinct_repo_ids = std::collections::HashSet::<Uuid>::new();
    for id in repo_ids {
        if id != current_repo.id {
            distinct_repo_ids.insert(id);
        }
    }

    for repo_id in distinct_repo_ids {
        let repo_opt = match repo_repo.find_by_id(&repo_id).await {
            Ok(Some(r)) => Some(r),
            Ok(None) => None, // Soft-deleted ou inexistant → masqué proprement
            Err(e) => {
                warn!(
                    repo_id = %repo_id,
                    error = %e,
                    "⚠️ Résolution dépôt cross-repo échouée — slug masqué"
                );
                None
            }
        };

        let resolved = match repo_opt {
            Some(repo) if can_read_repository(repo_repo, actor_repo, &repo, auth).await => {
                let owner_handle = if let Some(cached) = actor_handle_cache.get(&repo.owner_id) {
                    cached.clone()
                } else {
                    let fetched = match actor_repo.find_by_id(&repo.owner_id).await {
                        Ok(Some(actor)) => Some(actor.handle),
                        Ok(None) => None,
                        Err(e) => {
                            warn!(
                                actor_id = %repo.owner_id,
                                error = %e,
                                "⚠️ Résolution owner cross-repo échouée — slug masqué"
                            );
                            None
                        }
                    };
                    actor_handle_cache.insert(repo.owner_id, fetched.clone());
                    fetched
                };
                owner_handle.map(|owner| RepoSlug {
                    owner,
                    name: repo.name,
                })
            }
            // Dépôt en corbeille ou privé inaccessible → null (aucune fuite)
            _ => None,
        };

        slug_cache.insert(repo_id, resolved);
    }

    slug_cache
}

/// Sérialise un élément de la liste `/mrs` avec ses slugs cible & source résolus (Phase P3).
fn serialize_mr_list_item(
    mr: &domain::entities::merge_request::MergeRequest,
    slugs: &std::collections::HashMap<Uuid, Option<RepoSlug>>,
) -> serde_json::Value {
    let target = slugs.get(&mr.repository_id).and_then(|s| s.as_ref());
    let source = mr
        .source_repository_id
        .and_then(|id| slugs.get(&id).and_then(|s| s.as_ref()));

    serde_json::json!({
        "id": mr.id,
        "repository_id": mr.repository_id,
        "number": mr.number,
        "title": mr.title,
        "source_branch": mr.source_branch,
        "target_branch": mr.target_branch,
        "status": mr.status,
        "author_id": mr.author_id,
        "created_at": mr.created_at,
        "updated_at": mr.updated_at,
        "source_repository_id": mr.source_repository_id,
        "cross_repo": mr.is_cross_repo(),
        "target_owner": target.map(|s| s.owner.as_str()),
        "target_repo": target.map(|s| s.name.as_str()),
        "source_owner": source.map(|s| s.owner.as_str()),
        "source_repo": source.map(|s| s.name.as_str()),
    })
}

/// `POST /api/v1/repos/{owner}/{repo}/mrs` — Créer une MR (intra-repo ou cross-repo).
async fn create_mr_handler(
    auth: crate::rest::auth_middleware::AuthUser,
    State(state): State<SharedState>,
    Path((owner, repo)): Path<(String, String)>,
    Json(body): Json<CreateMrBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    let maybe_auth = MaybeAuth(Some(auth.0.clone()));
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &maybe_auth).await?;

    // Phase 37E — Dispatcher selon le type de MR
    let mr = if let Some(source) = body.source_repo {
        // Cross-repo MR (fork → parent)
        let cmd = application::use_cases::create_cross_repo_mr::CreateCrossRepoMrCommand {
            author_id: auth.0.actor_id(),
            source_owner: source.owner,
            source_repo: source.name,
            target_repository_id: repo_entity.id,
            title: body.title,
            description: body.description,
            source_branch: body.source_branch,
            target_branch: body.target_branch,
        };
        state.create_cross_repo_mr.execute(cmd).await?
    } else {
        // Intra-repo MR (comportement classique Phase 26A)
        let cmd = application::use_cases::create_mr::CreateMrCommand {
            author_id: auth.0.actor_id(),
            repository_id: repo_entity.id,
            title: body.title,
            description: body.description,
            source_branch: body.source_branch,
            target_branch: body.target_branch,
        };
        state.create_mr.execute(cmd).await?
    };

    Ok(Json(serde_json::json!({
        "id": mr.id,
        "repository_id": mr.repository_id,
        "number": mr.number,
        "title": mr.title,
        "description": mr.description,
        "source_branch": mr.source_branch,
        "target_branch": mr.target_branch,
        "status": mr.status,
        "author_id": mr.author_id,
        "created_at": mr.created_at,
        "source_repository_id": mr.source_repository_id,
        "cross_repo": mr.is_cross_repo(),
    })))
}

/// `GET /api/v1/repos/{owner}/{repo}/mrs` — Lister les MR.
async fn list_mrs_handler(
    State(state): State<SharedState>,
    Path((owner, repo)): Path<(String, String)>,
    auth: MaybeAuth,
    Query(query): Query<ListMrsQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &auth).await?;

    let status = query.status.as_deref().and_then(domain::MrStatus::from_sql_str);

    let (mrs, total) = state
        .list_mrs
        .execute(&repo_entity.id, status, query.limit, query.offset)
        .await?;

    // Phase P3 — Résolution dédupliquée des slugs cible/source (visibilité & soft-delete sûrs)
    let referenced_ids = mrs
        .iter()
        .flat_map(|mr| std::iter::once(mr.repository_id).chain(mr.source_repository_id));
    let slugs = resolve_visible_repo_slugs(
        state.repo_repo.as_ref(),
        state.actor_repo.as_ref(),
        &repo_entity,
        &owner,
        referenced_ids,
        &auth,
    )
    .await;

    let items: Vec<serde_json::Value> = mrs
        .iter()
        .map(|mr| serialize_mr_list_item(mr, &slugs))
        .collect();

    Ok(Json(serde_json::json!({
        "repository_id": repo_entity.id,
        "items": items,
        "total": total,
    })))
}

/// `GET /api/v1/repos/{owner}/{repo}/mrs/{number}` — Détail d'une MR.
async fn get_mr_handler(
    State(state): State<SharedState>,
    Path((owner, repo, number)): Path<(String, String, i32)>,
    auth: MaybeAuth,
) -> Result<Json<serde_json::Value>, AppError> {
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &auth).await?;

    let detail = state.get_mr.execute(&repo_entity.id, number).await?;
    let mr = &detail.mr;

    // Phase P3 — Résoudre les slugs cible/source (source masqué si fork privé inaccessible ou en corbeille)
    let slugs = resolve_visible_repo_slugs(
        state.repo_repo.as_ref(),
        state.actor_repo.as_ref(),
        &repo_entity,
        &owner,
        std::iter::once(mr.repository_id).chain(mr.source_repository_id),
        &auth,
    )
    .await;
    let target_slug = slugs.get(&mr.repository_id).and_then(|s| s.as_ref());
    let source_slug = mr
        .source_repository_id
        .and_then(|id| slugs.get(&id).and_then(|s| s.as_ref()));

    // Résoudre les actor UUIDs en handles lisibles (cohérence avec get_issue_handler)
    let mut actor_ids = std::collections::HashSet::new();
    actor_ids.insert(mr.author_id);
    if let Some(aid) = mr.merged_by { actor_ids.insert(aid); }
    for r in &detail.reviews { actor_ids.insert(r.reviewer_id); }
    for e in &detail.events { actor_ids.insert(e.actor_id); }

    let mut handle_map = std::collections::HashMap::<uuid::Uuid, String>::new();
    for aid in &actor_ids {
        if let Ok(Some(actor)) = state.actor_repo.find_by_id(aid).await {
            handle_map.insert(*aid, actor.handle);
        }
    }

    let reviews: Vec<serde_json::Value> = detail
        .reviews
        .into_iter()
        .map(|r| {
            let handle = handle_map.get(&r.reviewer_id).cloned().unwrap_or_else(|| r.reviewer_id.to_string()[..8].to_string());
            serde_json::json!({
                "id": r.id,
                "reviewer_id": r.reviewer_id,
                "reviewer_handle": handle,
                "verdict": r.verdict,
                "body": r.body,
                // Phase 43 — review signée par un juge du Swarm (badge bot)
                "swarm_run_id": r.swarm_run_id,
                "created_at": r.created_at,
            })
        })
        .collect();

    let events: Vec<serde_json::Value> = detail
        .events
        .into_iter()
        .map(|e| {
            let handle = handle_map.get(&e.actor_id).cloned().unwrap_or_else(|| e.actor_id.to_string()[..8].to_string());
            serde_json::json!({
                "id": e.id,
                "actor_id": e.actor_id,
                "actor_handle": handle,
                "event_type": e.event_type.as_sql_str(),
                "payload": e.payload,
                "created_at": e.created_at,
            })
        })
        .collect();

    let author_handle = handle_map.get(&mr.author_id).cloned().unwrap_or_else(|| mr.author_id.to_string()[..8].to_string());

    // P1 fix — Extraire les mentions validées (AST-aware) pour le frontend.
    let mut all_text = String::new();
    if let Some(desc) = &mr.description {
        all_text.push_str(desc);
        all_text.push('\n');
    }
    let raw_mentions = extract_mentions(&all_text);
    let handle_values: std::collections::HashSet<&str> = handle_map.values().map(|s| s.as_str()).collect();
    let validated_mentions: Vec<String> = raw_mentions
        .into_iter()
        .filter_map(|m| {
            if m.is_remote() {
                Some(m.raw)
            } else if handle_values.contains(m.local_handle.as_str()) {
                Some(m.local_handle)
            } else {
                None
            }
        })
        .collect();

    Ok(Json(serde_json::json!({
        "id": mr.id,
        "repository_id": mr.repository_id,
        "number": mr.number,
        "title": mr.title,
        "description": mr.description,
        "source_branch": mr.source_branch,
        "target_branch": mr.target_branch,
        "status": mr.status,
        "author_id": mr.author_id,
        "author_handle": author_handle,
        "merged_by": mr.merged_by,
        "merged_at": mr.merged_at,
        "closed_at": mr.closed_at,
        "created_at": mr.created_at,
        "updated_at": mr.updated_at,
        "source_repository_id": mr.source_repository_id,
        "cross_repo": mr.is_cross_repo(),
        "target_owner": target_slug.map(|s| s.owner.as_str()),
        "target_repo": target_slug.map(|s| s.name.as_str()),
        "source_owner": source_slug.map(|s| s.owner.as_str()),
        "source_repo": source_slug.map(|s| s.name.as_str()),
        "has_conflicts": detail.has_conflicts,
        "reviews": reviews,
        "events": events,
        "mentions": validated_mentions,
    })))
}

/// `POST /api/v1/repos/{owner}/{repo}/mrs/{number}/reviews` — Reviewer une MR.
async fn review_mr_handler(
    auth: crate::rest::auth_middleware::AuthUser,
    State(state): State<SharedState>,
    Path((owner, repo, number)): Path<(String, String, i32)>,
    Json(body): Json<ReviewMrBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    let maybe_auth = MaybeAuth(Some(auth.0.clone()));
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &maybe_auth).await?;

    // Phase 43 — `comment` est réservé aux juges du Swarm.
    let verdict = domain::MrVerdict::from_sql_str(&body.verdict)
        .filter(|v| *v != domain::MrVerdict::Comment)
        .ok_or_else(|| {
            DomainError::BusinessRule(format!(
                "Verdict invalide: '{}'. Attendu: 'approve' ou 'changes_requested'",
                body.verdict
            ))
        })?;

    let cmd = application::use_cases::review_mr::ReviewMrCommand {
        reviewer_id: auth.0.actor_id(),
        repository_id: repo_entity.id,
        mr_number: number,
        verdict,
        body: body.body,
    };

    let review = state.review_mr.execute(cmd).await?;

    // ── Phase 37E-UI : Notification à l'auteur de la MR ──────────
    // Fire-and-forget — on notifie l'auteur qu'une review a été soumise.
    {
        let mr_repo = Arc::clone(&state.mr_repo);
        let actor_repo = Arc::clone(&state.actor_repo);
        let notification_repo = Arc::clone(&state.notification_repo);
        let reviewer_id = auth.0.actor_id();
        let repo_id = repo_entity.id;
        let repo_name = repo_entity.name.clone();
        let repo_owner_id = repo_entity.owner_id;
        let mr_number = number;
        let verdict_str = body.verdict.clone();

        tokio::spawn(async move {
            // Retrouver la MR pour avoir l'auteur
            let mr = match mr_repo.find_by_repo_and_number(&repo_id, mr_number).await {
                Ok(Some(mr)) => mr,
                _ => return,
            };

            // Ne pas notifier si le reviewer est l'auteur
            if mr.author_id == reviewer_id {
                return;
            }

            let reviewer_handle = match actor_repo.find_by_id(&reviewer_id).await {
                Ok(Some(a)) => a.handle,
                _ => "someone".to_string(),
            };
            let owner_handle = match actor_repo.find_by_id(&repo_owner_id).await {
                Ok(Some(a)) => a.handle,
                _ => "unknown".to_string(),
            };

            let notif = domain::entities::notification::Notification::new(
                mr.author_id,
                reviewer_id,
                domain::entities::notification::NotificationType::ReviewReceived,
                domain::entities::notification::TargetType::MergeRequest,
                mr.id,
                Some(mr_number),
                repo_id,
                owner_handle,
                repo_name,
                format!(
                    "{} {} your MR #{}",
                    reviewer_handle,
                    if verdict_str == "approve" { "approved" } else { "requested changes on" },
                    mr_number
                ),
            );
            if let Err(e) = notification_repo.save(&notif).await {
                tracing::warn!("⚠️ Notification ReviewReceived error: {e}");
            }
        });
    }

    Ok(Json(serde_json::json!({
        "id": review.id,
        "mr_id": review.mr_id,
        "reviewer_id": review.reviewer_id,
        "verdict": review.verdict,
        "body": review.body,
        "created_at": review.created_at,
    })))
}

/// `POST /api/v1/repos/{owner}/{repo}/mrs/{number}/merge` — Merger une MR.
async fn merge_mr_handler(
    auth: crate::rest::auth_middleware::AuthUser,
    State(state): State<SharedState>,
    Path((owner, repo, number)): Path<(String, String, i32)>,
    Json(body): Json<MergeMrBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    let maybe_auth = MaybeAuth(Some(auth.0.clone()));
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &maybe_auth).await?;

    let strategy = match body.strategy.as_str() {
        "fast_forward" => domain::MergeStrategy::FastForward,
        "squash" => domain::MergeStrategy::Squash,
        other => {
            return Err(AppError(DomainError::BusinessRule(format!(
                "Stratégie de merge invalide: '{}'. Attendu: 'fast_forward' ou 'squash'",
                other
            ))));
        }
    };

    let cmd = application::use_cases::merge_mr::MergeMrCommand {
        actor_id: auth.0.actor_id(),
        repository_id: repo_entity.id,
        mr_number: number,
        strategy,
        bypass_guards: body.bypass_guards,
    };

    let result = state.merge_mr.execute(cmd).await?;

    // ── Phase 37E-UI : Notification à l'auteur de la MR mergée ───
    {
        let mr_repo = Arc::clone(&state.mr_repo);
        let actor_repo = Arc::clone(&state.actor_repo);
        let notification_repo = Arc::clone(&state.notification_repo);
        let merger_id = auth.0.actor_id();
        let repo_id = repo_entity.id;
        let repo_name = repo_entity.name.clone();
        let repo_owner_id = repo_entity.owner_id;
        let mr_number = number;

        tokio::spawn(async move {
            let mr = match mr_repo.find_by_repo_and_number(&repo_id, mr_number).await {
                Ok(Some(mr)) => mr,
                _ => return,
            };

            // Ne pas notifier si le merger est l'auteur
            if mr.author_id == merger_id {
                return;
            }

            let merger_handle = match actor_repo.find_by_id(&merger_id).await {
                Ok(Some(a)) => a.handle,
                _ => "someone".to_string(),
            };
            let owner_handle = match actor_repo.find_by_id(&repo_owner_id).await {
                Ok(Some(a)) => a.handle,
                _ => "unknown".to_string(),
            };

            let notif = domain::entities::notification::Notification::new(
                mr.author_id,
                merger_id,
                domain::entities::notification::NotificationType::MrMerged,
                domain::entities::notification::TargetType::MergeRequest,
                mr.id,
                Some(mr_number),
                repo_id,
                owner_handle,
                repo_name,
                format!("{} merged your MR #{}", merger_handle, mr_number),
            );
            if let Err(e) = notification_repo.save(&notif).await {
                tracing::warn!("⚠️ Notification MrMerged error: {e}");
            }
        });
    }

    Ok(Json(serde_json::json!({
        "merge_commit_id": result.merge_commit_id,
        "status": "merged",
    })))
}

/// `POST /api/v1/repos/{owner}/{repo}/mrs/{number}/close` — Fermer une MR.
async fn close_mr_handler(
    auth: crate::rest::auth_middleware::AuthUser,
    State(state): State<SharedState>,
    Path((owner, repo, number)): Path<(String, String, i32)>,
) -> Result<Json<serde_json::Value>, AppError> {
    let maybe_auth = MaybeAuth(Some(auth.0.clone()));
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &maybe_auth).await?;
    let actor_id = auth.0.actor_id();

    state
        .close_mr
        .execute(&actor_id, &repo_entity.id, number)
        .await?;

    Ok(Json(serde_json::json!({
        "status": "closed",
    })))
}

/// `GET /api/v1/repos/{owner}/{repo}/mrs/{number}/diff` — Diff d'une MR.
async fn mr_diff_handler(
    State(state): State<SharedState>,
    Path((owner, repo, number)): Path<(String, String, i32)>,
    auth: MaybeAuth,
) -> Result<Json<serde_json::Value>, AppError> {
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &auth).await?;

    let files = state.mr_diff.execute(&repo_entity.id, number).await?;

    let files_json: Vec<serde_json::Value> = files
        .into_iter()
        .map(|f| {
            serde_json::json!({
                "path": f.path,
                "status": f.status,
                "hunks": f.hunks,
                "additions": f.additions,
                "deletions": f.deletions,
                "too_large": f.too_large,
            })
        })
        .collect();

    Ok(Json(serde_json::json!({
        "files": files_json,
        "total_files": files_json.len(),
    })))
}

/// Query params pour le pré-diff entre branches.
#[derive(Debug, Deserialize)]
struct DiffBetweenQuery {
    pub source: String,
    pub target: String,
}

/// `GET /api/v1/repos/{owner}/{repo}/diff-between?source=X&target=Y`
///
/// Calcule le diff merge-base entre deux branches AVANT création d'une MR.
/// Utilisé par le formulaire "New MR" pour prévisualiser les changements.
async fn diff_between_handler(
    State(state): State<SharedState>,
    Path((owner, repo)): Path<(String, String)>,
    auth: MaybeAuth,
    Query(query): Query<DiffBetweenQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &auth).await?;

    let files = state
        .vcs_engine
        .diff_merge_base(&repo_entity.id, &query.source, &query.target)
        .await?;

    let files_json: Vec<serde_json::Value> = files
        .into_iter()
        .map(|f| {
            serde_json::json!({
                "path": f.path,
                "status": f.status,
                "hunks": f.hunks,
                "additions": f.additions,
                "deletions": f.deletions,
                "too_large": f.too_large,
            })
        })
        .collect();

    Ok(Json(serde_json::json!({
        "files": files_json,
        "total_files": files_json.len(),
    })))
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// ─── Phase 28C — ANBU Checkpoint Handlers (Multipart)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

/// Métadonnées JSON envoyées dans le champ `metadata` du multipart.
/// Parsé en premier avant les fichiers artifacts.
#[derive(Debug, Deserialize)]
struct CheckpointMetadata {
    /// UUID du checkpoint (provient du CLI local).
    id: Uuid,
    /// Agent IA source (ex: "antigravity").
    agent: String,
    /// Session ID de l'agent.
    session_id: String,
    /// Message utilisateur.
    #[serde(default)]
    message: Option<String>,
    /// Référence jj/git.
    #[serde(default)]
    commit_id: Option<String>,
}

/// Créer un checkpoint ANBU — `POST /api/v1/repos/{owner}/{repo}/checkpoints`
///
/// 🔒 Authentification obligatoire (PAT ou JWT).
///
/// ## Protocole Multipart (Phase 28C)
///
/// Le payload `multipart/form-data` est structuré ainsi :
/// 1. **Champ `metadata`** — JSON contenant id, agent, session_id, message, commit_id
/// 2. **Champs `artifact_N`** — Fichiers binaires avec filename dans Content-Disposition
///
/// Le serveur parse d'abord les métadonnées, puis itère sur les fichiers
/// pour les stocker sur IPFS via le use case CreateCheckpoint.
async fn create_checkpoint_handler(
    State(state): State<SharedState>,
    Path((owner, repo)): Path<(String, String)>,
    auth: AuthUser,
    mut multipart: Multipart,
) -> Result<(axum::http::StatusCode, Json<serde_json::Value>), AppError> {
    let actor_id = auth.0.actor_id();

    // Fail-fast AVANT le tout premier `multipart.next_field().await` (Garde-fou #3, 250 Mo) :
    // 1. Visibilité dépôt privé (404 si non autorisé)
    // 2. Droit d'écriture effectif (403 si non-collaborateur ou viewer)
    let maybe_auth = MaybeAuth(Some(auth.0.clone()));
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &maybe_auth).await?;
    require_repo_write_access(&state, &auth, &repo_entity, "créer un checkpoint ANBU").await?;

    // 1. Parser le multipart : métadonnées d'abord, puis artifacts
    let mut metadata: Option<CheckpointMetadata> = None;
    let mut artifacts: Vec<(String, Vec<u8>)> = Vec::new();

    while let Some(field) = multipart.next_field().await.map_err(|e| {
        AppError::from(DomainError::BusinessRule(format!("Multipart read error: {e}")))
    })? {
        let field_name = field.name().unwrap_or("").to_string();

        if field_name == "metadata" {
            // Champ métadonnées : parse JSON
            let text = field.text().await.map_err(|e| {
                AppError::from(DomainError::BusinessRule(format!(
                    "Failed to read metadata field: {e}"
                )))
            })?;
            let meta: CheckpointMetadata = serde_json::from_str(&text).map_err(|e| {
                AppError::from(DomainError::BusinessRule(format!(
                    "Invalid metadata JSON: {e}"
                )))
            })?;
            metadata = Some(meta);
        } else if field_name.starts_with("artifact_") {
            // Champ artifact : lire le contenu binaire
            let filename = field
                .file_name()
                .unwrap_or("unknown")
                .to_string();
            let data = field.bytes().await.map_err(|e| {
                AppError::from(DomainError::BusinessRule(format!(
                    "Failed to read artifact {filename}: {e}"
                )))
            })?;
            artifacts.push((filename, data.to_vec()));
        } else {
            warn!(field = %field_name, "ANBU: Unknown multipart field — ignored");
        }
    }

    // 2. Valider que les métadonnées ont été reçues
    let meta = metadata.ok_or_else(|| {
        AppError::from(DomainError::BusinessRule(
            "Missing 'metadata' field in multipart body".to_string(),
        ))
    })?;

    info!(
        owner = %owner,
        repo = %repo,
        checkpoint_id = %meta.id,
        agent = %meta.agent,
        artifact_count = artifacts.len(),
        "REST: ANBU CreateCheckpoint reçu (Multipart)"
    );

    // 3. Créer le checkpoint via le use case
    let cmd = application::use_cases::create_checkpoint::CreateCheckpointCommand {
        id: meta.id,
        repository_id: repo_entity.id,
        actor_id,
        agent: meta.agent,
        session_id: meta.session_id,
        message: meta.message,
        commit_id: meta.commit_id,
        artifacts,
    };

    let checkpoint = state.create_checkpoint.execute(cmd).await?;

    Ok((
        axum::http::StatusCode::CREATED,
        Json(serde_json::json!({
            "id": checkpoint.id,
            "ipfs_cid": checkpoint.ipfs_cid,
            "artifact_count": checkpoint.artifact_count,
            "total_size": checkpoint.total_size,
            "created_at": checkpoint.created_at,
        })),
    ))
}

/// Lister les checkpoints ANBU — `GET /api/v1/repos/{owner}/{repo}/checkpoints`
async fn list_checkpoints_handler(
    State(state): State<SharedState>,
    Path((owner, repo)): Path<(String, String)>,
    auth: MaybeAuth,
) -> Result<Json<serde_json::Value>, AppError> {
    info!(owner = %owner, repo = %repo, "REST: ANBU ListCheckpoints reçu");

    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &auth).await?;

    let checkpoints = state
        .list_checkpoints
        .execute(&repo_entity.id, 50)
        .await?;

    let checkpoints_json: Vec<serde_json::Value> = checkpoints
        .into_iter()
        .map(|cp| {
            serde_json::json!({
                "id": cp.id,
                "agent": cp.agent,
                "session_id": cp.session_id,
                "message": cp.message,
                "commit_id": cp.commit_id,
                "ipfs_cid": cp.ipfs_cid,
                "artifact_count": cp.artifact_count,
                "total_size": cp.total_size,
                "created_at": cp.created_at,
            })
        })
        .collect();

    Ok(Json(serde_json::json!({
        "owner": owner,
        "repo": repo,
        "checkpoints": checkpoints_json,
        "count": checkpoints_json.len(),
    })))
}

/// Détail d'un checkpoint ANBU — `GET /api/v1/repos/{owner}/{repo}/checkpoints/{id}`
async fn get_checkpoint_handler(
    State(state): State<SharedState>,
    Path((owner, repo, checkpoint_id)): Path<(String, String, Uuid)>,
    auth: MaybeAuth,
) -> Result<Json<serde_json::Value>, AppError> {
    info!(
        owner = %owner,
        repo = %repo,
        checkpoint_id = %checkpoint_id,
        "REST: ANBU GetCheckpoint reçu"
    );

    // Vérifier l'accès au repo puis l'appartenance du checkpoint à ce dépôt (anti-IDOR)
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &auth).await?;

    let checkpoint = filter_checkpoint_for_repo(
        state.list_checkpoints.find(&checkpoint_id).await?,
        &repo_entity.id,
        &checkpoint_id,
    )?;

    Ok(Json(serde_json::json!({
        "id": checkpoint.id,
        "agent": checkpoint.agent,
        "session_id": checkpoint.session_id,
        "message": checkpoint.message,
        "commit_id": checkpoint.commit_id,
        "ipfs_cid": checkpoint.ipfs_cid,
        "artifact_count": checkpoint.artifact_count,
        "total_size": checkpoint.total_size,
        "created_at": checkpoint.created_at,
    })))
}

// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━
// ── Phase 33 — Issues/Tickets (Le Parchemin des Doléances)
// ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━

#[derive(Debug, Deserialize)]
struct ListIssuesQuery {
    status: Option<String>,
    #[serde(default = "default_issues_limit")]
    limit: usize,
    #[serde(default)]
    offset: usize,
}
fn default_issues_limit() -> usize { 30 }

/// `GET /api/v1/repos/{owner}/{repo}/issues` — Liste des issues.
async fn list_issues_handler(
    State(state): State<SharedState>,
    Path((owner, repo)): Path<(String, String)>,
    Query(query): Query<ListIssuesQuery>,
    auth: MaybeAuth,
) -> Result<Json<serde_json::Value>, AppError> {
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &auth).await?;
    let status = query.status.as_deref().and_then(domain::IssueStatus::from_sql_str);
    let (issues, total) = state.list_issues.execute(&repo_entity.id, status, query.limit, query.offset).await?;
    let items: Vec<serde_json::Value> = issues.into_iter().map(|i| {
        serde_json::json!({
            "id": i.id, "number": i.number, "title": i.title,
            "status": i.status, "author_id": i.author_id,
            "assignee_id": i.assignee_id,
            "created_at": i.created_at, "updated_at": i.updated_at,
        })
    }).collect();
    Ok(Json(serde_json::json!({ "items": items, "total": total })))
}

#[derive(Debug, Deserialize)]
struct CreateIssueBody {
    title: String,
    body: Option<String>,
    #[serde(default)]
    label_ids: Vec<Uuid>,
}

/// `POST /api/v1/repos/{owner}/{repo}/issues` — Créer une issue.
async fn create_issue_handler(
    auth: AuthUser,
    State(state): State<SharedState>,
    Path((owner, repo)): Path<(String, String)>,
    Json(body): Json<CreateIssueBody>,
) -> Result<(axum::http::StatusCode, Json<serde_json::Value>), AppError> {
    let maybe_auth = MaybeAuth(Some(auth.0.clone()));
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &maybe_auth).await?;
    let cmd = application::use_cases::create_issue::CreateIssueCommand {
        author_id: auth.0.actor_id(),
        repository_id: repo_entity.id,
        title: body.title,
        body: body.body,
        label_ids: body.label_ids,
    };
    let issue = state.create_issue.execute(cmd).await?;
    Ok((axum::http::StatusCode::CREATED, Json(serde_json::json!({
        "id": issue.id, "number": issue.number, "title": issue.title,
        "status": issue.status, "created_at": issue.created_at,
    }))))
}

/// `GET /api/v1/repos/{owner}/{repo}/issues/{number}` — Détail d'une issue.
async fn get_issue_handler(
    State(state): State<SharedState>,
    Path((owner, repo, number)): Path<(String, String, i32)>,
    auth: MaybeAuth,
) -> Result<Json<serde_json::Value>, AppError> {
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &auth).await?;
    let detail = state.get_issue.execute(&repo_entity.id, number).await?;
    let i = &detail.issue;

    // Phase 37C — Résoudre les actor UUIDs en handles lisibles
    let mut actor_ids = std::collections::HashSet::new();
    actor_ids.insert(i.author_id);
    if let Some(aid) = i.assignee_id { actor_ids.insert(aid); }
    if let Some(aid) = i.closed_by { actor_ids.insert(aid); }
    for c in &detail.comments { actor_ids.insert(c.author_id); }
    for e in &detail.events { actor_ids.insert(e.actor_id); }

    let mut handle_map = std::collections::HashMap::<uuid::Uuid, String>::new();
    for aid in &actor_ids {
        if let Ok(Some(actor)) = state.actor_repo.find_by_id(aid).await {
            handle_map.insert(*aid, actor.handle);
        }
    }

    let comments: Vec<serde_json::Value> = detail.comments.into_iter().map(|c| {
        let handle = handle_map.get(&c.author_id).cloned().unwrap_or_else(|| c.author_id.to_string()[..8].to_string());
        serde_json::json!({
            "id": c.id, "author_id": c.author_id, "author_handle": handle,
            "body": c.body,
            "created_at": c.created_at, "updated_at": c.updated_at,
        })
    }).collect();
    let events: Vec<serde_json::Value> = detail.events.into_iter().map(|e| {
        let handle = handle_map.get(&e.actor_id).cloned().unwrap_or_else(|| e.actor_id.to_string()[..8].to_string());
        serde_json::json!({
            "id": e.id, "actor_id": e.actor_id, "actor_handle": handle,
            "event_type": e.event_type.as_sql_str(),
            "payload": e.payload, "created_at": e.created_at,
        })
    }).collect();
    let labels: Vec<serde_json::Value> = detail.labels.into_iter().map(|l| {
        serde_json::json!({
            "id": l.id, "name": l.name, "color": l.color, "description": l.description,
        })
    }).collect();

    let author_handle = handle_map.get(&i.author_id).cloned().unwrap_or_else(|| i.author_id.to_string()[..8].to_string());

    // P1 fix — Extraire les mentions validées (AST-aware) pour le frontend.
    // Le frontend ne linkifiera QUE les handles présents dans cette liste.
    // Combine : handles locaux confirmés par handle_map + handles fédérés bruts.
    let mut all_text = String::new();
    if let Some(body) = &i.body {
        all_text.push_str(body);
        all_text.push('\n');
    }
    for c in &comments {
        if let Some(body) = c.get("body").and_then(|v| v.as_str()) {
            all_text.push_str(body);
            all_text.push('\n');
        }
    }
    let raw_mentions = extract_mentions(&all_text);
    let handle_values: std::collections::HashSet<&str> = handle_map.values().map(|s| s.as_str()).collect();
    let validated_mentions: Vec<String> = raw_mentions
        .into_iter()
        .filter_map(|m| {
            if m.is_remote() {
                // Mention fédérée — inclure le raw complet (ex: "alice@mastodon.social")
                Some(m.raw)
            } else if handle_values.contains(m.local_handle.as_str()) {
                // Mention locale — confirmée par la BDD
                Some(m.local_handle)
            } else {
                // Handle local inconnu — on ne le linkifie pas
                None
            }
        })
        .collect();

    Ok(Json(serde_json::json!({
        "id": i.id, "number": i.number, "title": i.title, "body": i.body,
        "status": i.status, "author_id": i.author_id, "author_handle": author_handle,
        "assignee_id": i.assignee_id,
        "closed_by": i.closed_by, "closed_at": i.closed_at,
        "created_at": i.created_at, "updated_at": i.updated_at,
        "comments": comments, "events": events, "labels": labels,
        "mentions": validated_mentions,
    })))
}

/// `POST /api/v1/repos/{owner}/{repo}/issues/{number}/close`
async fn close_issue_handler(
    auth: AuthUser, State(state): State<SharedState>,
    Path((owner, repo, number)): Path<(String, String, i32)>,
) -> Result<Json<serde_json::Value>, AppError> {
    let maybe_auth = MaybeAuth(Some(auth.0.clone()));
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &maybe_auth).await?;
    state.close_issue.close(&auth.0.actor_id(), &repo_entity.id, number).await?;
    Ok(Json(serde_json::json!({ "status": "closed" })))
}

/// `POST /api/v1/repos/{owner}/{repo}/issues/{number}/reopen`
async fn reopen_issue_handler(
    auth: AuthUser, State(state): State<SharedState>,
    Path((owner, repo, number)): Path<(String, String, i32)>,
) -> Result<Json<serde_json::Value>, AppError> {
    let maybe_auth = MaybeAuth(Some(auth.0.clone()));
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &maybe_auth).await?;
    state.close_issue.reopen(&auth.0.actor_id(), &repo_entity.id, number).await?;
    Ok(Json(serde_json::json!({ "status": "open" })))
}

#[derive(Debug, Deserialize)]
struct CommentIssueBody { body: String }

/// `POST /api/v1/repos/{owner}/{repo}/issues/{number}/comments`
async fn comment_issue_handler(
    auth: AuthUser, State(state): State<SharedState>,
    Path((owner, repo, number)): Path<(String, String, i32)>,
    Json(body): Json<CommentIssueBody>,
) -> Result<(axum::http::StatusCode, Json<serde_json::Value>), AppError> {
    let maybe_auth = MaybeAuth(Some(auth.0.clone()));
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &maybe_auth).await?;
    let cmd = application::use_cases::comment_issue::CommentIssueCommand {
        author_id: auth.0.actor_id(),
        repository_id: repo_entity.id,
        issue_number: number,
        body: body.body,
    };
    let comment = state.comment_issue.execute(cmd).await?;
    Ok((axum::http::StatusCode::CREATED, Json(serde_json::json!({
        "id": comment.id, "author_id": comment.author_id, "body": comment.body,
        "created_at": comment.created_at,
    }))))
}

#[derive(Debug, Deserialize)]
struct UpdateIssueBody {
    title: Option<String>,
    body: Option<Option<String>>,
}

/// `POST /api/v1/repos/{owner}/{repo}/issues/{number}/update`
async fn update_issue_handler(
    auth: AuthUser, State(state): State<SharedState>,
    Path((owner, repo, number)): Path<(String, String, i32)>,
    Json(body): Json<UpdateIssueBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    let maybe_auth = MaybeAuth(Some(auth.0.clone()));
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &maybe_auth).await?;
    let cmd = application::use_cases::update_issue::UpdateIssueCommand {
        actor_id: auth.0.actor_id(),
        repository_id: repo_entity.id,
        issue_number: number,
        title: body.title,
        body: body.body,
    };
    state.update_issue.execute(cmd).await?;
    Ok(Json(serde_json::json!({ "status": "updated" })))
}

/// `GET /api/v1/repos/{owner}/{repo}/labels`
async fn list_labels_handler(
    State(state): State<SharedState>,
    Path((owner, repo)): Path<(String, String)>,
    auth: MaybeAuth,
) -> Result<Json<serde_json::Value>, AppError> {
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &auth).await?;
    let labels = state.manage_labels.list_labels(&repo_entity.id).await?;
    let items: Vec<serde_json::Value> = labels.into_iter().map(|l| {
        serde_json::json!({ "id": l.id, "name": l.name, "color": l.color, "description": l.description })
    }).collect();
    Ok(Json(serde_json::json!({ "labels": items })))
}

#[derive(Debug, Deserialize)]
struct CreateLabelBody { name: String, color: String, description: Option<String> }

/// `POST /api/v1/repos/{owner}/{repo}/labels`
async fn create_label_handler(
    auth: AuthUser, State(state): State<SharedState>,
    Path((owner, repo)): Path<(String, String)>,
    Json(body): Json<CreateLabelBody>,
) -> Result<(axum::http::StatusCode, Json<serde_json::Value>), AppError> {
    let maybe_auth = MaybeAuth(Some(auth.0.clone()));
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &maybe_auth).await?;
    let label = state.manage_labels.create_label(&auth.0.actor_id(), &repo_entity.id, body.name, body.color, body.description).await?;
    Ok((axum::http::StatusCode::CREATED, Json(serde_json::json!({
        "id": label.id, "name": label.name, "color": label.color,
    }))))
}

/// `DELETE /api/v1/repos/{owner}/{repo}/labels/{label_id}`
async fn delete_label_handler(
    auth: AuthUser, State(state): State<SharedState>,
    Path((owner, repo, label_id)): Path<(String, String, Uuid)>,
) -> Result<Json<serde_json::Value>, AppError> {
    let maybe_auth = MaybeAuth(Some(auth.0.clone()));
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &maybe_auth).await?;
    state.manage_labels.delete_label(&auth.0.actor_id(), &repo_entity.id, &label_id).await?;
    Ok(Json(serde_json::json!({ "status": "deleted" })))
}

#[derive(Debug, Deserialize)]
struct AddLabelBody { label_id: Uuid }

/// `POST /api/v1/repos/{owner}/{repo}/issues/{number}/labels`
async fn add_issue_label_handler(
    auth: AuthUser, State(state): State<SharedState>,
    Path((owner, repo, number)): Path<(String, String, i32)>,
    Json(body): Json<AddLabelBody>,
) -> Result<Json<serde_json::Value>, AppError> {
    let maybe_auth = MaybeAuth(Some(auth.0.clone()));
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &maybe_auth).await?;
    state.manage_labels.add_label(&auth.0.actor_id(), &repo_entity.id, number, &body.label_id).await?;
    Ok(Json(serde_json::json!({ "status": "label_added" })))
}

/// `DELETE /api/v1/repos/{owner}/{repo}/issues/{number}/labels/{label_id}`
async fn remove_issue_label_handler(
    auth: AuthUser, State(state): State<SharedState>,
    Path((owner, repo, number, label_id)): Path<(String, String, i32, Uuid)>,
) -> Result<Json<serde_json::Value>, AppError> {
    let maybe_auth = MaybeAuth(Some(auth.0.clone()));
    let repo_entity = resolve_repo_with_access_check(&state, &owner, &repo, &maybe_auth).await?;
    state.manage_labels.remove_label(&auth.0.actor_id(), &repo_entity.id, number, &label_id).await?;
    Ok(Json(serde_json::json!({ "status": "label_removed" })))
}

// ══════════════════════════════════════════════════════════════════════
// Phase 38 — Notifications (Le Carillon) 🔔
// ══════════════════════════════════════════════════════════════════════

#[derive(Debug, Deserialize)]
struct NotificationsQuery {
    limit: Option<i64>,
    offset: Option<i64>,
}

/// `GET /api/v1/notifications` — Liste paginée des notifications.
async fn list_notifications_handler(
    auth: AuthUser,
    State(state): State<SharedState>,
    Query(q): Query<NotificationsQuery>,
) -> Result<Json<serde_json::Value>, AppError> {
    let actor_id = auth.0.actor_id();
    let limit = q.limit.unwrap_or(20).min(100);
    let offset = q.offset.unwrap_or(0);

    let (notifications, total) = state
        .notification_repo
        .list_for_recipient(&actor_id, limit, offset)
        .await?;

    let unread = state.notification_repo.count_unread(&actor_id).await?;

    // Resolve actor handles for each notification
    let mut items = Vec::with_capacity(notifications.len());
    for n in &notifications {
        let actor_handle = match state.actor_repo.find_by_id(&n.actor_id).await {
            Ok(Some(actor)) => Some(actor.handle),
            _ => None,
        };
        items.push(serde_json::json!({
            "id": n.id,
            "actor_id": n.actor_id,
            "actor_handle": actor_handle,
            "notification_type": n.notification_type,
            "target_type": n.target_type,
            "target_id": n.target_id,
            "target_number": n.target_number,
            "repository_owner": n.repository_owner,
            "repository_name": n.repository_name,
            "message": n.message,
            "read": n.read,
            "read_at": n.read_at,
            "created_at": n.created_at,
        }));
    }

    Ok(Json(serde_json::json!({
        "notifications": items,
        "total": total,
        "unread_count": unread,
    })))
}

/// `GET /api/v1/notifications/unread-count` — Compteur non-lu (léger, pour badge).
async fn unread_count_handler(
    auth: AuthUser,
    State(state): State<SharedState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let count = state
        .notification_repo
        .count_unread(&auth.0.actor_id())
        .await?;

    Ok(Json(serde_json::json!({ "unread_count": count })))
}

/// `PATCH /api/v1/notifications/{id}/read` — Marquer une notification comme lue.
async fn mark_read_handler(
    auth: AuthUser,
    State(state): State<SharedState>,
    Path(id): Path<Uuid>,
) -> Result<Json<serde_json::Value>, AppError> {
    state
        .notification_repo
        .mark_read(&id, &auth.0.actor_id())
        .await?;

    Ok(Json(serde_json::json!({ "status": "read" })))
}

/// `PATCH /api/v1/notifications/read-all` — Marquer toutes comme lues.
async fn mark_all_read_handler(
    auth: AuthUser,
    State(state): State<SharedState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let updated = state
        .notification_repo
        .mark_all_read(&auth.0.actor_id())
        .await?;

    Ok(Json(serde_json::json!({ "status": "all_read", "updated": updated })))
}

// ══════════════════════════════════════════════════════════════════════
// Tests unitaires — Phase P3 (résolution slugs cross-repo & visibilité)
// ══════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use domain::entities::actor::{Actor, ActorType};
    use domain::entities::merge_request::MergeRequest;
    use domain::entities::repository::Repository;
    use domain::entities::session::AuthClaims;
    use domain::ports::actor_repository::{ActorRepository, PatInfo};
    use domain::ports::repo_repository::RepoRepository;
    use std::collections::{HashMap, HashSet};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct StubRepoRepo {
        repos: HashMap<Uuid, Repository>,
        collaborators: HashSet<(Uuid, Uuid)>,
        find_by_id_calls: AtomicUsize,
    }

    impl StubRepoRepo {
        fn new(repos: Vec<Repository>, collaborators: Vec<(Uuid, Uuid)>) -> Self {
            Self {
                repos: repos.into_iter().map(|r| (r.id, r)).collect(),
                collaborators: collaborators.into_iter().collect(),
                find_by_id_calls: AtomicUsize::new(0),
            }
        }
    }

    #[async_trait]
    impl RepoRepository for StubRepoRepo {
        async fn save(&self, _repo: &Repository) -> Result<(), DomainError> {
            unimplemented!()
        }
        async fn find_by_id(&self, id: &Uuid) -> Result<Option<Repository>, DomainError> {
            self.find_by_id_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.repos.get(id).cloned())
        }
        async fn find_by_owner_and_name(&self, _o: &Uuid, _n: &str) -> Result<Option<Repository>, DomainError> {
            unimplemented!()
        }
        async fn list_by_owner(&self, _o: &Uuid) -> Result<Vec<Repository>, DomainError> {
            unimplemented!()
        }
        async fn list_public(&self, _limit: usize) -> Result<Vec<Repository>, DomainError> {
            unimplemented!()
        }
        async fn add_collaborator(&self, _a: &Uuid, _r: &Uuid, _role: &str) -> Result<(), DomainError> {
            unimplemented!()
        }
        async fn is_collaborator(&self, actor_id: &Uuid, repo_id: &Uuid) -> Result<bool, DomainError> {
            Ok(self.collaborators.contains(&(*actor_id, *repo_id)))
        }
        async fn get_role(&self, _a: &Uuid, _r: &Uuid) -> Result<Option<String>, DomainError> {
            Ok(None)
        }
        async fn update_mirror_synced_at(&self, _r: &Uuid) -> Result<(), DomainError> {
            unimplemented!()
        }
        async fn soft_delete(&self, _r: &Uuid) -> Result<bool, DomainError> {
            unimplemented!()
        }
        async fn restore(&self, _r: &Uuid) -> Result<bool, DomainError> {
            unimplemented!()
        }
        async fn hard_delete(&self, _r: &Uuid) -> Result<bool, DomainError> {
            unimplemented!()
        }
        async fn list_deleted_by_owner(&self, _o: &Uuid) -> Result<Vec<Repository>, DomainError> {
            unimplemented!()
        }
        async fn list_expired_trash(&self, _s: i64) -> Result<Vec<Repository>, DomainError> {
            unimplemented!()
        }
        async fn count_forks(&self, _r: &Uuid) -> Result<u64, DomainError> {
            unimplemented!()
        }
        async fn find_fork_by_owner(&self, _o: &Uuid, _s: &Uuid) -> Result<Option<Repository>, DomainError> {
            unimplemented!()
        }
    }

    struct StubActorRepo {
        actors: HashMap<Uuid, Actor>,
        find_by_id_calls: AtomicUsize,
    }

    impl StubActorRepo {
        fn new(actors: Vec<Actor>) -> Self {
            Self {
                actors: actors.into_iter().map(|a| (a.id, a)).collect(),
                find_by_id_calls: AtomicUsize::new(0),
            }
        }
    }

    #[async_trait]
    impl ActorRepository for StubActorRepo {
        async fn save(&self, _actor: &Actor) -> Result<(), DomainError> {
            unimplemented!()
        }
        async fn find_by_id(&self, id: &Uuid) -> Result<Option<Actor>, DomainError> {
            self.find_by_id_calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.actors.get(id).cloned())
        }
        async fn find_by_handle(&self, _h: &str) -> Result<Option<Actor>, DomainError> {
            unimplemented!()
        }
        async fn find_by_email(&self, _e: &str) -> Result<Option<Actor>, DomainError> {
            unimplemented!()
        }
        async fn save_credential(&self, _a: &Uuid, _t: &str, _h: &str, _e: Option<&str>, _l: Option<&str>) -> Result<(), DomainError> {
            unimplemented!()
        }
        async fn find_credential_hash(&self, _a: &Uuid, _t: &str) -> Result<Option<String>, DomainError> {
            unimplemented!()
        }
        async fn find_all_credential_hashes(&self, _a: &Uuid, _t: &str) -> Result<Vec<String>, DomainError> {
            unimplemented!()
        }
        async fn find_actor_by_credential_hash(&self, _h: &str, _t: &str) -> Result<Option<Actor>, DomainError> {
            unimplemented!()
        }
        async fn find_by_github_id(&self, _g: i64) -> Result<Option<Actor>, DomainError> {
            unimplemented!()
        }
        async fn update_github_id(&self, _a: &Uuid, _g: i64) -> Result<(), DomainError> {
            unimplemented!()
        }
        async fn update_github_token(&self, _a: &Uuid, _t: &str) -> Result<(), DomainError> {
            unimplemented!()
        }
        async fn get_github_token(&self, _a: &Uuid) -> Result<Option<String>, DomainError> {
            unimplemented!()
        }
        async fn list_pats(&self, _a: &Uuid) -> Result<Vec<PatInfo>, DomainError> {
            unimplemented!()
        }
        async fn list_service_accounts(&self, _p: &Uuid) -> Result<Vec<Actor>, DomainError> {
            unimplemented!()
        }
        async fn delete_service_account(&self, _b: &Uuid) -> Result<bool, DomainError> {
            unimplemented!()
        }
    }

    #[tokio::test]
    async fn resolve_visible_repo_slugs_deduplicates_repos_and_owners_without_n_plus_one() {
        let naruto = Actor::new("naruto", "Naruto", ActorType::Human);
        let ymclash = Actor::new("ymclash", "YmClash", ActorType::Human);

        let parent = Repository::new(naruto.id, "kunai-calc", "Kunai Calc");
        let mut fork_a = Repository::new(ymclash.id, "kunai-calc", "Kunai Calc Fork A");
        fork_a.forked_from_id = Some(parent.id);
        let mut fork_b = Repository::new(ymclash.id, "kunai-calc-2", "Kunai Calc Fork B");
        fork_b.forked_from_id = Some(parent.id);

        let repo_repo = StubRepoRepo::new(vec![parent.clone(), fork_a.clone(), fork_b.clone()], vec![]);
        let actor_repo = StubActorRepo::new(vec![naruto.clone(), ymclash.clone()]);

        // 5 références (doublons de parent + 2 forks du même owner ymclash)
        let ids = vec![parent.id, fork_a.id, fork_a.id, fork_b.id, parent.id, fork_a.id];
        let slugs = resolve_visible_repo_slugs(
            &repo_repo,
            &actor_repo,
            &parent,
            "naruto",
            ids,
            &MaybeAuth(None),
        )
        .await;

        assert_eq!(
            slugs.get(&parent.id).and_then(|s| s.as_ref()),
            Some(&RepoSlug { owner: "naruto".into(), name: "kunai-calc".into() })
        );
        assert_eq!(
            slugs.get(&fork_a.id).and_then(|s| s.as_ref()),
            Some(&RepoSlug { owner: "ymclash".into(), name: "kunai-calc".into() })
        );
        assert_eq!(
            slugs.get(&fork_b.id).and_then(|s| s.as_ref()),
            Some(&RepoSlug { owner: "ymclash".into(), name: "kunai-calc-2".into() })
        );
        // 0 requête pour le dépôt courant ; 1 seule requête par repo externe distinct (fork_a, fork_b)
        assert_eq!(repo_repo.find_by_id_calls.load(Ordering::SeqCst), 2);
        // 0 requête pour naruto (pré-rempli) ; 1 seule requête pour ymclash malgré 2 forks
        assert_eq!(actor_repo.find_by_id_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn resolve_visible_repo_slugs_masks_soft_deleted_and_inaccessible_private_repos() {
        let naruto = Actor::new("naruto", "Naruto", ActorType::Human);
        let ymclash = Actor::new("ymclash", "YmClash", ActorType::Human);
        let naruto_bot = Actor::new_service_account("naruto-ci", "Naruto CI", naruto.id);

        let mut private_parent = Repository::new(naruto.id, "bankai", "Bankai");
        private_parent.visibility = Visibility::Private;

        let mut public_fork = Repository::new(ymclash.id, "bankai", "Bankai Fork");
        public_fork.forked_from_id = Some(private_parent.id);

        let deleted_repo_id = Uuid::new_v4();

        let repo_repo = StubRepoRepo::new(
            vec![private_parent.clone(), public_fork.clone()],
            vec![],
        );
        let actor_repo = StubActorRepo::new(vec![naruto.clone(), ymclash.clone(), naruto_bot.clone()]);

        // 1. Anonyme ou tiers (ymclash) sur le fork public → parent privé + repo soft-deleted masqués (None)
        for viewer in [
            MaybeAuth(None),
            MaybeAuth(Some(AuthClaims::new(ymclash.id, "ymclash".into(), ActorType::Human, 3600))),
        ] {
            let slugs = resolve_visible_repo_slugs(
                &repo_repo,
                &actor_repo,
                &public_fork,
                "ymclash",
                [private_parent.id, deleted_repo_id],
                &viewer,
            )
            .await;

            assert_eq!(slugs.get(&private_parent.id), Some(&None));
            assert_eq!(slugs.get(&deleted_repo_id), Some(&None));
            assert_eq!(
                slugs.get(&public_fork.id).and_then(|s| s.as_ref()),
                Some(&RepoSlug { owner: "ymclash".into(), name: "bankai".into() })
            );
        }

        // 2. Owner du parent privé (naruto) et son Service Account (héritage Phase 25) → parent résolu
        for viewer in [
            MaybeAuth(Some(AuthClaims::new(naruto.id, "naruto".into(), ActorType::Human, 3600))),
            MaybeAuth(Some(AuthClaims::new(naruto_bot.id, "naruto-ci".into(), ActorType::AiAgent, 3600))),
        ] {
            let slugs = resolve_visible_repo_slugs(
                &repo_repo,
                &actor_repo,
                &public_fork,
                "ymclash",
                [private_parent.id, deleted_repo_id],
                &viewer,
            )
            .await;

            assert_eq!(
                slugs.get(&private_parent.id).and_then(|s| s.as_ref()),
                Some(&RepoSlug { owner: "naruto".into(), name: "bankai".into() })
            );
            assert_eq!(slugs.get(&deleted_repo_id), Some(&None));
        }
    }

    #[test]
    fn serialize_mr_list_item_includes_cross_repo_slugs_and_null_when_masked() {
        let parent_id = Uuid::new_v4();
        let fork_id = Uuid::new_v4();
        let author_id = Uuid::new_v4();

        let mr = MergeRequest::new_cross_repo(
            parent_id,
            fork_id,
            author_id,
            16,
            "Cross-repo MR".into(),
            None,
            "feat/d6".into(),
            "main".into(),
        );

        let mut slugs = HashMap::new();
        slugs.insert(parent_id, Some(RepoSlug { owner: "naruto".into(), name: "kunai-calc".into() }));
        slugs.insert(fork_id, None); // fork en corbeille ou privé inaccessible

        let json = serialize_mr_list_item(&mr, &slugs);
        assert_eq!(json["repository_id"], serde_json::json!(parent_id));
        assert_eq!(json["source_repository_id"], serde_json::json!(fork_id));
        assert_eq!(json["cross_repo"], serde_json::json!(true));
        assert_eq!(json["target_owner"], serde_json::json!("naruto"));
        assert_eq!(json["target_repo"], serde_json::json!("kunai-calc"));
        assert!(json["source_owner"].is_null());
        assert!(json["source_repo"].is_null());
    }

    // ── Tests Phase P5 — Route raw sécurisée ─────────────────────────

    #[test]
    fn validate_raw_path_blocks_traversal_percent_encoding_backslashes_and_vcs_internals() {
        assert_eq!(validate_raw_path("docs/schema.png").unwrap(), "docs/schema.png");
        assert_eq!(validate_raw_path("/docs/./my%20logo.png").unwrap(), "docs/my logo.png");
        assert_eq!(validate_raw_path("README.md").unwrap(), "README.md");

        for bad in [
            "",
            "/",
            "../secret.txt",
            "docs/../../secret.txt",
            "%2e%2e/secret.txt",
            "docs/%2e%2e/secret.txt",
            "%252e%252e/secret.txt",
            "docs\\logo.png",
            "docs%5clogo.png",
            ".jj/repo/store/git/config",
            "sub/.JJ/op_heads",
            ".git/HEAD",
            "docs/a%00b.png",
            "docs/a\nb.png",
            "docs/%ZZinvalid.png",
        ] {
            assert!(
                validate_raw_path(bad).is_err(),
                "path '{bad}' should be rejected"
            );
        }
    }

    #[test]
    fn classify_raw_content_enforces_anti_xss_headers_for_raster_svg_html_and_text() {
        // Images raster → inline + CSP strict
        let png = classify_raw_content("docs/arch.png", b"\x89PNG\r\n\x1a\n");
        assert_eq!(png.content_type, "image/png");
        assert_eq!(png.disposition, "inline; filename=\"arch.png\"");
        assert_eq!(png.csp, RAW_CSP_STRICT);

        // SVG (Option 1A + Garde-fou #1) → image/svg+xml + attachment + style-src 'unsafe-inline'; sandbox
        let svg = classify_raw_content("docs/diagram.svg", b"<svg><style>.a{fill:red}</style></svg>");
        assert_eq!(svg.content_type, "image/svg+xml");
        assert_eq!(svg.disposition, "attachment; filename=\"diagram.svg\"");
        assert_eq!(svg.csp, RAW_CSP_SVG);
        assert!(svg.csp.contains("style-src 'unsafe-inline'"));
        assert!(svg.csp.contains("sandbox"));

        // HTML & JS → JAMAIS inline exécutable
        for (path, body) in [
            ("evil.html", b"<script>alert(1)</script>".as_slice()),
            ("page.htm", b"<html></html>".as_slice()),
            ("payload.js", b"alert(1)".as_slice()),
            ("doc.xml", b"<?xml version='1.0'?>".as_slice()),
            ("file.pdf", b"%PDF-1.7".as_slice()),
        ] {
            let policy = classify_raw_content(path, body);
            assert_eq!(policy.content_type, "application/octet-stream", "{path}");
            assert!(policy.disposition.starts_with("attachment;"), "{path}");
            assert_eq!(policy.csp, RAW_CSP_STRICT, "{path}");
        }

        // Texte simple UTF-8 → text/plain + attachment + CSP strict
        let txt = classify_raw_content("notes/readme.txt", b"hello shinobi");
        assert_eq!(txt.content_type, "text/plain; charset=utf-8");
        assert_eq!(txt.disposition, "attachment; filename=\"readme.txt\"");
        assert_eq!(txt.csp, RAW_CSP_STRICT);

        // Sanitisation anti CRLF / quotes dans filename
        let tricky = classify_raw_content("a/my \"weird\";name.png", b"data");
        assert!(!tricky.disposition.contains('\r'));
        assert!(!tricky.disposition.contains('\n'));
        assert_eq!(tricky.disposition, "inline; filename=\"my__weird__name.png\"");
    }

    #[test]
    fn raw_cache_control_distinguishes_private_branch_and_sha() {
        assert_eq!(raw_cache_control(false, "main"), "private, no-store");
        assert_eq!(
            raw_cache_control(false, "0123456789abcdef0123456789abcdef01234567"),
            "private, no-store"
        );
        assert_eq!(raw_cache_control(true, "main"), "public, max-age=300");
        assert_eq!(
            raw_cache_control(true, "0123456789abcdef0123456789abcdef01234567"),
            "public, max-age=31536000, immutable"
        );
    }

    // ── Tests Session 8 Ch1 — CreateOperationBody & anti-IDOR Checkpoints ──

    #[test]
    fn create_operation_body_does_not_require_or_expose_author_id() {
        // 1. Payload propre sans `author_id` (nouveau contrat)
        let clean: CreateOperationBody = serde_json::from_str(
            r#"{"description":"feat: init","parent_ids":[],"files":[]}"#,
        )
        .expect("clean payload without author_id must deserialize");
        assert_eq!(clean.description, "feat: init");

        // 2. Payload legacy contenant un `author_id` arbitraire : accepté sans erreur, ignoré côté serveur
        let legacy: CreateOperationBody = serde_json::from_str(
            r#"{"author_id":"a1a2a3a4-b1b2-c1c2-d1d2-e1e2e3e4e5e6","description":"legacy","files":[]}"#,
        )
        .expect("legacy payload with author_id must still deserialize");
        assert_eq!(legacy.description, "legacy");
    }

    #[test]
    fn filter_checkpoint_for_repo_blocks_cross_repo_idor_with_not_found() {
        let repo_a = Uuid::new_v4();
        let repo_b = Uuid::new_v4();
        let cp_id = Uuid::new_v4();
        let cp = domain::entities::anbu_checkpoint::AnbuCheckpoint {
            id: cp_id,
            repository_id: repo_b,
            actor_id: Uuid::new_v4(),
            agent: "antigravity".into(),
            session_id: "s1".into(),
            message: None,
            commit_id: None,
            ipfs_cid: "bafy...".into(),
            artifact_count: 1,
            total_size: 42,
            created_at: Utc::now(),
        };

        // Même dépôt → Ok
        assert_eq!(
            filter_checkpoint_for_repo(Some(cp.clone()), &repo_b, &cp_id)
                .unwrap()
                .id,
            cp_id
        );
        // Autre dépôt → 404 NotFound (anti-IDOR)
        assert!(matches!(
            filter_checkpoint_for_repo(Some(cp), &repo_a, &cp_id),
            Err(DomainError::NotFound { entity_type: "Checkpoint", id }) if id == cp_id
        ));
        // Absent → 404 NotFound (au lieu de 422 BusinessRule)
        assert!(matches!(
            filter_checkpoint_for_repo(None, &repo_a, &cp_id),
            Err(DomainError::NotFound { entity_type: "Checkpoint", id }) if id == cp_id
        ));
    }
}
