//! État partagé entre les handlers REST et gRPC.
//!
//! Contient les use cases injectés depuis le binaire principal.
//! `Clone` est cheap : tous les champs sont `Arc`.

use std::path::PathBuf;
use std::sync::Arc;

use application::use_cases::create_operation::CreateOperationUseCase;
use application::use_cases::create_repository::CreateRepositoryUseCase;
use application::use_cases::get_blob::GetBlobUseCase;
use application::use_cases::get_ipfs_content::GetIpfsContentUseCase;
use application::use_cases::get_operation::GetOperationUseCase;
use application::use_cases::get_operation_diff::GetOperationDiffUseCase;
use application::use_cases::get_reviews::GetReviewsUseCase;
use application::use_cases::get_score_history::GetScoreHistoryUseCase;
use application::use_cases::get_tree::GetTreeUseCase;
use application::use_cases::import_github_repo::ImportGitHubRepoUseCase;
use application::use_cases::list_operations::ListOperationsUseCase;
use application::use_cases::list_refs::ListRefsUseCase;
use application::use_cases::list_repositories::ListRepositoriesUseCase;
use application::use_cases::resolve_repo::ResolveRepoUseCase;
use application::use_cases::search_chunks::SearchChunksUseCase;

/// État applicatif partagé entre les couches de présentation.
///
/// Construit dans `main.rs` puis injecté dans Axum (`.with_state()`)
/// et dans Tonic (constructeur `ShinobiServiceImpl::new()`).
#[derive(Clone)]
pub struct SharedState {
    /// Use case: créer une opération VCS.
    pub create_operation: Arc<CreateOperationUseCase>,

    /// Use case: retrouver une opération par ID.
    pub get_operation: Arc<GetOperationUseCase>,

    /// Use case: lister les opérations avec filtrage.
    pub list_operations: Arc<ListOperationsUseCase>,

    /// Use case: interroger la mémoire sémantique de l'IA.
    pub search_chunks: Arc<SearchChunksUseCase>,

    /// Use case: récupérer le diff d'une opération VCS.
    pub get_operation_diff: Arc<GetOperationDiffUseCase>,

    /// Use case: récupérer le contenu IPFS d'une opération.
    pub get_ipfs_content: Arc<GetIpfsContentUseCase>,

    /// Use case: récupérer les code reviews de l'Oracle.
    pub get_reviews: Arc<GetReviewsUseCase>,

    /// Use case: historique des scores Oracle (Phase 9.2 — Sparkline).
    pub get_score_history: Arc<GetScoreHistoryUseCase>,

    /// Use case: résolution sémantique des dépôts (Phase 10C — Routes fédérées).
    pub resolve_repo: Arc<ResolveRepoUseCase>,

    /// Use case: créer un nouveau dépôt (Phase 10D — Big Bang).
    pub create_repository: Arc<CreateRepositoryUseCase>,

    /// Use case: lister les dépôts d'un acteur (Phase 10D — Préambule Makimono 5).
    pub list_repositories: Arc<ListRepositoriesUseCase>,

    // ── Phase 6 — Explorateur de Code ─────────────────────────────────
    /// Use case: lister l'arborescence d'un dépôt (Phase 6).
    pub get_tree: Arc<GetTreeUseCase>,

    /// Use case: lire le contenu d'un fichier (Phase 6).
    pub get_blob: Arc<GetBlobUseCase>,

    /// Use case: lister les branches et tags (Phase 6).
    pub list_refs: Arc<ListRefsUseCase>,

    // ── Phase 15 — Sensei (先生) ─────────────────────────────────
    /// Use case: chat conversationnel IA avec streaming.
    /// `None` si l'agent Sensei est désactivé (Ollama #2 non disponible).
    pub sensei_chat: Option<Arc<application::use_cases::sensei_chat::SenseiChatUseCase>>,

    // Phase 42-pre : `sensei_ollama_url` supprimé — models/warmup passent par
    // le port `LlmService` (agnostique du fournisseur).

    // ── Phase 17 — Diff Colorisé ─────────────────────────────────
    /// Moteur VCS abstrait pour le diff ligne par ligne (Phase 17).
    pub vcs_engine: Arc<dyn domain::ports::vcs_engine::VcsEngine>,

    /// Repository des opérations pour le total_count (Phase 17).
    pub operation_repo: Arc<dyn domain::ports::repository::OperationRepository>,

