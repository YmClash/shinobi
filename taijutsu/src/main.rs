//! # SHINOBI — Taijutsu : Moteur Central
//!
//! Point d'entrée du backend. Initialise simultanément :
//! - **Axum** : serveur HTTP/REST sur le port configurable
//! - **Tonic** : serveur gRPC (protocole Ninpo) sur le port configurable
//! - **Tensai Consumer** : agent IA consommant les événements Kafka
//!
//! Les trois composants tournent en parallèle dans le même runtime Tokio.
//! Un shutdown gracieux est déclenché via Ctrl+C.

mod config;
mod jutsu_consumer;
mod kage_bunshin_consumer;
mod kage_bunshin_watchdog; // Phase 42-pre-Fix
mod swarm_consumer; // Phase 43 — Tribunal de Revue Multi-Agents

use std::net::SocketAddr;
use std::sync::Arc;

use futures::FutureExt;
use sqlx::postgres::PgPoolOptions;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};
use tracing_subscriber::{EnvFilter, layer::SubscriberExt, util::SubscriberInitExt};

use application::use_cases::analyze_operation::AnalyzeOperationUseCase;
use application::use_cases::create_operation::CreateOperationUseCase;
use application::use_cases::create_pat::CreatePatUseCase;
use application::use_cases::create_repository::CreateRepositoryUseCase;
use application::use_cases::create_service_account::CreateServiceAccountUseCase;
use application::use_cases::delete_repository::DeleteRepositoryUseCase;
use application::use_cases::fork_repository::ForkRepositoryUseCase;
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
use application::use_cases::login_actor::LoginActorUseCase;
use application::use_cases::register_actor::RegisterActorUseCase;
use application::use_cases::resolve_repo::ResolveRepoUseCase;
use application::use_cases::review_operation::ReviewOperationUseCase;
use application::use_cases::search_chunks::SearchChunksUseCase;
use application::use_cases::sensei_chat::SenseiChatUseCase;
use domain::entities::actor::{DEFAULT_REPO_ID, SYSTEM_ACTOR_ID};
use domain::ports::repository::OperationRepository as _; // Trait import — rend list_recent() visible (backfill)
use domain::ports::vcs_engine::VcsEngine as _; // Trait import — rend init_workspace() visible
use infrastructure::auth::jwt_auth_service::JwtAuthService;
use infrastructure::cache::redis_cache::RedisCache;
use infrastructure::content::ipfs_store::IpfsContentStore;
use infrastructure::embeddings::nomic_service::NomicEmbedService;
use infrastructure::events::chakra_consumer::ChakraConsumer;
use infrastructure::events::chakra_dispatcher::ChakraDispatcher;
use infrastructure::events::chakra_producer::ChakraProducer;
use infrastructure::events::chakra_retry::ChakraRetryWorker;
use infrastructure::events::jutsu_runner::JutsuRunner;
use infrastructure::events::kafka_consumer::KafkaEventConsumer;
use infrastructure::events::kafka_producer::KafkaEventPublisher;
use infrastructure::events::oracle_consumer::OracleKafkaConsumer;
use infrastructure::github::github_client::GitHubClient;
use infrastructure::llm::ollama_service::OllamaService;
use infrastructure::llm::registry::{LlmRegistry, LlmRoute, LlmTask};
use infrastructure::persistence::postgres_actor_repo::PostgresActorRepository;
use infrastructure::persistence::postgres_chunk_repo::PostgresChunkRepository;
use infrastructure::persistence::postgres_federation_repo::PostgresFederationRepository;
use infrastructure::persistence::postgres_repo::PostgresOperationRepository;
use infrastructure::persistence::postgres_repo_repo::PostgresRepoRepository;
use infrastructure::persistence::postgres_review_repo::PostgresReviewRepository;
use infrastructure::persistence::postgres_webhook_repo::PostgresWebhookRepo;
use infrastructure::vcs::git_cgi::GitCgiBackend;
use infrastructure::vcs::jujutsu_engine::JujutsuEngine;
use jutsu_consumer::JutsuConsumer;
use presentation::grpc::services::ShinobiServiceImpl;
use presentation::grpc::services::proto::shinobi_service_server::ShinobiServiceServer;
use presentation::rest::git_http::create_git_router;
use presentation::rest::routes::create_router;
use presentation::state::{GitHttpState, SharedState};
use tensai::multi_chunker::MultiChunker;