    // ── Phase 19A — Auth & RBAC ──────────────────────────────────
    /// Service d'authentification (JWT + Argon2 + PAT).
    pub auth_service: Arc<dyn domain::ports::auth_service::AuthService>,

    /// Durée de validité des JWT / `Max-Age` du cookie `shinobi_jwt` (secondes, Phase P6).
    pub jwt_duration_secs: i64,

    /// Politique de l'attribut `Secure` sur le cookie `shinobi_jwt` (Phase P6).
    pub cookie_secure: crate::rest::auth_middleware::CookieSecure,

    /// Repository des acteurs (pour /me, PAT lookup, etc.).
    pub actor_repo: Arc<dyn domain::ports::actor_repository::ActorRepository>,

    /// Repository des dépôts (pour RBAC — is_collaborator, get_role).
    pub repo_repo: Arc<dyn domain::ports::repo_repository::RepoRepository>,

    /// Use case: inscription d'un acteur.
    pub register_actor: Arc<application::use_cases::register_actor::RegisterActorUseCase>,

    /// Use case: connexion d'un acteur.
    pub login_actor: Arc<application::use_cases::login_actor::LoginActorUseCase>,

    /// Use case: création de PAT.
    pub create_pat: Arc<application::use_cases::create_pat::CreatePatUseCase>,

    // ── Phase 19B — GitHub Import ──────────────────────────────────
    /// Use case: import d'un dépôt GitHub dans la Forge.
    pub import_github_repo: Arc<ImportGitHubRepoUseCase>,

    /// Service GitHub (API v3 + fetch injecté).
    pub github_service: Arc<dyn domain::ports::github_service::GitHubService>,

    // ── Phase 20 — GitHub OAuth ──────────────────────────────────
    /// Use case: authentification via GitHub OAuth.
    /// `None` si les variables GITHUB_CLIENT_ID/SECRET ne sont pas configurées.
    pub oauth_github: Option<Arc<application::use_cases::oauth_github::OAuthGitHubUseCase>>,

    /// URL du frontend (pour construire la redirect_uri OAuth).
    pub frontend_url: Option<String>,

    // ── Phase 20B — Le Clonage Massif ────────────────────────────
    /// Use case: lister les repos GitHub de l'utilisateur connecté.
    pub list_github_repos: Arc<application::use_cases::list_github_repos::ListGitHubReposUseCase>,

    /// Use case: import massif de repos GitHub.
    pub bulk_import_github: Arc<application::use_cases::bulk_import_github::BulkImportGitHubUseCase>,

    // ── Phase 24 — Soft Delete (Corbeille) ────────────────────────
    /// Use case: suppression (soft delete) et restauration de dépôts.
    pub delete_repository: Arc<application::use_cases::delete_repository::DeleteRepositoryUseCase>,

    // ── Phase 37B — Fork Local (Le Dédoublement) ────────────────
    /// Use case: fork intra-instance d'un dépôt.
    pub fork_repository: Arc<application::use_cases::fork_repository::ForkRepositoryUseCase>,

    // ── Phase 25 — Service Accounts (L'Acte de Naissance) ────────
    /// Use case: création, listing et suppression de Service Accounts IA.
    pub create_service_account: Arc<application::use_cases::create_service_account::CreateServiceAccountUseCase>,

    // ── Phase 26A — Merge Requests (Le Katana Croisé) ────────────
    /// Repository MR (pour les handlers qui lisent directement).
    pub mr_repo: Arc<dyn domain::ports::mr_repository::MrRepository>,
    /// Use case: créer une MR.
    pub create_mr: Arc<application::use_cases::create_mr::CreateMrUseCase>,
    /// Use case: lister les MR d'un repo.
    pub list_mrs: Arc<application::use_cases::list_mrs::ListMrsUseCase>,
    /// Use case: récupérer une MR avec détails + conflits.
    pub get_mr: Arc<application::use_cases::get_mr::GetMrUseCase>,
    /// Use case: soumettre une review.
    pub review_mr: Arc<application::use_cases::review_mr::ReviewMrUseCase>,
    /// Use case: fusionner une MR.
    pub merge_mr: Arc<application::use_cases::merge_mr::MergeMrUseCase>,
    /// Use case: fermer une MR sans fusion.
    pub close_mr: Arc<application::use_cases::close_mr::CloseMrUseCase>,
    /// Use case: calculer le diff d'une MR.
    pub mr_diff: Arc<application::use_cases::mr_diff::MrDiffUseCase>,

    // ── Phase 37E — Cross-Repo MR (Le Trou de Ver Git) ────────────
    /// Use case: créer une MR cross-repo (fork → parent).
    pub create_cross_repo_mr: Arc<application::use_cases::create_cross_repo_mr::CreateCrossRepoMrUseCase>,

    // ── Phase 28B — ANBU Checkpoints (Sync CLI → Serveur) ────────
    /// Use case: créer un checkpoint ANBU (multipart → IPFS + PG).
    pub create_checkpoint: Arc<application::use_cases::create_checkpoint::CreateCheckpointUseCase>,
    /// Use case: lister les checkpoints ANBU d'un repo.
    pub list_checkpoints: Arc<application::use_cases::list_checkpoints::ListCheckpointsUseCase>,

    // ── Phase 27 — ForgeFed (Fédération ActivityPub) ────────
    /// Domaine public de l'instance (ex: "shinobi.example.com").
    pub federation_domain: String,
    /// Indique si la fédération est activée.
    pub federation_enabled: bool,
    /// Repository de fédération (keypairs, follows, stats).
    pub federation_repo: Arc<dyn domain::ports::federation_repository::FederationRepository>,

    // ── Phase 33 — Issues/Tickets (Le Parchemin des Doléances) ────────
    /// Repository des issues (CRUD issues, comments, events, labels).
    pub issue_repo: Arc<dyn domain::ports::issue_repository::IssueRepository>,
    /// Use case: créer une issue.
    pub create_issue: Arc<application::use_cases::create_issue::CreateIssueUseCase>,
    /// Use case: lister les issues d'un repo.
    pub list_issues: Arc<application::use_cases::list_issues::ListIssuesUseCase>,
    /// Use case: récupérer une issue avec détails.
    pub get_issue: Arc<application::use_cases::get_issue::GetIssueUseCase>,
    /// Use case: mise à jour titre/body.
    pub update_issue: Arc<application::use_cases::update_issue::UpdateIssueUseCase>,
    /// Use case: fermer/rouvrir une issue.
    pub close_issue: Arc<application::use_cases::close_issue::CloseIssueUseCase>,
    /// Use case: commenter une issue.
    pub comment_issue: Arc<application::use_cases::comment_issue::CommentIssueUseCase>,
    /// Use case: CRUD labels + assign/unassign.
    pub manage_labels: Arc<application::use_cases::manage_labels::ManageLabelsUseCase>,

    // ── Phase 38 — Notifications (Le Carillon) 🔔 ────────
    /// Repository des notifications in-app.
    pub notification_repo: Arc<dyn domain::ports::notification_repository::NotificationRepository>,

    // ── Phase 34 — Webhooks (Chakra チャクラ) 🔔 ────────
    /// Use case: CRUD des webhooks d'un dépôt.
    pub manage_webhooks: Arc<application::use_cases::manage_webhooks::ManageWebhooksUseCase>,
    /// Use case: émission fire-and-forget d'événements webhook.
    /// `None` si Chakra est désactivé (pas de broker Kafka).
    pub emit_webhook: Option<Arc<application::use_cases::emit_webhook_event::EmitWebhookEventUseCase>>,

    // ── Phase 39 — Commit Status API (Le Pont CI/CD) 🌉 ────────
    /// Use case: CRUD des statuts de commit CI/CD.
    pub manage_commit_statuses: Arc<application::use_cases::manage_commit_statuses::ManageCommitStatusesUseCase>,

    // ── Phase 40 — Jutsu Runner (CI/CD natif) 🥷⚡ ────────
    /// Use case: exécution d'un pipeline CI/CD natif.
    /// `None` si Docker n'est pas disponible.
    pub run_pipeline: Option<Arc<application::use_cases::run_pipeline::RunPipelineUseCase>>,
    /// Repository des pipelines CI/CD natifs.
    pub pipeline_repo: Arc<dyn domain::ports::pipeline_repository::PipelineRepository>,
    /// Publication Kafka pour trigger manuel (Phase 40-E).
    /// Nécessaire pour que `POST /trigger` publie l'événement vers le JutsuConsumer.
    pub event_publisher: Option<Arc<dyn domain::ports::event_publisher::EventPublisher>>,