use config::Config;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // ── Charger .env (silencieux si absent) ───────
    // ⚠️ dotenvy s'arrête à la première ligne invalide : les variables suivantes
    // sont ignorées. On signale l'erreur (le tracing n'est pas encore initialisé).
    if let Err(e) = dotenvy::dotenv() {
        if !e.not_found() {
            eprintln!("⚠️  .env partiellement chargé — ligne invalide, variables suivantes ignorées : {e}");
        }
    }

    // ── Observabilité ──────────────────────────────
    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with(tracing_subscriber::fmt::layer().with_target(true))
        .init();

    print_banner();

    // ── Configuration ──────────────────────────────
    let config = match Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("\n{}", e);
            std::process::exit(1);
        }
    };
    config.log_summary();

    // ── Token de shutdown gracieux ─────────────────
    let cancel_token = CancellationToken::new();

    // ── Infrastructure (adaptateurs secondaires) ───
    // Fūinjutsu: PostgreSQL
    let pg_pool = PgPoolOptions::new()
        .max_connections(10)
        .connect(&config.database_url)
        .await?;
    info!("✅ PostgreSQL connecté");

    // Auto-migration : applique les migrations SQL pendantes au démarrage.
    // Garantit qu'un volume PostgreSQL vierge (premier `docker compose up`)
    // est automatiquement provisionné sans intervention manuelle.
    sqlx::migrate!("./migrations").run(&pg_pool).await?;
    info!("✅ Migrations SQL appliquées");

    // Fūinjutsu: Redis
    let redis_cache = RedisCache::connect(&config.redis_url).await?;
    info!("✅ Redis connecté");

    // VCS Engine (Anti-Corruption Layer) — auto-init au démarrage
    // Phase 21 : SYSTEM_ACTOR_ID comme propriétaire du DEFAULT_REPO_ID.
    let vcs_engine = JujutsuEngine::new(&config.vcs_workspace_root);
    vcs_engine
        .init_workspace(&SYSTEM_ACTOR_ID, &DEFAULT_REPO_ID)
        .await?;
    info!(
        workspace = %config.vcs_workspace_root,
        owner_id = %SYSTEM_ACTOR_ID,
        repo_id = %DEFAULT_REPO_ID,
        "✅ VCS Engine initialisé (jj-lib ACL — Phase 21 Multi-Tenant)"
    );

    // Nen: Kafka Event Publisher — Phase 34-V2 : construit après ChakraProducer (voir ci-dessous)
    // Placeholder — sera remplacé par la vraie valeur après l'init Chakra.
    let mut event_publisher: Option<Arc<dyn domain::ports::event_publisher::EventPublisher>> = None;

    // Genjutsu: IPFS Content Store (optionnel — graceful degradation)
    let content_store: Option<Arc<dyn domain::ports::content_store::ContentStore>> =
        match IpfsContentStore::new(&config.ipfs_api_url) {
            Ok(store) => {
                info!(
                    api_url = %config.ipfs_api_url,
                    "✅ IPFS Content Store initialisé (Genjutsu)"
                );
                Some(Arc::new(store))
            }
            Err(e) => {
                warn!("⚠️ IPFS non disponible — stockage distribué désactivé: {e}");
                None
            }
        };

    // ── Adaptateurs ────────────────────────────────────────
    let repo = Arc::new(PostgresOperationRepository::new(pg_pool.clone()));
    let chunk_repo: Arc<dyn domain::ports::chunk_repository::ChunkRepository> =
        Arc::new(PostgresChunkRepository::new(pg_pool.clone()));
    let review_repo: Arc<dyn domain::ports::review_repository::ReviewRepository> =
        Arc::new(PostgresReviewRepository::new(pg_pool.clone()));
    let vcs = Arc::new(vcs_engine);

    info!("✅ ChunkRepository PostgreSQL initialisé (Mémoire IA)");
    info!("✅ ReviewRepository PostgreSQL initialisé (Oracle Reviews)");

    // RAG: Embedding Service Nomic (Phase 7A — optionnel)
    let embedding_service: Option<Arc<dyn domain::ports::embedding_service::EmbeddingService>> =
        if config.embedding_enabled {
            match NomicEmbedService::new(config.embedding_dimensions) {
                Ok(service) => {
                    info!(
                        model = "nomic-embed-text-v1.5",
                        dimensions = config.embedding_dimensions,
                        "✅ EmbeddingService initialisé (Nomic Matryoshka ONNX)"
                    );
                    Some(Arc::new(service))
                }
                Err(e) => {
                    warn!("⚠️ EmbeddingService non disponible — RAG désactivé: {e}");
                    None
                }
            }
        } else {
            info!("ℹ️ EmbeddingService désactivé par configuration (EMBEDDING_ENABLED=false)");
            None
        };

    // ── Phase 42-pre / V2 : Hub d'Agents (Mercenary Switch) 🧠🔌 ──────
    // Chaque tâche reçoit son propre `Arc<dyn LlmService>` selon LLM_ROUTE_*.
    // `llm_registry` conserve aussi les instances locales pré-construites
    // (Oracle/Swarm vs Sensei/Kage Bunshin) pour la surcharge dynamique par dépôt.
    let route_for = |task: LlmTask, raw: &str| -> LlmRoute {
        raw.parse::<LlmRoute>().unwrap_or_else(|e| {
            warn!(%task, "⚠️ {e} — repli sur 'ollama'");
            LlmRoute::Ollama
        })
    };
    let server_default_routes = domain::entities::llm_routing::ServerDefaultRoutes {
        oracle: route_for(LlmTask::Oracle, &config.llm_route_oracle),
        sensei: route_for(LlmTask::Sensei, &config.llm_route_sensei),
        kage_bunshin: route_for(LlmTask::KageBunshin, &config.llm_route_kage_bunshin),
        sannin: route_for(LlmTask::Sannin, &config.llm_route_sannin),
        ronin: route_for(LlmTask::Ronin, &config.llm_route_ronin),
    };

    // Oracle: Ollama LLM Service (Phase 9 — optionnel) = LLM local de l'Oracle + Swarm.
    let effective_ollama_num_ctx =
        infrastructure::llm::ollama_service::clamp_ollama_num_ctx(config.ollama_num_ctx);
    if effective_ollama_num_ctx != config.ollama_num_ctx {
        warn!(
            raw = config.ollama_num_ctx,
            clamped = effective_ollama_num_ctx,
            "⚠️ OLLAMA_NUM_CTX={} hors bornes [{}, {}] — borné à {}",
            config.ollama_num_ctx,
            infrastructure::llm::ollama_service::MIN_OLLAMA_NUM_CTX,
            infrastructure::llm::ollama_service::MAX_OLLAMA_NUM_CTX,
            effective_ollama_num_ctx,
        );
    }
    let oracle_local_llm: Option<Arc<dyn domain::ports::llm_service::LlmService>> =
        match OllamaService::with_num_ctx(
            &config.ollama_url,
            &config.ollama_model,
            effective_ollama_num_ctx,
        ) {
            Ok(service) => {
                info!(
                    url = %config.ollama_url,
                    model = %config.ollama_model,
                    num_ctx = effective_ollama_num_ctx,
                    "✅ OllamaService initialisé (LLM local)"
                );
                Some(Arc::new(service))
            }
            Err(e) => {
                warn!("⚠️ Ollama non disponible — Oracle Reviews désactivé: {e}");
                None
            }
        };

    // Phase 15 / 42-pre V2 : Ollama #2 = LLM local de Sensei et du Kage Bunshin
    // (instance séparée de l'Oracle, num_ctx fixe 4096 pour éviter tout rechargement).
    let sensei_local_llm: Option<Arc<dyn domain::ports::llm_service::LlmService>> =
        if config.sensei_enabled {
            match OllamaService::with_num_ctx(
                &config.sensei_ollama_url,
                &config.sensei_ollama_model,
                infrastructure::llm::ollama_service::SENSEI_OLLAMA_NUM_CTX,
            ) {
                Ok(sensei_llm) => {
                    info!(
                        url = %config.sensei_ollama_url,
                        model = %config.sensei_ollama_model,
                        num_ctx = infrastructure::llm::ollama_service::SENSEI_OLLAMA_NUM_CTX,
                        "🥷 Sensei LLM local — Initialisé (Ollama #2)"
                    );
                    Some(Arc::new(sensei_llm))
                }
                Err(e) => {
                    warn!("⚠️ Sensei LLM local désactivé — Ollama #2 non disponible: {e}");
                    None
                }
            }
        } else {
            info!("ℹ️ Sensei Agent désactivé par configuration (SENSEI_ENABLED=false)");
            None
        };

    let llm_registry = Arc::new(
        LlmRegistry::from_config(&config.llm_hub_config())
            .with_locals(oracle_local_llm.clone(), sensei_local_llm.clone())
            .with_default_routes(server_default_routes),
    );
    let llm_router: Arc<dyn domain::ports::llm_router::LlmRouter> = llm_registry.clone();

    let llm_service = llm_registry.resolve(
        LlmTask::Oracle,
        server_default_routes.oracle,
        oracle_local_llm.clone(), // Phase 42 : conservé pour le repli confidentialité
    );

    // ── Phase 43 : juges du Swarm (un LLM routé par juge) 🐝 ──────────
    // Sannin et Ronin ont leur propre route (défaut : celle de l'Oracle) ;
    // l'Oracle juge réutilise le LLM de l'Oracle. Repli local = Ollama Oracle.
    let swarm_judges: Vec<application::use_cases::swarm_review::SwarmJudge> = if config.swarm_enabled {
        use domain::entities::swarm::SwarmAgent;
        let sannin = llm_registry.resolve(
            LlmTask::Sannin,
            server_default_routes.sannin,
            oracle_local_llm.clone(),
        );
        let ronin = llm_registry.resolve(
            LlmTask::Ronin,
            server_default_routes.ronin,
            oracle_local_llm.clone(),
        );
        [
            (SwarmAgent::Sannin, sannin),
            (SwarmAgent::Oracle, llm_service.clone()),
            (SwarmAgent::Ronin, ronin),
        ]
        .into_iter()
        .filter_map(|(agent, llm)| {
            if llm.is_none() {
                warn!(agent = agent.as_str(), "⚠️ Juge Swarm sans LLM — il siégera absent");
            }
            llm.map(|llm| application::use_cases::swarm_review::SwarmJudge { agent, llm })
        })
        .collect()
    } else {
        Vec::new()
    };

    // ── Use Cases (couche application) ───────────
    let create_operation = Arc::new(CreateOperationUseCase::new(
        vcs.clone(),
        repo.clone(),
        event_publisher.clone(),
        content_store.clone(),
    ));
    let get_operation = Arc::new(GetOperationUseCase::new(repo.clone()));
    let list_operations = Arc::new(ListOperationsUseCase::new(repo.clone()));
    let search_chunks = Arc::new(SearchChunksUseCase::new(
        chunk_repo.clone(),
        embedding_service.clone(),
    ));

    // ── Mode CLI Backfill (Phase 7B) ─────────────
    let args: Vec<String> = std::env::args().collect();
    if args.len() > 1 && args[1] == "backfill" {
        return run_backfill(
            repo,
            content_store,
            chunk_repo,
            embedding_service,
            event_publisher,
        )
        .await;
    }

    // ── État partagé (DI Container) ────────────────
    let get_operation_diff = Arc::new(GetOperationDiffUseCase::new(
        repo.clone(),
        vcs.clone(),
        content_store.clone(),
    ));

    let get_ipfs_content = Arc::new(GetIpfsContentUseCase::new(
        repo.clone(),
        content_store.clone(),
    ));

    let get_reviews = Arc::new(GetReviewsUseCase::new(review_repo.clone()));

    let get_score_history = Arc::new(GetScoreHistoryUseCase::new(review_repo.clone()));

    // ── Phase 10C: Résolution sémantique des dépôts ────
    let actor_repo: Arc<PostgresActorRepository> =
        Arc::new(PostgresActorRepository::new(pg_pool.clone()));
    let repo_repo: Arc<PostgresRepoRepository> =
        Arc::new(PostgresRepoRepository::new(pg_pool.clone()));
    let resolve_repo = Arc::new(ResolveRepoUseCase::new(
        actor_repo.clone(),
        repo_repo.clone(),
    ));

    // ── Phase 10D: Création de dépôts (Big Bang) ────
    let list_repositories = Arc::new(ListRepositoriesUseCase::new(
        actor_repo.clone(),
        repo_repo.clone(),
    ));
    let create_repository = Arc::new(CreateRepositoryUseCase::new(
        actor_repo.clone(),
        repo_repo.clone(),
        vcs.clone(),
    ));

    // ── Phase 19A : Auth & RBAC ────────────────────────────────
    let auth_service: Arc<dyn domain::ports::auth_service::AuthService> = Arc::new(
        JwtAuthService::new(&config.jwt_secret, config.jwt_duration_secs),
    );

    let register_actor = Arc::new(RegisterActorUseCase::new(
        actor_repo.clone(),
        auth_service.clone(),
        config.jwt_duration_secs,
    ));
    let login_actor = Arc::new(LoginActorUseCase::new(
        actor_repo.clone(),
        auth_service.clone(),
        config.jwt_duration_secs,
    ));
    let create_pat = Arc::new(CreatePatUseCase::new(
        actor_repo.clone(),
        auth_service.clone(),
    ));

    info!(
        jwt_duration_days = config.jwt_duration_secs / 86400,
        "🔐 Auth Service initialisé (JWT HS256 + Argon2 + PAT SHA-256)"
    );

    // ── Phase 6 : Explorateur de Code ─────────────────────────────
    let get_tree = Arc::new(GetTreeUseCase::new(vcs.clone(), resolve_repo.clone()));
    let get_blob = Arc::new(GetBlobUseCase::new(vcs.clone(), resolve_repo.clone()));
    let list_refs_uc = Arc::new(ListRefsUseCase::new(vcs.clone(), resolve_repo.clone()));

    // ── Phase 15 : Agent Sensei (先生) — LLM conversationnel ─────────
    // Phase 42-pre / V2 : `sensei_local_llm` est déjà initialisé ci-dessus et
    // enregistré dans `llm_registry` ; chaque tâche est routée par défaut puis
    // surchargeable par dépôt via `llm_router`.
    let sensei_llm_arc: Option<Arc<dyn domain::ports::llm_service::LlmService>> =
        if config.sensei_enabled {
            llm_registry.resolve(
                LlmTask::Sensei,
                server_default_routes.sensei,
                sensei_local_llm.clone(),
            )
        } else {
            None
        };

    // Phase 42-pre : le Kage Bunshin (gros contexte) a sa propre route —
    // il ne partage plus le LLM de Sensei.
    let kage_bunshin_llm: Option<Arc<dyn domain::ports::llm_service::LlmService>> =
        if config.kage_bunshin_enabled {
            llm_registry.resolve(
                LlmTask::KageBunshin,
                server_default_routes.kage_bunshin,
                sensei_local_llm.clone(),
            )
        } else {
            None
        };

    let sensei_chat: Option<Arc<SenseiChatUseCase>> = sensei_llm_arc.as_ref().map(|llm| {
        Arc::new(
            SenseiChatUseCase::new(
                search_chunks.clone(),
                review_repo.clone(),
                llm.clone(),
                repo.clone(),
                sensei_local_llm.clone(), // Phase 42 : repli local (confidentialité)
            )
            // Phase 42-pre V2 : surcharge du routage LLM par dépôt
            .with_llm_router(llm_router.clone()),
        )
    });

    // ── Phase 19B : GitHub Import (Le Pont des Mondes) ────────
    let github_service: Arc<dyn domain::ports::github_service::GitHubService> =
        Arc::new(GitHubClient::new());

    // Phase P2 (3A) — Partager l'instance unique `vcs` (plus de 2ᵉ DashMap isolé `vcs_concrete`).
    let import_github_repo = Arc::new(ImportGitHubRepoUseCase::new(
        github_service.clone(),
        actor_repo.clone(),
        repo_repo.clone(),
        vcs.clone(),
        repo.clone(),
        content_store.clone(),
        event_publisher.clone(),
    ));

    info!("\u{1f30d} GitHub Import Service initialisé (Phase 19B — Le Pont des Mondes)");

    // ── Phase 20 : GitHub OAuth (Les Portes d'Ōtsutsuki) ──────────
    let oauth_github: Option<Arc<application::use_cases::oauth_github::OAuthGitHubUseCase>> =
        match (&config.github_client_id, &config.github_client_secret) {
            (Some(client_id), Some(client_secret)) => {
                let use_case = Arc::new(
                    application::use_cases::oauth_github::OAuthGitHubUseCase::new(
                        actor_repo.clone(),
                        auth_service.clone(),
                        redis_cache.clone(),
                        client_id.clone(),
                        client_secret.clone(),
                        config.jwt_duration_secs,
                    ),
                );
                info!("🔑 GitHub OAuth initialisé (Phase 20 — Les Portes d'Ōtsutsuki)");
                Some(use_case)
            }
            _ => {
                info!("ℹ️ GitHub OAuth désactivé — GITHUB_CLIENT_ID/SECRET non configurés");
                None
            }
        };

    // ── Phase 20B : Le Clonage Massif (GitHub Bulk Import) ──────────
    let list_github_repos = Arc::new(
        application::use_cases::list_github_repos::ListGitHubReposUseCase::new(
            actor_repo.clone(),
            github_service.clone(),
            repo_repo.clone(),
        ),
    );

    let bulk_import_github = Arc::new(
        application::use_cases::bulk_import_github::BulkImportGitHubUseCase::new(
            import_github_repo.clone(),
            repo_repo.clone(),
        ),
    );

    info!("🐙 GitHub Bulk Import initialisé (Phase 20B — Le Clonage Massif)");

    // ── Phase 24 : Soft Delete (Corbeille) ──────────────────────────
    let delete_repository = Arc::new(DeleteRepositoryUseCase::new(
        actor_repo.clone(),
        repo_repo.clone(),
    ));

    let purge_trash = Arc::new(application::use_cases::purge_trash::PurgeTrashUseCase::new(
        repo_repo.clone(),
        std::path::PathBuf::from(&config.vcs_workspace_root),
    ));

    info!(
        "🗑️ Corbeille initialisée (Phase 24 — rétention {}s)",
        application::use_cases::purge_trash::TRASH_RETENTION_SECS
    );

    // ── Phase 37B : Fork Local (Le Dédoublement) ──────────────────────
    let fork_repository = Arc::new(ForkRepositoryUseCase::new(
        actor_repo.clone(),
        repo_repo.clone(),
        vcs.clone(),
    ));

    info!("🍴 Fork Local initialisé (Phase 37B — Le Dédoublement)");

    // ── Phase 25 : Service Accounts (L'Acte de Naissance) ──────────────
    let create_service_account = Arc::new(CreateServiceAccountUseCase::new(
        actor_repo.clone(),
        auth_service.clone(),
    ));

    info!("🤖 Service Accounts initialisé (Phase 25 — L'Acte de Naissance)");

    // ── Phase 38 — Notifications (Le Carillon) 🔔 ───────────────────────
    let notification_repo: Arc<dyn domain::ports::notification_repository::NotificationRepository> =
        Arc::new(
            infrastructure::persistence::postgres_notification_repo::PostgresNotificationRepo::new(
                pg_pool.clone(),
            ),
        );

    // ── Phase 34 — Chakra (チャクラ) Webhooks 🔔 ───────────────────
    let webhook_repo: Arc<dyn domain::ports::webhook_repository::WebhookRepository> =
        Arc::new(PostgresWebhookRepo::new(pg_pool.clone()));

    let manage_webhooks = Arc::new(
        application::use_cases::manage_webhooks::ManageWebhooksUseCase::new(
            webhook_repo.clone(),
            repo_repo.clone(),
            actor_repo.clone(),
            config.chakra_max_webhooks_per_repo,
            config.chakra_allow_local,
        ),
    );

    // ── Phase 39 — Commit Status API (Le Pont CI/CD) 🌉 ──────────────
    let commit_status_repo: Arc<
        dyn domain::ports::commit_status_repository::CommitStatusRepository,
    > = Arc::new(
        infrastructure::persistence::postgres_commit_status_repo::PostgresCommitStatusRepo::new(
            pg_pool.clone(),
        ),
    );

    let manage_commit_statuses = Arc::new(
        application::use_cases::manage_commit_statuses::ManageCommitStatusesUseCase::new(
            commit_status_repo.clone(),
            repo_repo.clone(),
            actor_repo.clone(),
        ),
    );
    info!("🌉 Commit Status API initialisé (Phase 39 — Le Pont CI/CD)");

    // ── Phase 43-D — Merge Guards 🛡️ (source de vérité merge + UI) ──
    let merge_guard = Arc::new(
        application::use_cases::merge_guard::EvaluateMergeGuardsUseCase::new(
            vcs.clone(),
            commit_status_repo.clone(),
        ),
    );

    // ── Phase 40 — Jutsu Runner (CI/CD natif) 🥷⚡ ────────────────────
    let pipeline_repo: Arc<dyn domain::ports::pipeline_repository::PipelineRepository> = Arc::new(
        infrastructure::persistence::postgres_pipeline_repo::PostgresPipelineRepo::new(
            pg_pool.clone(),
        ),
    );

    let container_runner: Option<Arc<dyn domain::ports::container_runner::ContainerRunner>> =
        if config.jutsu_enabled {
            match JutsuRunner::new() {
                Ok(runner) => Some(Arc::new(runner)),
                Err(e) => {
                    warn!("⚠️ Docker non disponible — Jutsu Runner désactivé: {e}");
                    None
                }
            }
        } else {
            info!("ℹ️ Jutsu Runner désactivé par configuration (JUTSU_ENABLED=false)");
            None
        };

    let parse_jutsu =
        Arc::new(application::use_cases::parse_jutsu_config::ParseJutsuConfigUseCase::new());

    // Note: run_pipeline sera construit APRÈS event_publisher (Phase 41 — besoin du publisher)

    // Chakra Producer (Kafka) — optionnel (graceful degradation)
    let chakra_producer: Option<Arc<ChakraProducer>> = if config.chakra_enabled {
        match ChakraProducer::new(&config.kafka_brokers, &config.chakra_topic) {
            Ok(p) => {
                info!(
                    topic = %config.chakra_topic,
                    "🔔 Chakra Producer initialisé"
                );
                Some(Arc::new(p))
            }
            Err(e) => {
                warn!("⚠️ Chakra Producer non disponible — webhooks désactivés: {e}");
                None
            }
        }
    } else {
        info!("ℹ️ Chakra désactivé par configuration (CHAKRA_ENABLED=false)");
        None
    };

    let emit_webhook = chakra_producer.as_ref().map(|p| {
        Arc::new(
            application::use_cases::emit_webhook_event::EmitWebhookEventUseCase::new(p.clone()),
        )
    });

    info!(
        "🔔 Chakra Webhooks initialisé (Phase 34 — {} workers, max {}/repo)",
        config.chakra_worker_count, config.chakra_max_webhooks_per_repo
    );

    // Nen: Kafka Event Publisher (Phase 34-V2 — pont Nen→Chakra)
    // Construit ICI (après ChakraProducer) pour pouvoir passer le bridge.
    event_publisher = match KafkaEventPublisher::new(
        &config.kafka_brokers,
        &config.kafka_topic,
        &config.kafka_analysis_topic,
        chakra_producer.clone(), // Phase 34-V2 : pont Nen→Chakra
        &config.jutsu_topic,     // Phase 40 : topic pipeline CI/CD
        &config.kage_bunshin_topic, // Phase 41 : topic auto-healing dédié
    ) {
        Ok(publisher) => {
            // Phase 43 : topic du Swarm (sinon les demandes sont ignorées).
            let publisher = if config.swarm_enabled && !swarm_judges.is_empty() {
                publisher.with_swarm_topic(&config.swarm_topic)
            } else {
                publisher
            };
            info!(
                brokers = %config.kafka_brokers,
                topic = %config.kafka_topic,
                chakra_bridge = chakra_producer.is_some(),
                "✅ Kafka Event Publisher initialisé{}",
                if chakra_producer.is_some() { " + pont Chakra" } else { "" }
            );
            Some(Arc::new(publisher))
        }
        Err(e) => {
            warn!("⚠️ Kafka non disponible — événements désactivés: {e}");
            None
        }
    };

    // ── Phase 42-pre-Fix — Finalisation unifiée des pipelines ────────────
    // Point unique partagé par le runner, le KageBunshinConsumer et le
    // watchdog : CAS BDD + commit status + webhook `pipeline_completed`.
    let finalize_pipeline = Arc::new(
        application::use_cases::finalize_pipeline::FinalizePipelineUseCase::new(
            pipeline_repo.clone(),
            manage_commit_statuses.clone()
                as Arc<dyn application::use_cases::finalize_pipeline::CommitStatusReporter>,
            event_publisher.clone().map(|p| p as Arc<dyn domain::ports::event_publisher::EventPublisher>),
        ),
    );

    // ── Phase 40+41 — RunPipelineUseCase ────────────────────────────────
    // Construit APRÈS event_publisher car il a besoin du publisher pour
    // déclencher le Kage Bunshin sur la file Kafka dédiée (Phase 41).
    // Phase 42-pre-Fix : pas de heal si aucun LLM n'est routé pour le
    // Kage Bunshin (sinon la demande ne serait jamais consommée).
    let kage_bunshin_active = config.kage_bunshin_enabled && kage_bunshin_llm.is_some();
    let run_pipeline = container_runner.as_ref().map(|runner| {
        Arc::new(
            application::use_cases::run_pipeline::RunPipelineUseCase::new(
                pipeline_repo.clone(),
                runner.clone(),
                finalize_pipeline.clone(),
                event_publisher.clone().map(|p| p as Arc<dyn domain::ports::event_publisher::EventPublisher>),
                kage_bunshin_active,
                std::time::Duration::from_secs(config.jutsu_stage_timeout_secs),
                std::time::Duration::from_secs(config.jutsu_pipeline_timeout_secs),
            ),
        )
    });

    // ── Phase 26A : Merge Requests (Le Katana Croisé) ──────────────────
    let mr_repo: Arc<dyn domain::ports::mr_repository::MrRepository> = Arc::new(
        infrastructure::persistence::postgres_mr_repo::PostgresMrRepository::new(pg_pool.clone()),
    );
    let create_mr = Arc::new(application::use_cases::create_mr::CreateMrUseCase::new(
        mr_repo.clone(),
        repo_repo.clone(),
        actor_repo.clone(),
        notification_repo.clone(),
        event_publisher.clone(), // Phase 34-V2
    ));
    let list_mrs = Arc::new(application::use_cases::list_mrs::ListMrsUseCase::new(
        mr_repo.clone(),
    ));
    let get_mr = Arc::new(application::use_cases::get_mr::GetMrUseCase::new(
        mr_repo.clone(),
        vcs.clone(),
    ));
    let review_mr = Arc::new(application::use_cases::review_mr::ReviewMrUseCase::new(
        mr_repo.clone(),
        repo_repo.clone(),
    ));
    let merge_mr = Arc::new(
        application::use_cases::merge_mr::MergeMrUseCase::new(
            mr_repo.clone(),
            repo_repo.clone(),
            vcs.clone(),
            event_publisher.clone(), // Phase 34-V2
        )
        // Phase 42-pre-Fix — commits fusionnés visibles dans la page Commits
        .with_operation_repo(repo.clone())
        // Phase 43-D — Merge Guards (CI verte, veto du Swarm)
        .with_merge_guards(merge_guard.clone()),
    );
    let close_mr = Arc::new(application::use_cases::close_mr::CloseMrUseCase::new(
        mr_repo.clone(),
        repo_repo.clone(),
        vcs.clone(),
        event_publisher.clone(), // Phase 34-V2
    ));
    let mr_diff = Arc::new(application::use_cases::mr_diff::MrDiffUseCase::new(
        mr_repo.clone(),
        vcs.clone(),
    ));

    info!("⚔️ Merge Requests initialisé (Phase 26A — Le Katana Croisé)");

    // ── Phase 37E — Cross-Repo MR (Le Trou de Ver Git) ──────────
    let create_cross_repo_mr = Arc::new(
        application::use_cases::create_cross_repo_mr::CreateCrossRepoMrUseCase::new(
            mr_repo.clone(),
            repo_repo.clone(),
            actor_repo.clone(),
            notification_repo.clone(),
            vcs.clone(),
            event_publisher.clone(), // Phase 34-V2
        ),
    );
    info!("🕳️⚡ Cross-Repo MR initialisé (Phase 37E — Le Trou de Ver Git)");

    // ── Phase 43 — Swarm (Tribunal de Revue Multi-Agents) 🐝⚖️ ──────────
    let swarm_repo: Arc<dyn domain::ports::swarm_repository::SwarmRepository> = Arc::new(
        infrastructure::persistence::postgres_swarm_repo::PostgresSwarmRepo::new(pg_pool.clone()),
    );
    let swarm_status_reporter =
        manage_commit_statuses.clone() as Arc<dyn application::use_cases::finalize_pipeline::CommitStatusReporter>;
    // Actif seulement si au moins un juge a un LLM et que Kafka est joignable.
    let swarm_active =
        config.swarm_enabled && !swarm_judges.is_empty() && event_publisher.is_some();
    let swarm_review = Arc::new(
        application::use_cases::swarm_review::SwarmReviewUseCase::new(
            mr_repo.clone(),
            repo_repo.clone(),
            vcs.clone(),
            swarm_repo.clone(),
            swarm_status_reporter.clone(),
            swarm_judges.clone(),
            oracle_local_llm.clone(),
        )
        // Phase D7 — timeout par juge configurable (`SWARM_AGENT_TIMEOUT_SECS`).
        .with_agent_timeout(std::time::Duration::from_secs(config.swarm_agent_timeout_secs))
        // Phase D6 — rattrapage `after_stages` si la CI est déjà verte à l'ouverture de la MR.
        .with_pipeline_repo(pipeline_repo.clone())
        // Phase 42-pre V2 — surcharge du routage LLM lue sur le dépôt cible.
        .with_llm_router(llm_router.clone()),
    );
    // Phase D7 — détection du goulot Ollama (route directe ou repli local Privacy Shield)
    // et avertissements de configuration au démarrage.
    let swarm_uses_direct_ollama = swarm_judges
        .iter()
        .any(|j| j.llm.provider() == application::use_cases::llm_privacy::LOCAL_PROVIDER);
    let swarm_has_local_bottleneck = swarm_uses_direct_ollama || oracle_local_llm.is_some();
    let swarm_workers = domain::entities::poll_interval::effective_worker_count(config.swarm_worker_count);

    if let Some(raw_ms) = config.kafka_max_poll_interval_ms {
        let clamped = domain::entities::poll_interval::clamp_poll_interval_ms(raw_ms);
        if clamped != raw_ms {
            warn!(
                raw_ms,
                clamped_ms = clamped,
                "⚠️ KAFKA_MAX_POLL_INTERVAL_MS={}ms hors bornes librdkafka [{}, {}] — borné à {}ms",
                raw_ms,
                domain::entities::poll_interval::MIN_POLL_INTERVAL_MS,
                domain::entities::poll_interval::MAX_POLL_INTERVAL_MS,
                clamped,
            );
        }
    }
    if config.swarm_enabled && config.swarm_run_timeout_secs < config.swarm_agent_timeout_secs {
        warn!(
            swarm_run_timeout_secs = config.swarm_run_timeout_secs,
            swarm_agent_timeout_secs = config.swarm_agent_timeout_secs,
            "⚠️🐝 SWARM_RUN_TIMEOUT_SECS ({}s) < SWARM_AGENT_TIMEOUT_SECS ({}s) : le watchdog peut expirer \
             un run avant qu'un seul juge n'atteigne son timeout (heartbeat émis après chaque juge).",
            config.swarm_run_timeout_secs,
            config.swarm_agent_timeout_secs,
        );
    }
    if swarm_active && swarm_workers > 1 && swarm_has_local_bottleneck {
        warn!(
            workers = swarm_workers,
            direct_ollama = swarm_uses_direct_ollama,
            local_fallback = oracle_local_llm.is_some(),
            "⚠️🐝 SWARM_WORKER_COUNT={} avec Ollama ({}) : les appels locaux sont sérialisés par Semaphore(1) — \
             risque de contention et d'expiration watchdog sur SWARM_RUN_TIMEOUT_SECS ({}s). \
             Gardez SWARM_WORKER_COUNT=1 en local ou augmentez SWARM_RUN_TIMEOUT_SECS.",
            swarm_workers,
            if swarm_uses_direct_ollama {
                "juge routé Ollama"
            } else {
                "repli local / fallback Ollama"
            },
            config.swarm_run_timeout_secs,
        );
    }
    if swarm_active {
        info!(
            judges = swarm_judges.len(),
            topic = %config.swarm_topic,
            agent_timeout_secs = config.swarm_agent_timeout_secs,
            run_timeout_secs = config.swarm_run_timeout_secs,
            "🐝⚖️ Swarm initialisé (Phase 43 — Tribunal de Revue Multi-Agents)"
        );
    } else if config.swarm_enabled {
        warn!("⚠️ Swarm inactif — aucun juge n'a de LLM ou Kafka indisponible");
    } else {
        info!("ℹ️ Swarm désactivé par configuration (SWARM_ENABLED=false)");
    }

    // ── Phase 28B — ANBU Checkpoints ──────────────────
    let anbu_repo: Arc<dyn domain::ports::anbu_repository::AnbuRepository> = Arc::new(
        infrastructure::persistence::anbu_repo::PostgresAnbuRepository::new(pg_pool.clone()),
    );
    let create_checkpoint = Arc::new(
        application::use_cases::create_checkpoint::CreateCheckpointUseCase::new(
            anbu_repo.clone(),
            content_store.clone(),
            event_publisher.clone(), // Phase 34-V3 — Levier Audit B2B
        ),
    );
    let list_checkpoints_uc = Arc::new(
        application::use_cases::list_checkpoints::ListCheckpointsUseCase::new(anbu_repo.clone()),
    );
    info!("🥷 ANBU Checkpoints initialisé (Phase 28B)");

    // ── Phase 33 — Issues/Tickets (Le Parchemin des Doléances) ────────
    let issue_repo: Arc<dyn domain::ports::issue_repository::IssueRepository> = Arc::new(
        infrastructure::persistence::postgres_issue_repo::PostgresIssueRepository::new(
            pg_pool.clone(),
        ),
    );
    // create_issue construit après le bloc fédération (Phase 37F — besoin de remote_fetcher)
    let list_issues = Arc::new(application::use_cases::list_issues::ListIssuesUseCase::new(
        issue_repo.clone(),
    ));
    let get_issue = Arc::new(application::use_cases::get_issue::GetIssueUseCase::new(
        issue_repo.clone(),
    ));
    let update_issue = Arc::new(
        application::use_cases::update_issue::UpdateIssueUseCase::new(
            issue_repo.clone(),
            repo_repo.clone(),
            actor_repo.clone(),
        ),
    );
    let close_issue = Arc::new(application::use_cases::close_issue::CloseIssueUseCase::new(
        issue_repo.clone(),
        repo_repo.clone(),
        actor_repo.clone(),
        event_publisher.clone(), // Phase 34-V2
    ));
    // comment_issue construit après le bloc fédération (Phase 37F — besoin de remote_fetcher)
    let manage_labels = Arc::new(
        application::use_cases::manage_labels::ManageLabelsUseCase::new(
            issue_repo.clone(),
            repo_repo.clone(),
            actor_repo.clone(),
        ),
    );
    info!("🎯 Issues/Tickets initialisé (Phase 33)");
    info!("🔔 Notifications initialisé (Phase 38 — Le Carillon)");

    // ── Phase 27 — ForgeFed (Fédération ActivityPub) ──────────────────
    let federation_repo: Arc<dyn domain::ports::federation_repository::FederationRepository> =
        Arc::new(PostgresFederationRepository::new(pg_pool.clone()));

    // Auto-generate instance keypair (SYSTEM_ACTOR_ID) si absente
    // Phase 37F: le remote_fetcher est extrait séparément pour réutilisation
    let mut remote_fetcher_for_mentions: Option<
        Arc<infrastructure::federation::remote_actor::RemoteActorFetcher>,
    > = None;
    let federation_service: Option<Arc<dyn domain::ports::federation_service::FederationService>> =
        if config.federation_enabled {
            if federation_repo
                .get_keypair(&SYSTEM_ACTOR_ID)
                .await?
                .is_none()
            {
                let keypair = infrastructure::federation::crypto::generate_rsa_keypair()
                    .map_err(|e| anyhow::anyhow!("Federation keygen failed: {e}"))?;
                let key_id = format!(
                    "https://{}/actors/system#main-key",
                    config.federation_domain
                );
                let fed_kp = domain::entities::federation::FederationKeypair {
                    actor_id: SYSTEM_ACTOR_ID,
                    public_key_pem: keypair.public_key_pem,
                    private_key_pem: keypair.private_key_pem,
                    key_id,
                    created_at: chrono::Utc::now(),
                };
                federation_repo.save_keypair(&fed_kp).await?;
                info!("🔑 Federation keypair generated for SYSTEM_ACTOR_ID");
            } else {
                info!("🔑 Federation keypair exists for SYSTEM_ACTOR_ID");
            }
            info!(
                domain = %config.federation_domain,
                "🌐 ForgeFed Federation — Activée (Phase 27 + 27-ter)"
            );

            // Phase 27-ter : Instancier le FanoutService
            // Phase 37F-Fix : Utiliser with_keypair() pour supporter AUTHORIZED_FETCH (Mastodon Secure Mode)
            let system_kp = federation_repo
                .get_keypair(&SYSTEM_ACTOR_ID)
                .await?
                .expect("System keypair must exist at this point");
            let remote_fetcher = Arc::new(
                infrastructure::federation::remote_actor::RemoteActorFetcher::with_keypair(
                    system_kp.private_key_pem,
                    system_kp.key_id,
                ),
            );
            remote_fetcher_for_mentions = Some(remote_fetcher.clone()); // Phase 37F
            let fanout = Arc::new(
                infrastructure::federation::fanout_service::FanoutService::new(
                    federation_repo.clone(),
                    remote_fetcher,
                ),
            );
            info!("📤 FanoutService initialisé (Phase 27-ter)");
            Some(fanout as Arc<dyn domain::ports::federation_service::FederationService>)
        } else {
            info!("ℹ️ ForgeFed Federation désactivée (FEDERATION_ENABLED=false)");
            None
        };

    // Phase 27-ter: Réassigner create_repository avec fédération si activée
    let create_repository = if let Some(ref fed_svc) = federation_service {
        Arc::new(CreateRepositoryUseCase::with_federation(
            actor_repo.clone(),
            repo_repo.clone(),
            vcs.clone(),
            fed_svc.clone(),
            config.federation_domain.clone(),
        ))
    } else {
        create_repository
    };

    // Phase 37F — RemoteActorFetcher (fallback si fédération désactivée)
    let remote_fetcher_for_mentions = remote_fetcher_for_mentions.unwrap_or_else(|| {
        Arc::new(infrastructure::federation::remote_actor::RemoteActorFetcher::new())
    });

    // Phase 37F — CommentIssue construit ici (après les dépendances fédération)
    let comment_issue = Arc::new(
        application::use_cases::comment_issue::CommentIssueUseCase::new(
            issue_repo.clone(),
            repo_repo.clone(),
            actor_repo.clone(),
            notification_repo.clone(),
            federation_repo.clone(),
            remote_fetcher_for_mentions.clone(),
            config.federation_domain.clone(),
            event_publisher.clone(), // Phase 34-V2
        ),
    );

    // Phase 37F — CreateIssue construit ici (après les dépendances fédération)
    let create_issue = Arc::new(
        application::use_cases::create_issue::CreateIssueUseCase::new(
            issue_repo.clone(),
            repo_repo.clone(),
            actor_repo.clone(),
            notification_repo.clone(),
            federation_repo.clone(),
            remote_fetcher_for_mentions.clone(),
            config.federation_domain.clone(),
            event_publisher.clone(), // Phase 34-V2
        ),
    );

    // Session 8 Ch3 — Journal d'audit générique par dépôt partagé (REST + Git HTTP) 📒
    let repo_audit_repo: Arc<dyn domain::ports::repo_audit::RepoAuditRepository> = Arc::new(
        infrastructure::persistence::postgres_repo_audit::PostgresRepoAuditRepo::new(
            pg_pool.clone(),
        ),
    );

    let shared_state = SharedState {
        create_operation,
        get_operation,
        list_operations,
        search_chunks,
        get_operation_diff,
        get_ipfs_content,
        get_reviews,
        get_score_history,
        resolve_repo: resolve_repo.clone(),
        create_repository,
        list_repositories,
        get_tree,
        get_blob,
        list_refs: list_refs_uc,
        sensei_chat,
        // Phase 17 — Diff Colorisé
        vcs_engine: vcs.clone(),
        operation_repo: repo.clone(),
        // Phase 19A — Auth & RBAC (Phase P6 : cookie HttpOnly)
        auth_service: auth_service.clone(),
        jwt_duration_secs: config.jwt_duration_secs,
        cookie_secure: config.cookie_secure,
        actor_repo: actor_repo.clone(),
        repo_repo: repo_repo.clone(),
        register_actor,
        login_actor,
        create_pat,
        // Phase 19B — GitHub Import
        import_github_repo,
        github_service: github_service.clone(),
        // Phase 20 — GitHub OAuth
        oauth_github,
        frontend_url: std::env::var("FRONTEND_URL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty()),
        // Phase 20B — Le Clonage Massif
        list_github_repos,
        bulk_import_github,
        // Phase 24 — Soft Delete (Corbeille)
        delete_repository,
        // Phase 37B — Fork Local (Le Dédoublement)
        fork_repository,
        // Phase 25 — Service Accounts (L'Acte de Naissance)
        create_service_account,
        // Phase 26A — Merge Requests (Le Katana Croisé)
        mr_repo: mr_repo.clone(),
        create_mr,
        list_mrs,
        get_mr,
        review_mr,
        merge_mr,
        close_mr,
        mr_diff,
        // Phase 37E — Cross-Repo MR (Le Trou de Ver Git)
        create_cross_repo_mr,
        // Phase 28B — ANBU Checkpoints
        create_checkpoint,
        list_checkpoints: list_checkpoints_uc,
        // Phase 27 — ForgeFed (Fédération ActivityPub)
        federation_domain: config.federation_domain.clone(),
        federation_enabled: config.federation_enabled,
        federation_repo: federation_repo.clone(),
        // Phase 33 — Issues/Tickets (Le Parchemin des Doléances)
        issue_repo: issue_repo.clone(),
        create_issue,
        list_issues,
        get_issue,
        update_issue,
        close_issue,
        comment_issue,
        manage_labels,
        // Phase 38 — Notifications (Le Carillon) 🔔
        notification_repo: notification_repo.clone(),
        // Phase 34 — Webhooks (Chakra チャクラ) 🔔
        manage_webhooks: manage_webhooks.clone(),
        emit_webhook: emit_webhook.clone(),
        // Phase 39 — Commit Status API (Le Pont CI/CD) 🌉
        manage_commit_statuses,
        // Phase 40 — Jutsu Runner (CI/CD natif) 🥷⚡
        run_pipeline: run_pipeline.clone(),
        pipeline_repo: pipeline_repo.clone(),
        event_publisher: event_publisher.clone(),
        // Phase 43 — Swarm (Tribunal de Revue Multi-Agents) 🐝
        swarm_repo: swarm_repo.clone(),
        swarm_enabled: swarm_active,
        // Phase 43-D — Merge Guards 🛡️
        merge_guard,
        // Phase 42-pre V2 — Routage LLM dynamique 🧠🔌
        llm_router: Some(llm_router.clone()),
        // Session 8 Ch3 — Journal d'audit générique par dépôt 📒
        repo_audit_repo: repo_audit_repo.clone(),
    };

    // ── Git Bridge HTTP (Phase 12A) ────────────────────
    let git_cgi = match GitCgiBackend::new() {
        Ok(cgi) => {
            info!("\u{2705} Git Bridge HTTP actif (git http-backend)");
            Some(Arc::new(cgi))
        }
        Err(e) => {
            warn!("\u{26a0}\u{fe0f} Git Bridge HTTP desactive — git non trouve: {e}");
            None
        }
    };

    // ── Serveur Axum (REST + Git HTTP) ────────────────
    let rest_addr = SocketAddr::from(([0, 0, 0, 0], config.rest_port));
    let rest_router = if let Some(git_cgi) = git_cgi {
        let git_state = GitHttpState {
            resolve_repo: resolve_repo.clone(),
            vcs_engine: vcs.clone(),
            git_cgi,
            event_publisher: event_publisher.clone(),
            operation_repo: repo.clone(),
            content_store: content_store.clone(),
            workspace_root: std::path::PathBuf::from(&config.vcs_workspace_root),
            // Phase 19A-Git — PAT Auth pour Git HTTP
            auth_service: auth_service.clone(),
            actor_repo: actor_repo.clone(),
            repo_repo: repo_repo.clone(),
            // Phase 27-ter — Federation Push fanout
            federation_service: federation_service.clone(),
            federation_domain: config.federation_domain.clone(),
            // Phase D2 — Protection de branche au push (+ journal d'audit partagé)
            authorize_branch_push: Arc::new(
                application::use_cases::authorize_branch_push::AuthorizeBranchPushUseCase::new(Some(
                    repo_audit_repo.clone(),
                )),
            ),
            // Session 8 Ch3 — Auto-fermeture best-effort des MR Kage Bunshin obsolètes
            mr_repo: mr_repo.clone(),
        };
        create_router(shared_state.clone()).merge(create_git_router(git_state))
    } else {
        create_router(shared_state.clone())
    };
    let rest_listener = TcpListener::bind(rest_addr).await?;

    info!(
        port = config.rest_port,
        "⚡ Axum REST — En écoute sur http://{rest_addr}"
    );

    let rest_server = async {
        axum::serve(rest_listener, rest_router)
            .with_graceful_shutdown(shutdown_signal())
            .await
            .map_err(|e| anyhow::anyhow!("Axum server error: {e}"))
    };

    // ── Phase 24 : Timer de purge automatique (corbeille) ────────────
    {
        let purge = purge_trash.clone();
        let cancel = cancel_token.clone();
        tokio::spawn(async move {
            // Vérifier toutes les 10 minutes (adapté au délai de rétention de 1h)
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(600));
            loop {
                interval.tick().await;
                if cancel.is_cancelled() {
                    info!("🗑️ Purge timer — arrêt demandé");
                    break;
                }
                match purge.execute().await {
                    Ok(n) if n > 0 => {
                        info!("🗑️ Purge: {n} dépôt(s) expiré(s) supprimé(s) définitivement")
                    }
                    Ok(_) => {}
                    Err(e) => warn!("⚠️ Purge automatique échouée: {e}"),
                }
            }
        });
        info!("⏱️ Timer de purge automatique démarré (toutes les 10 min)");
    }

    // ── Phase 32 : Inbox Worker — Boucle de traitement des activités entrantes ──
    if config.federation_enabled {
        let fed_repo = federation_repo.clone();
        let cancel = cancel_token.clone();
        tokio::spawn(async move {
            let worker =
                infrastructure::federation::inbox_worker::InboxWorker::new(fed_repo, cancel);
            worker.run().await;
        });
        info!("📥 Inbox Worker démarré (Phase 32 — poll 30s, batch 20, Poison Pill safe)");
    }

    // ── Phase 34 : Chakra Consumer + Retry Worker ───────────────
    if config.chakra_enabled {
        let chakra_dispatcher = Arc::new(ChakraDispatcher::new(
            redis_cache.clone(),
            webhook_repo.clone(),
            config.federation_domain.clone(),
            config.chakra_allow_local,
        ));

        // Chakra Consumer (Kafka → HTTP dispatch)
        match ChakraConsumer::new(
            &config.kafka_brokers,
            &config.chakra_topic,
            &config.chakra_consumer_group,
            cancel_token.clone(),
            config.chakra_worker_count,
        ) {
            Ok(consumer) => {
                let dispatcher_clone = chakra_dispatcher.clone();
                tokio::spawn(async move {
                    if let Err(e) = consumer.start(dispatcher_clone).await {
                        error!("❌ Chakra Consumer crashé: {e}");
                    }
                });
                info!(
                    "🔔 Chakra Consumer démarré (Phase 34 — {} workers)",
                    config.chakra_worker_count
                );
            }
            Err(e) => {
                warn!("⚠️ Chakra Consumer non disponible: {e}");
            }
        }

        // Chakra Retry Worker (Redis ZSET → backoff exponentiel)
        let retry_worker = ChakraRetryWorker::new(
            redis_cache.clone(),
            chakra_dispatcher.clone(),
            webhook_repo.clone(),
            cancel_token.clone(),
        );
        tokio::spawn(async move {
            retry_worker.start().await;
        });
        info!("🔄 Chakra Retry Worker démarré (Phase 34 — poll 10s, backoff exponentiel)");
    }

    // ── Phase 40 : Jutsu Consumer (Kafka → Docker CI/CD) ───────────
    if config.jutsu_enabled {
        if let Some(run_pipeline_uc) = run_pipeline.clone() {
            let jutsu_max_poll_ms = domain::entities::poll_interval::jutsu_max_poll_interval_ms(
                config.jutsu_pipeline_timeout_secs,
                config.kafka_max_poll_interval_ms,
            );
            let jutsu_workers =
                domain::entities::poll_interval::effective_worker_count(config.jutsu_worker_count);
            match JutsuConsumer::new(
                &config.kafka_brokers,
                &config.jutsu_topic,
                &config.jutsu_consumer_group,
                jutsu_max_poll_ms,
                cancel_token.clone(),
            ) {
                Ok(consumer) => {
                    let workspace_root = std::path::PathBuf::from(&config.vcs_workspace_root);
                    let vcs_for_jutsu: Arc<dyn domain::ports::vcs_engine::VcsEngine> = vcs.clone();

                    tokio::spawn(consumer.run(
                        run_pipeline_uc,
                        parse_jutsu.clone(),
                        vcs_for_jutsu,
                        repo_repo.clone()
                            as Arc<dyn domain::ports::repo_repository::RepoRepository>,
                        pipeline_repo.clone(), // Phase 42-pre-Fix : garde d'idempotence
                        workspace_root,
                        jutsu_workers,
                    ));
                    info!(
                        workers = jutsu_workers,
                        max_poll_interval_ms = jutsu_max_poll_ms,
                        topic = %config.jutsu_topic,
                        "🥷 Jutsu Consumer démarré (Phase 40/D7 — {} workers, max.poll.interval.ms={}ms, topic: {})",
                        jutsu_workers, jutsu_max_poll_ms, config.jutsu_topic
                    );
                }
                Err(e) => {
                    warn!("⚠️ Jutsu Consumer non disponible: {e}");
                }
            }
        } else {
            warn!("⚠️ Jutsu Consumer non démarré — Docker non disponible");
        }
    }

    // ── Phase 41 : Kage Bunshin Consumer (Kafka → Auto-Healing) ─────
    if config.kage_bunshin_enabled {
        if let (Some(llm), Some(runner)) = (kage_bunshin_llm.clone(), container_runner.clone()) {
            let kage_bunshin_uc = Arc::new(
                application::use_cases::kage_bunshin::KageBunshinUseCase::new(
                    llm,
                    sensei_local_llm.clone(), // Phase 42-pre-Fix : repli local (confidentialité)
                    pipeline_repo.clone(),
                    runner,
                    std::time::Duration::from_secs(config.kage_bunshin_shadow_timeout_secs),
                    config.kage_bunshin_confidence_threshold,
                )
                // Phase 42-pre V2 — surcharge du routage LLM par dépôt.
                .with_llm_router(llm_router.clone()),
            );
            let kb_max_poll_ms = domain::entities::poll_interval::kage_bunshin_max_poll_interval_ms(
                config.kage_bunshin_heal_timeout_secs,
                config.kafka_max_poll_interval_ms,
            );
            let kb_workers = domain::entities::poll_interval::effective_worker_count(
                config.kage_bunshin_worker_count,
            );

            match kage_bunshin_consumer::KageBunshinConsumer::new(
                &config.kafka_brokers,
                &config.kage_bunshin_topic,
                &config.kage_bunshin_consumer_group,
                kb_max_poll_ms,
                cancel_token.clone(),
            ) {
                Ok(consumer) => {
                    // Phase 43 (Q4) — les MR auto-fix passent devant le Tribunal.
                    let consumer = consumer
                        .with_swarm_publisher(if swarm_active { event_publisher.clone() } else { None })
                        // Phase D1 — CI du commit shadow (MR auto-fix protégée par les Merge Guards).
                        .with_pipeline_publisher(event_publisher.clone());
                    let workspace_root = std::path::PathBuf::from(&config.vcs_workspace_root);
                    let vcs_for_kb: Arc<dyn domain::ports::vcs_engine::VcsEngine> = vcs.clone();

                    tokio::spawn(consumer.run(
                        kage_bunshin_uc,
                        finalize_pipeline.clone(), // Phase 42-pre-Fix
                        pipeline_repo.clone(),
                        vcs_for_kb,
                        repo_repo.clone()
                            as Arc<dyn domain::ports::repo_repository::RepoRepository>,
                        mr_repo.clone(),
                        actor_repo.clone(),
                        notification_repo.clone(), // Phase 42-pre-Fix — notif MR auto-fix
                        workspace_root,
                        kb_workers,
                    ));
                    info!(
                        workers = kb_workers,
                        max_poll_interval_ms = kb_max_poll_ms,
                        topic = %config.kage_bunshin_topic,
                        "🥷 Kage Bunshin Consumer démarré (Phase 41/D7 — {} workers, max.poll.interval.ms={}ms, topic: {})",
                        kb_workers, kb_max_poll_ms, config.kage_bunshin_topic
                    );
                }
                Err(e) => {
                    warn!("⚠️ Kage Bunshin Consumer non disponible: {e}");
                }
            }
        } else {
            warn!("⚠️ Kage Bunshin non démarré — aucun LLM routé ou Docker non disponible");
        }
    } else {
        info!("ℹ️ Kage Bunshin désactivé par configuration (KAGE_BUNSHIN_ENABLED=false)");
    }

    // ── Phase 42-pre-Fix : Watchdog Kage Bunshin ───────────────────────
    // Toujours actif : expire aussi les heals orphelins hérités d'un
    // redémarrage ou d'un consumer indisponible (pipeline « running » à vie).
    tokio::spawn(kage_bunshin_watchdog::run(
        finalize_pipeline.clone(),
        std::time::Duration::from_secs(config.kage_bunshin_heal_timeout_secs),
        cancel_token.clone(),
    ));

    // ── Phase 43 : Swarm Consumer + Watchdog (Kafka → Tribunal) 🐝 ───────
    if swarm_active {
        let swarm_max_poll_ms = domain::entities::poll_interval::swarm_max_poll_interval_ms(
            config.swarm_run_timeout_secs,
            config.swarm_agent_timeout_secs,
            swarm_workers,
            swarm_has_local_bottleneck,
            config.kafka_max_poll_interval_ms,
        );
        match swarm_consumer::SwarmConsumer::new(
            &config.kafka_brokers,
            &config.swarm_topic,
            &config.swarm_consumer_group,
            swarm_max_poll_ms,
            cancel_token.clone(),
        ) {
            Ok(consumer) => {
                tokio::spawn(consumer.run(swarm_review.clone(), swarm_workers));
                info!(
                    workers = swarm_workers,
                    max_poll_interval_ms = swarm_max_poll_ms,
                    topic = %config.swarm_topic,
                    "🐝 Swarm Consumer démarré (Phase 43/D7 — {} workers, max.poll.interval.ms={}ms, topic: {})",
                    swarm_workers, swarm_max_poll_ms, config.swarm_topic
                );
            }
            Err(e) => warn!("⚠️ Swarm Consumer non disponible: {e}"),
        }
    }
    // Toujours actif : expire aussi les runs orphelins hérités d'un redémarrage.
    tokio::spawn(swarm_consumer::run_watchdog(
        swarm_repo.clone(),
        swarm_status_reporter.clone(),
        std::time::Duration::from_secs(config.swarm_run_timeout_secs),
        cancel_token.clone(),
    ));

    // ── Serveur Tonic (gRPC / Ninpo) ───────────────
    let grpc_addr = SocketAddr::from(([0, 0, 0, 0], config.grpc_port));
    let shinobi_service = ShinobiServiceImpl::new(shared_state);

    info!(
        port = config.grpc_port,
        "⚡ Tonic gRPC (Ninpo) — En écoute sur http://{grpc_addr}"
    );

    let grpc_server = async {
        tonic::transport::Server::builder()
            .add_service(ShinobiServiceServer::new(shinobi_service))
            .serve_with_shutdown(grpc_addr, shutdown_signal())
            .await
            .map_err(|e| anyhow::anyhow!("Tonic server error: {e}"))
    };

    // ── Agent Tensai : Consumer Kafka (optionnel) ──
    let tensai_consumer_handle = if config.tensai_consumer_enabled {
        match (
            &content_store,
            KafkaEventConsumer::new(
                &config.kafka_brokers,
                &config.kafka_topic,
                &config.kafka_consumer_group,
                cancel_token.clone(),
            ),
        ) {
            (Some(cs), Ok(consumer)) => {
                let analyzer = Arc::new(AnalyzeOperationUseCase::new(
                    cs.clone(),
                    Arc::new(MultiChunker::new()),
                    Some(chunk_repo.clone()), // Phase 6B — Persistence des chunks
                    embedding_service.clone(), // Phase 7A — Embedding vectoriel
                    event_publisher.clone(),  // Phase 7B — Re-publication analysis-complete
                ));

                info!(
                    topic = %config.kafka_topic,
                    group = %config.kafka_consumer_group,
                    "🧠 Tensai Agent IA — Consumer Kafka actif"
                );

                let handle = tokio::spawn(async move {
                    let handler: domain::ports::event_consumer::OperationHandler =
                        Box::new(move |operation| {
                            let analyzer = analyzer.clone();
                            async move {
                                match analyzer.execute(&operation).await {
                                    Ok(_outcome) => {
                                        // Le logging est déjà fait dans le use case.
                                    }
                                    Err(e) => {
                                        warn!(
                                            operation_id = %operation.id,
                                            error = %e,
                                            "⚠️ Tensai — Erreur d'analyse sémantique"
                                        );
                                    }
                                }
                            }
                            .boxed()
                        });

                    if let Err(e) = consumer.start(handler).await {
                        error!("❌ Tensai Consumer terminé avec erreur: {e}");
                    }
                });

                Some(handle)
            }
            (None, _) => {
                warn!("⚠️ Tensai Consumer désactivé — IPFS (ContentStore) non disponible");
                None
            }
            (_, Err(e)) => {
                warn!("⚠️ Tensai Consumer désactivé — Kafka non disponible: {e}");
                None
            }
        }
    } else {
        info!("ℹ️ Tensai Consumer désactivé par configuration (TENSAI_CONSUMER_ENABLED=false)");
        None
    };

    // ── Agent Oracle : Consumer Kafka analysis-complete (Phase 9) ──
    let oracle_consumer_handle = if config.oracle_consumer_enabled {
        match (
            &content_store,
            &llm_service,
            OracleKafkaConsumer::new(
                &config.kafka_brokers,
                &config.kafka_analysis_topic, // Écoute le topic analysis-complete
                &config.oracle_consumer_group,
                cancel_token.clone(),
            ),
        ) {
            (Some(cs), Some(llm), Ok(consumer)) => {
                let reviewer = Arc::new(
                    ReviewOperationUseCase::new(
                        repo.clone(),
                        vcs.clone(),
                        llm.clone(),
                        review_repo.clone(),
                        cs.clone(),
                        // Phase 42 — Privacy Shield : politique du dépôt + repli local
                        repo_repo.clone() as Arc<dyn domain::ports::repo_repository::RepoRepository>,
                        oracle_local_llm.clone(),
                    )
                    // Phase 42-pre V2 — surcharge du routage LLM par dépôt.
                    .with_llm_router(llm_router.clone()),
                );

                info!(
                    topic = %config.kafka_analysis_topic,
                    group = %config.oracle_consumer_group,
                    model = %llm.model_name(),
                    provider = %llm.provider(),
                    "🔮 Oracle Reviewer — Consumer Kafka actif"
                );

                let handle = tokio::spawn(async move {
                    let handler: infrastructure::events::oracle_consumer::OracleHandler = Box::new(
                        move |operation_id| {
                            let reviewer = reviewer.clone();
                            async move {
                                match reviewer.execute(operation_id).await {
                                    Ok(application::use_cases::review_operation::ReviewOutcome::Reviewed { review_id, duration_ms, .. }) => {
                                        info!(
                                            operation_id = %operation_id,
                                            review_id = %review_id,
                                            duration_ms,
                                            "🔮 Oracle — Review produite avec succès"
                                        );
                                    }
                                    Ok(application::use_cases::review_operation::ReviewOutcome::Skipped { reason, .. }) => {
                                        info!(
                                            operation_id = %operation_id,
                                            reason = %reason,
                                            "🔮 Oracle — Opération ignorée"
                                        );
                                    }
                                    Err(e) => {
                                        warn!(
                                            operation_id = %operation_id,
                                            error = %e,
                                            "⚠️ Oracle — Erreur de code review"
                                        );
                                    }
                                }
                            }
                            .boxed()
                        },
                    );

                    if let Err(e) = consumer.start(handler).await {
                        error!("❌ Oracle Consumer terminé avec erreur: {e}");
                    }
                });

                Some(handle)
            }
            (None, _, _) => {
                warn!("⚠️ Oracle Consumer désactivé — IPFS (ContentStore) non disponible");
                None
            }
            (_, None, _) => {
                warn!("⚠️ Oracle Consumer désactivé — Ollama (LlmService) non disponible");
                None
            }
            (_, _, Err(e)) => {
                warn!("⚠️ Oracle Consumer désactivé — Kafka non disponible: {e}");
                None
            }
        }
    } else {
        info!("ℹ️ Oracle Consumer désactivé par configuration (ORACLE_CONSUMER_ENABLED=false)");
        None
    };

    // ── Lancement simultané ────────────────────────
    tokio::select! {
        result = rest_server => {
            if let Err(e) = result {
                error!("Serveur REST terminé avec erreur: {e}");
            }
        }
        result = grpc_server => {
            if let Err(e) = result {
                error!("Serveur gRPC terminé avec erreur: {e}");
            }
        }
    }

    // ── Shutdown ────────────────────────────────────
    // Annuler le token pour arrêter les consumers.
    cancel_token.cancel();

    // Attendre la fin du consumer Tensai (si actif).
    if let Some(handle) = tensai_consumer_handle {
        info!("🛑 Attente de l'arrêt du consumer Tensai...");
        let _ = handle.await;
    }

    // Attendre la fin du consumer Oracle (si actif).
    if let Some(handle) = oracle_consumer_handle {
        info!("🛑 Attente de l'arrêt du consumer Oracle...");
        let _ = handle.await;
    }

    info!("Taijutsu — Shutdown complet");
    Ok(())
}

/// Signal de shutdown gracieux (Ctrl+C).
async fn shutdown_signal() {
    tokio::signal::ctrl_c()
        .await
        .expect("Impossible d'installer le handler Ctrl+C");
    info!("🛑 Signal d'arrêt reçu — shutdown gracieux en cours...");
}

/// Affiche la bannière de démarrage SHINOBI.
fn print_banner() {
    let banner = r#"
    ╔═══════════════════════════════════════════════════════════════╗
    ║                                                               ║
    ║   ███████╗██╗  ██╗██╗███╗   ██╗ ██████╗ ██████╗ ██╗           ║
    ║   ██╔════╝██║  ██║██║████╗  ██║██╔═══██╗██╔══██╗██║           ║
    ║   ███████╗███████║██║██╔██╗ ██║██║   ██║██████╔╝██║           ║
    ║   ╚════██║██╔══██║██║██║╚██╗██║██║   ██║██╔══██╗██║           ║
    ║   ███████║██║  ██║██║██║ ╚████║╚██████╔╝██████╔╝██║           ║
    ║   ╚══════╝╚═╝  ╚═╝╚═╝╚═╝  ╚═══╝ ╚═════╝ ╚═════╝ ╚═╝           ║
    ║                                                               ║
    ║   ⚙️  TAIJUTSU — Moteur Central v0.9.0                        ║
    ║   ⚡ Ninpo (gRPC) + Axum (REST) + Prometheus                  ║
    ║   🧬 RAG Vectoriel (Nomic-Embed-Text-v1.5 + pgvector)          ║
    ║   🧠 Tensai Polyglotte — Rust·TS·TSX·CSS·Python                ║
    ║   🔮 Oracle Reviewer — Code Review IA (Ollama)                 ║
    ║   🥷 Next-Gen VCS for Human/AI Collaboration                   ║
    ║                                                               ║
    ╚═══════════════════════════════════════════════════════════════╝
    "#;
    println!("{banner}");
}