    // ── Phase 43 — Swarm (Tribunal de Revue Multi-Agents) 🐝 ────────
    /// Persistance des runs du Tribunal (lecture du verdict par l'UI).
    pub swarm_repo: Arc<dyn domain::ports::swarm_repository::SwarmRepository>,
    /// `true` si le Swarm est actif (SWARM_ENABLED + consumer démarré).
    /// Sinon `POST …/swarm` répond 503.
    pub swarm_enabled: bool,

    // ── Phase 43-D — Merge Guards 🛡️ ─────────────────────────────────
    /// Évaluation des protections du merge (panneau `GET …/merge-guard`).
    pub merge_guard: Arc<application::use_cases::merge_guard::EvaluateMergeGuardsUseCase>,

    // ── Phase 42-pre V2 — Routage LLM dynamique 🧠🔌 ──────────────────
    /// Routeur LLM (fournisseurs configurés + routes par défaut du serveur).
    pub llm_router: Option<Arc<dyn domain::ports::llm_router::LlmRouter>>,

    // ── Session 8 Ch3 — Journal d'audit par dépôt 📒 ─────────────────
    /// Lecture/écriture des événements d'audit (`repo_audit_events`, owner-only).
    pub repo_audit_repo: Arc<dyn domain::ports::repo_audit::RepoAuditRepository>,
}

// ── Phase 12A — Git Bridge HTTP ──────────────────────────────────────

/// État dédié aux routes Git Smart HTTP Protocol (Phase 12A).
///
/// Séparé de `SharedState` car les routes Git utilisent des types
/// concrets d'infrastructure (`JujutsuEngine`, `GitCgiBackend`) plutôt
/// que des abstractions domain (traits). C'est une transgression
/// architecturale délibérée — le protocole Git est intrinsèquement
/// couplé à l'infrastructure.
#[derive(Clone)]
pub struct GitHttpState {
    /// Résolution sémantique `(owner, repo)` → `Repository`.
    pub resolve_repo: Arc<ResolveRepoUseCase>,

    /// Moteur VCS concret (type `JujutsuEngine`, pas `dyn VcsEngine`).
    /// Nécessaire pour `reload_repo()` et `git_repo_path()`.
    pub vcs_engine: Arc<infrastructure::vcs::jujutsu_engine::JujutsuEngine>,

    /// Backend CGI Git (`git http-backend`).
    pub git_cgi: Arc<infrastructure::vcs::git_cgi::GitCgiBackend>,

    /// Publication Kafka (étincelle post-push) — optionnel.
    pub event_publisher: Option<Arc<dyn domain::ports::event_publisher::EventPublisher>>,

    /// Persistence des opérations (combler le vide PostgreSQL).
    pub operation_repo: Arc<dyn domain::ports::repository::OperationRepository>,

    /// ContentStore IPFS (Genjutsu) — optionnel pour graceful degradation.
    /// Utilise par le Sync Hook pour stocker les fichiers pushes sur IPFS
    /// via `store_dag()` (Phase 12A-Fix).
    pub content_store: Option<Arc<dyn domain::ports::content_store::ContentStore>>,

    /// Racine des workspaces VCS (pour construire les chemins).
    pub workspace_root: PathBuf,

    // ── Phase 19A-Git — PAT Auth pour Git HTTP ──────────────────────
    /// Service d'authentification (SHA-256 hash pour PAT lookup).
    pub auth_service: Arc<dyn domain::ports::auth_service::AuthService>,

    /// Repository des acteurs (reverse PAT lookup → Actor).
    pub actor_repo: Arc<dyn domain::ports::actor_repository::ActorRepository>,

    /// Repository des dépôts (ownership check pour push).
    pub repo_repo: Arc<dyn domain::ports::repo_repository::RepoRepository>,

    // ── Phase 27-ter — Fédération ActivityPub ──────────────────────
    /// Service de fédération pour le fanout Push (optionnel).
    pub federation_service: Option<Arc<dyn domain::ports::federation_service::FederationService>>,

    // ── Phase D2 — Protection de branche au push 🔒 ─────────────────
    /// Décision (domaine) + traçabilité des contournements owner.
    pub authorize_branch_push: Arc<application::use_cases::authorize_branch_push::AuthorizeBranchPushUseCase>,

    // ── Session 8 Ch3 — Auto-fermeture des MR Kage Bunshin obsolètes ─
    /// Repository des Merge Requests (best-effort dans le Sync Hook post-push).
    pub mr_repo: Arc<dyn domain::ports::mr_repository::MrRepository>,

    /// Domaine fédéré de l'instance (ex: "forge.shinobi.dev").
    pub federation_domain: String,
}