// ── Backfill CLI (Phase 7B) ────────────────────────────────────────
//
// Re-analyse toutes les opérations existantes avec le pipeline d'embedding.
// Idempotent : delete_by_operation() est appelé avant save_chunks().
//
// Usage : cargo run -- backfill

async fn run_backfill(
    repo: Arc<PostgresOperationRepository>,
    content_store: Option<Arc<dyn domain::ports::content_store::ContentStore>>,
    chunk_repo: Arc<dyn domain::ports::chunk_repository::ChunkRepository>,
    embedding_service: Option<Arc<dyn domain::ports::embedding_service::EmbeddingService>>,
    event_publisher: Option<Arc<dyn domain::ports::event_publisher::EventPublisher>>,
) -> anyhow::Result<()> {
    info!("\n📦 BACKFILL MODE — Re-analyse de toutes les opérations existantes");

    let cs = match content_store {
        Some(cs) => cs,
        None => {
            error!("❌ Backfill impossible — IPFS (ContentStore) non disponible");
            return Ok(());
        }
    };

    // Charger toutes les opérations existantes du dépôt par défaut.
    let operations = repo.list_recent(&DEFAULT_REPO_ID, 10_000).await?;
    let total = operations.len();

    info!(total_operations = total, "Opérations chargées");

    let analyzer = AnalyzeOperationUseCase::new(
        cs,
        Arc::new(MultiChunker::new()),
        Some(chunk_repo),
        embedding_service,
        event_publisher,
    );

    let mut analyzed = 0usize;
    let mut skipped = 0usize;
    let mut errors = 0usize;

    for (i, operation) in operations.iter().enumerate() {
        let progress = format!("[{}/{}]", i + 1, total);

        match analyzer.execute(operation).await {
            Ok(application::use_cases::analyze_operation::AnalysisOutcome::Analyzed(report)) => {
                info!(
                    progress = %progress,
                    operation_id = %operation.id,
                    chunks = report.total_chunks,
                    duration_ms = report.duration_ms,
                    "✅ Backfill — Opération analysée"
                );
                analyzed += 1;
            }
            Ok(application::use_cases::analyze_operation::AnalysisOutcome::Skipped {
                reason,
                ..
            }) => {
                info!(
                    progress = %progress,
                    operation_id = %operation.id,
                    reason = %reason,
                    "⏭️ Backfill — Opération skip"
                );
                skipped += 1;
            }
            Err(e) => {
                warn!(
                    progress = %progress,
                    operation_id = %operation.id,
                    error = %e,
                    "⚠️ Backfill — Erreur"
                );
                errors += 1;
            }
        }
    }

    info!(total, analyzed, skipped, errors, "\n🏁 BACKFILL TERMINÉ");

    Ok(())
}
