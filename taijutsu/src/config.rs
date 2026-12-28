//! Configuration centralisée du serveur Taijutsu.
//!
//! Charge les variables d'environnement via `dotenvy` (.env en dev,
//! variables système en production). Fail-fast si une variable
//! critique est absente.

use std::env;

/// Configuration complète du serveur Taijutsu.
#[derive(Debug, Clone)]
pub struct Config {
    /// URL de connexion PostgreSQL (Fūinjutsu).
    pub database_url: String,

    /// URL de connexion Redis (cache + verrous distribués).
    pub redis_url: String,

    /// Port du serveur REST (Axum). Défaut: 3000.
    pub rest_port: u16,

    /// Port du serveur gRPC / Ninpo (Tonic). Défaut: 50051.
    pub grpc_port: u16,

    /// Répertoire racine du workspace VCS (jj-lib).
    pub vcs_workspace_root: String,

    /// Brokers Kafka (Nen). Défaut: "localhost:9092".
    pub kafka_brokers: String,

    /// Topic Kafka pour les événements VCS. Défaut: "shinobi.vcs.operations".
    pub kafka_topic: String,

    /// Topic Kafka pour les événements analysis-complete (Phase 7B).
    /// Défaut: "shinobi.tensai.analysis-complete".
    /// Topic dédié, séparé du topic VCS pour éviter la boucle infinie.
    pub kafka_analysis_topic: String,

    /// Surcharge globale optionnelle de `max.poll.interval.ms` (en ms, borné à
    /// `[300_000, 86_400_000]`) pour Swarm, Jutsu et Kage Bunshin (Phase D7).
    /// `None` (vide) = calcul automatique à partir des timeouts métier.
    pub kafka_max_poll_interval_ms: Option<u64>,

    /// URL de l'API RPC IPFS / Kubo (Genjutsu). Défaut: "http://127.0.0.1:5001".
    pub ipfs_api_url: String,

    /// Consumer group Kafka pour l'agent Tensai. Défaut: "shinobi-tensai-analyzer".
    pub kafka_consumer_group: String,

    /// Activer/désactiver le consumer Tensai. Défaut: true.
    pub tensai_consumer_enabled: bool,

    /// Activer/désactiver l'embedding vectoriel (Phase 7A). Défaut: true.
    pub embedding_enabled: bool,

    /// Nombre de dimensions d'embedding (Matryoshka). Défaut: 256.
    pub embedding_dimensions: usize,

    /// URL du serveur Ollama Docker (LLM local — Oracle). Défaut: "http://localhost:11435".
    pub ollama_url: String,

    /// Modèle Ollama à utiliser (Oracle). Défaut: "granite3.1-dense:2b".
    pub ollama_model: String,

    /// Fenêtre de contexte (`num_ctx`) pour Ollama #1 (Oracle + Swarm, Phase D7-fix).
    /// Défaut : `8192` (aligné sur le budget local 24 ko ; borné à `[1024, 131_072]`).
    pub ollama_num_ctx: u32,

    /// Activer/désactiver le consumer Oracle. Défaut: true.
    pub oracle_consumer_enabled: bool,

    /// Consumer group Kafka pour l'agent Oracle. Défaut: "shinobi-oracle-reviewer".
    pub oracle_consumer_group: String,

    // ── Phase 15 — Sensei (先生) ──────────────────────────────────────
    /// Activer/désactiver l'agent Sensei (chat conversationnel). Défaut: true.
    pub sensei_enabled: bool,

    /// URL du serveur Ollama #2 pour Sensei (instance séparée de l'Oracle).
    /// Défaut: "http://localhost:11436".
    pub sensei_ollama_url: String,

    /// Modèle Ollama pour Sensei (conversationnel, spécialisé code).
    /// Défaut: "qwen2.5-coder:7b".
    pub sensei_ollama_model: String,

    // ── Phase 19A — Auth & RBAC ───────────────────────────────────────
    /// Secret JWT pour signer les tokens (HS256). ≥32 caractères recommandé.
    /// Défaut: "shinobi-dev-secret-change-me-in-production!" (dev uniquement).
    pub jwt_secret: String,

    /// Durée de validité des JWT en secondes. Défaut: 604800 (7 jours).
    pub jwt_duration_secs: i64,

    /// Politique de l'attribut `Secure` sur le cookie `shinobi_jwt` (Phase P6).
    /// Valeurs : `auto` (défaut, via `X-Forwarded-Proto: https`), `true`, `false`.
    pub cookie_secure: presentation::rest::auth_middleware::CookieSecure,

    // ── Phase 20 — GitHub OAuth ────────────────────────────────────
    /// GitHub OAuth Application Client ID (optionnel).
    /// Si absent, les routes OAuth sont désactivées (graceful degradation).
    pub github_client_id: Option<String>,

    /// GitHub OAuth Application Client Secret (optionnel).
    pub github_client_secret: Option<String>,

    // ── Phase 27 — ForgeFed (Fédération) ──────────────────────
    /// Domaine public de l'instance pour la fédération ActivityPub.
    /// Utilisé pour construire les URIs ActivityPub (ex: `https://{domain}/actors/{handle}`).
    /// Défaut: "localhost:3000" (dev).
    pub federation_domain: String,

    /// Activer/désactiver la fédération ActivityPub. Défaut: false.
    pub federation_enabled: bool,

    // ── Phase 34 — Chakra (Webhooks) ─────────────────────────────────
    /// Activer/désactiver le système Chakra (webhooks). Défaut: true.
    pub chakra_enabled: bool,

    /// Topic Kafka pour les événements webhook. Défaut: "shinobi.events.webhooks".
    pub chakra_topic: String,

    /// Consumer group Kafka pour le dispatcher Chakra. Défaut: "shinobi-chakra-dispatcher".
    pub chakra_consumer_group: String,

    /// Nombre de workers dans le pool Chakra. Défaut: 4.
    pub chakra_worker_count: usize,

    /// Nombre maximum de webhooks par dépôt. Défaut: 20.
    pub chakra_max_webhooks_per_repo: usize,

    /// Autoriser les webhooks vers localhost (dev only). Défaut: false.
    pub chakra_allow_local: bool,

    // ── Phase 40 — Jutsu Runner (CI/CD natif) 🥷⚡ ─────────────────
    /// Activer/désactiver le Jutsu Runner. Défaut: true.
    pub jutsu_enabled: bool,

    /// Topic Kafka pour les événements pipeline. Défaut: "shinobi.jutsu.pipeline".
    pub jutsu_topic: String,

    /// Consumer group Kafka pour le Jutsu Runner. Défaut: "shinobi-jutsu-runner".
    pub jutsu_consumer_group: String,

    /// Nombre de workers dans le pool Jutsu. Défaut: 2.
    pub jutsu_worker_count: usize,

    /// Timeout par stage en secondes. Défaut: 600 (10 min).
    pub jutsu_stage_timeout_secs: u64,

    /// Timeout global par pipeline en secondes. Défaut: 1800 (30 min).
    pub jutsu_pipeline_timeout_secs: u64,

    // ── Phase 41 — Kage Bunshin (影分身) Auto-Healing 🥷⚡ ─────────
    /// Activer/désactiver le Kage Bunshin auto-healing. Défaut: true.
    pub kage_bunshin_enabled: bool,

    /// Topic Kafka dédié pour les demandes Kage Bunshin.
    /// Défaut: "shinobi.jutsu.kage-bunshin".
    /// Vegapunk Tweak #10 : file séparée des workers pipeline.
    pub kage_bunshin_topic: String,

    /// Consumer group Kafka Kage Bunshin. Défaut: "shinobi-kage-bunshin".
    pub kage_bunshin_consumer_group: String,

    /// Nombre de workers Kage Bunshin. Défaut: 1.
    /// Un seul worker suffit (l'inférence LLM est séquentielle).
    pub kage_bunshin_worker_count: usize,

    /// Timeout du shadow re-run en secondes. Défaut: 120 (2 min).
    /// Vegapunk Tweak #5 : timeout strict anti-boucle infinie.
    pub kage_bunshin_shadow_timeout_secs: u64,

    /// Seuil de confiance minimum pour appliquer un patch. Défaut: 0.5.
    pub kage_bunshin_confidence_threshold: f32,

    /// Phase 42-pre-Fix — Délai max d'un heal avant expiration par le
    /// watchdog (stage → failure, pipeline finalisé). Défaut: 600 (10 min).
    pub kage_bunshin_heal_timeout_secs: u64,

    // ── Phase 43 — Swarm : Tribunal Multi-Agents 🐝⚖️ ──────────────
    /// Active le consumer du Swarm. Défaut: true.
    pub swarm_enabled: bool,
    /// Topic Kafka des demandes de jugement. Défaut: "shinobi.jutsu.swarm".
    pub swarm_topic: String,
    /// Consumer group du Swarm. Défaut: "shinobi-swarm".
    pub swarm_consumer_group: String,
    /// Nombre de workers du Swarm. Défaut: 1.
    pub swarm_worker_count: usize,
    /// Délai maximal de réponse par juge en secondes (Phase D7). Défaut: 240.
    pub swarm_agent_timeout_secs: u64,
    /// Délai max d'inactivité d'une délibération avant expiration par le watchdog. Défaut: 600.
    pub swarm_run_timeout_secs: u64,

    // ── Phase 42-pre — Hub d'Agents (Mercenary Switch) 🧠🔌 ─────────
    /// Clé API Gemini (optionnelle). Si présente, `GEMINI_MODEL` est obligatoire.
    pub gemini_api_key: Option<Secret>,
    /// Modèle Gemini (aucun défaut codé en dur).
    pub gemini_model: Option<String>,
    /// URL racine de l'API Gemini.
    pub gemini_base_url: String,

    /// Clé API OpenAI (optionnelle). Si présente, `OPENAI_MODEL` est obligatoire.
    pub openai_api_key: Option<Secret>,
    /// Modèle OpenAI.
    pub openai_model: Option<String>,
    /// URL racine OpenAI (incluant `/v1`).
    pub openai_base_url: String,

    /// Clé API DeepSeek (optionnelle).
    pub deepseek_api_key: Option<Secret>,
    /// Modèle DeepSeek. Défaut: "deepseek-chat".
    pub deepseek_model: String,
    /// URL racine DeepSeek (incluant `/v1`).
    pub deepseek_base_url: String,

    /// URL vLLM / LM Studio (incluant `/v1`). Si présente, `VLLM_MODEL` est obligatoire.
    pub vllm_base_url: Option<String>,
    /// Modèle servi par vLLM / LM Studio.
    pub vllm_model: Option<String>,
    /// Clé vLLM (optionnelle — `Bearer not-needed` sinon).
    pub vllm_api_key: Option<Secret>,

    /// Route LLM de l'Oracle. Défaut: "ollama".
    pub llm_route_oracle: String,
    /// Route LLM de Sensei. Défaut: "ollama".
    pub llm_route_sensei: String,
    /// Route LLM du Kage Bunshin. Défaut: "auto".
    pub llm_route_kage_bunshin: String,
    /// Route LLM du juge Sannin (Phase 43). Défaut: valeur de `LLM_ROUTE_ORACLE`.
    pub llm_route_sannin: String,
    /// Route LLM du juge Ronin (Phase 43). Défaut: valeur de `LLM_ROUTE_ORACLE`.
    pub llm_route_ronin: String,
    /// Repli automatique distant → Ollama. Défaut: true.
    pub llm_fallback_enabled: bool,
    /// Timeout des API LLM distantes (secondes). Défaut: 120.
    pub llm_external_timeout_secs: u64,
}

// ── Secret — valeur sensible jamais affichée ─────────────────────────────────

/// Chaîne sensible (clé d'API). `Debug`/`Display` affichent `***`.
///
/// `Config` dérive `Debug` : sans ce wrapper, un `{:?}` ferait fuiter les clés.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Accès explicite à la valeur (à n'utiliser que pour l'appel HTTP).
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(***)")
    }
}

impl std::fmt::Display for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("***")
    }
}

impl Config {
    /// Charge la configuration depuis les variables d'environnement.
    ///
    /// Collecte toutes les erreurs de validation et les rapporte
    /// dans un seul message clair au lieu de paniquer sur la première
    /// variable manquante.
    pub fn from_env() -> Result<Self, ConfigError> {
        let mut errors: Vec<String> = Vec::new();

        // ── Variables critiques (sans défaut) ──────────────────
        let database_url = require_env("DATABASE_URL", &mut errors);

        // ── Variables avec défaut ──────────────────────────────
        let config = Self {
            database_url: database_url.unwrap_or_default(),
            redis_url: env_or("REDIS_URL", "redis://127.0.0.1:6379"),
            rest_port: env_parse("REST_PORT", 3000),
            grpc_port: env_parse("GRPC_PORT", 50051),
            vcs_workspace_root: env_or("VCS_WORKSPACE_ROOT", "./workspace"),
            kafka_brokers: env_or("KAFKA_BROKERS", "localhost:9092"),
            kafka_topic: env_or("KAFKA_TOPIC", "shinobi.vcs.operations"),
            kafka_analysis_topic: env_or("KAFKA_ANALYSIS_TOPIC", "shinobi.tensai.analysis-complete"),
            kafka_max_poll_interval_ms: parse_opt_u64(
                env_opt("KAFKA_MAX_POLL_INTERVAL_MS").as_deref(),
                "KAFKA_MAX_POLL_INTERVAL_MS",
            ),
            ipfs_api_url: env_or("IPFS_API_URL", "http://127.0.0.1:5001"),
            kafka_consumer_group: env_or("KAFKA_CONSUMER_GROUP", "shinobi-tensai-analyzer"),
            tensai_consumer_enabled: env_bool("TENSAI_CONSUMER_ENABLED", true),
            embedding_enabled: env_bool("EMBEDDING_ENABLED", true),
            embedding_dimensions: env_parse("EMBEDDING_DIMENSIONS", 256),
            ollama_url: env_or("OLLAMA_URL", "http://localhost:11435"),
            ollama_model: env_or("OLLAMA_MODEL", "granite3-dense:2b"),
            // Phase D7-fix — parse défensif (absent/vide/invalide → défaut 8192).
            ollama_num_ctx: parse_u32_with_default(
                env_opt("OLLAMA_NUM_CTX").as_deref(),
                "OLLAMA_NUM_CTX",
                infrastructure::llm::ollama_service::DEFAULT_OLLAMA_NUM_CTX,
            ),
            oracle_consumer_enabled: env_bool("ORACLE_CONSUMER_ENABLED", true),
            oracle_consumer_group: env_or("ORACLE_CONSUMER_GROUP", "shinobi-oracle-reviewer"),
            // ── Phase 15 — Sensei ────────────────────────
            sensei_enabled: env_bool("SENSEI_ENABLED", true),
            sensei_ollama_url: env_or("SENSEI_OLLAMA_URL", "http://localhost:11436"),
            sensei_ollama_model: env_or("SENSEI_OLLAMA_MODEL", "smollm2:1.7b"),
            // ── Phase 19A — Auth ────────────────────────
            jwt_secret: env_or("JWT_SECRET", "shinobi-dev-secret-change-me-in-production!"),
            jwt_duration_secs: env_parse("JWT_DURATION_SECS", 604_800), // 7 days
            cookie_secure: parse_cookie_secure(env_opt("COOKIE_SECURE").as_deref()),
            // ── Phase 20 — GitHub OAuth ────────────────────
            github_client_id: env::var("GITHUB_CLIENT_ID").ok(),
            github_client_secret: env::var("GITHUB_CLIENT_SECRET").ok(),
            // ── Phase 27 — ForgeFed ────────────────────────
            federation_domain: sanitize_federation_domain(
                &env_or("FEDERATION_DOMAIN", "localhost:3000"),
            ),
            federation_enabled: env_bool("FEDERATION_ENABLED", false),
            // ── Phase 34 — Chakra (Webhooks) ────────────────
            chakra_enabled: env_bool("CHAKRA_ENABLED", true),
            chakra_topic: env_or("CHAKRA_TOPIC", "shinobi.events.webhooks"),
            chakra_consumer_group: env_or("CHAKRA_CONSUMER_GROUP", "shinobi-chakra-dispatcher"),
            chakra_worker_count: env_parse("CHAKRA_WORKER_COUNT", 4),
            chakra_max_webhooks_per_repo: env_parse("CHAKRA_MAX_WEBHOOKS_PER_REPO", 20),
            chakra_allow_local: env_bool("CHAKRA_ALLOW_LOCAL", false),
            // ── Phase 40 — Jutsu Runner (CI/CD natif) 🥷⚡ ────
            jutsu_enabled: env_bool("JUTSU_ENABLED", true),
            jutsu_topic: env_or("JUTSU_TOPIC", "shinobi.jutsu.pipeline"),
            jutsu_consumer_group: env_or("JUTSU_CONSUMER_GROUP", "shinobi-jutsu-runner"),
            jutsu_worker_count: env_parse("JUTSU_WORKER_COUNT", 2),
            jutsu_stage_timeout_secs: env_parse("JUTSU_STAGE_TIMEOUT_SECS", 600),
            jutsu_pipeline_timeout_secs: env_parse("JUTSU_PIPELINE_TIMEOUT_SECS", 1800),
            // ── Phase 41 — Kage Bunshin (影分身) 🥷⚡ ───────────────
            kage_bunshin_enabled: env_bool("KAGE_BUNSHIN_ENABLED", true),
            kage_bunshin_topic: env_or("KAGE_BUNSHIN_TOPIC", "shinobi.jutsu.kage-bunshin"),
            kage_bunshin_consumer_group: env_or("KAGE_BUNSHIN_CONSUMER_GROUP", "shinobi-kage-bunshin"),
            kage_bunshin_worker_count: env_parse("KAGE_BUNSHIN_WORKER_COUNT", 1),
            kage_bunshin_shadow_timeout_secs: env_parse("KAGE_BUNSHIN_SHADOW_TIMEOUT_SECS", 120),
            // Phase D4 — défaut partagé avec le use case (source unique).
            kage_bunshin_confidence_threshold: env_parse(
                "KAGE_BUNSHIN_CONFIDENCE_THRESHOLD",
                application::use_cases::kage_bunshin::DEFAULT_CONFIDENCE_THRESHOLD,
            ),
            kage_bunshin_heal_timeout_secs: env_parse("KAGE_BUNSHIN_TIMEOUT_SECS", 600),
            // ── Phase 43 — Swarm 🐝⚖️ ───────────────────────────────
            swarm_enabled: env_bool("SWARM_ENABLED", true),
            swarm_topic: env_or("SWARM_TOPIC", "shinobi.jutsu.swarm"),
            swarm_consumer_group: env_or("SWARM_CONSUMER_GROUP", "shinobi-swarm"),
            swarm_worker_count: env_parse("SWARM_WORKER_COUNT", 1),
            // Phase D7 — défaut partagé avec le use case (source unique).
            swarm_agent_timeout_secs: env_parse(
                "SWARM_AGENT_TIMEOUT_SECS",
                application::use_cases::swarm_review::DEFAULT_AGENT_TIMEOUT.as_secs(),
            )
            .max(1),
            swarm_run_timeout_secs: env_parse("SWARM_RUN_TIMEOUT_SECS", 600),
            // ── Phase 42-pre — Hub d'Agents 🧠🔌 ────────────────────
            gemini_api_key: env_opt("GEMINI_API_KEY").map(Secret),
            gemini_model: env_opt("GEMINI_MODEL"),
            gemini_base_url: env_or("GEMINI_BASE_URL", "https://generativelanguage.googleapis.com"),
            openai_api_key: env_opt("OPENAI_API_KEY").map(Secret),
            openai_model: env_opt("OPENAI_MODEL"),
            openai_base_url: env_or("OPENAI_BASE_URL", "https://api.openai.com/v1"),
            deepseek_api_key: env_opt("DEEPSEEK_API_KEY").map(Secret),
            deepseek_model: env_or("DEEPSEEK_MODEL", "deepseek-chat"),
            deepseek_base_url: env_or("DEEPSEEK_BASE_URL", "https://api.deepseek.com/v1"),
            vllm_base_url: env_opt("VLLM_BASE_URL"),
            vllm_model: env_opt("VLLM_MODEL"),
            vllm_api_key: env_opt("VLLM_API_KEY").map(Secret),
            llm_route_oracle: env_or("LLM_ROUTE_ORACLE", "ollama"),
            llm_route_sensei: env_or("LLM_ROUTE_SENSEI", "ollama"),
            llm_route_kage_bunshin: env_or("LLM_ROUTE_KAGE_BUNSHIN", "auto"),
            llm_route_sannin: env_or("LLM_ROUTE_SANNIN", &env_or("LLM_ROUTE_ORACLE", "ollama")),
            llm_route_ronin: env_or("LLM_ROUTE_RONIN", &env_or("LLM_ROUTE_ORACLE", "ollama")),
            llm_fallback_enabled: env_bool("LLM_FALLBACK_ENABLED", true),
            llm_external_timeout_secs: env_parse("LLM_EXTERNAL_TIMEOUT_SECS", 120),
        };

        // ── Phase 42-pre — Modèle obligatoire dès qu'un fournisseur est activé ──
        // Aucun nom de modèle distant n'est codé en dur (ils changent trop vite).
        errors.extend(config.validate_llm_hub());

        if !errors.is_empty() {
            return Err(ConfigError {
                missing_vars: errors,
            });
        }

        Ok(config)
    }

    /// Vérifie la cohérence du Hub d'Agents (Phase 42-pre).
    fn validate_llm_hub(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.gemini_api_key.is_some() && self.gemini_model.is_none() {
            errors.push("GEMINI_MODEL (requis quand GEMINI_API_KEY est défini)".to_string());
        }
        if self.openai_api_key.is_some() && self.openai_model.is_none() {
            errors.push("OPENAI_MODEL (requis quand OPENAI_API_KEY est défini)".to_string());
        }
        if self.vllm_base_url.is_some() && self.vllm_model.is_none() {
            errors.push("VLLM_MODEL (requis quand VLLM_BASE_URL est défini)".to_string());
        }
        errors
    }

    /// Construit la configuration du Hub d'Agents pour l'infrastructure.
    pub fn llm_hub_config(&self) -> infrastructure::llm::registry::LlmHubConfig {
        use infrastructure::llm::registry::{LlmHubConfig, RemoteProviderConfig};

        let expose = |s: &Option<Secret>| s.as_ref().map(|k| k.expose().to_string());

        LlmHubConfig {
            gemini: match (&self.gemini_api_key, &self.gemini_model) {
                (Some(_), Some(model)) => Some(RemoteProviderConfig {
                    api_key: expose(&self.gemini_api_key),
                    model: model.clone(),
                    base_url: self.gemini_base_url.clone(),
                }),
                _ => None,
            },
            openai: match (&self.openai_api_key, &self.openai_model) {
                (Some(_), Some(model)) => Some(RemoteProviderConfig {
                    api_key: expose(&self.openai_api_key),
                    model: model.clone(),
                    base_url: self.openai_base_url.clone(),
                }),
                _ => None,
            },
            deepseek: self.deepseek_api_key.as_ref().map(|_| RemoteProviderConfig {
                api_key: expose(&self.deepseek_api_key),
                model: self.deepseek_model.clone(),
                base_url: self.deepseek_base_url.clone(),
            }),
            vllm: match (&self.vllm_base_url, &self.vllm_model) {
                (Some(url), Some(model)) => Some(RemoteProviderConfig {
                    api_key: expose(&self.vllm_api_key),
                    model: model.clone(),
                    base_url: url.clone(),
                }),
                _ => None,
            },
            fallback_enabled: self.llm_fallback_enabled,
            external_timeout: std::time::Duration::from_secs(self.llm_external_timeout_secs),
        }
    }

    /// Affiche un résumé de la configuration au démarrage.
    /// Les secrets sont masqués.
    pub fn log_summary(&self) {
        eprintln!("┌───────────────────────────────────────────────────────────────────────────────");
        eprintln!("│ ⚙️  Configuration Taijutsu");
        eprintln!("├───────────────────────────────────────────────────────────────────────────────");
        eprintln!("│ REST port       : {}", self.rest_port);
        eprintln!("│ gRPC port       : {}", self.grpc_port);
        eprintln!("│ Database        : {}...{}", &self.database_url[..self.database_url.find('@').unwrap_or(20).min(20)], &self.database_url[self.database_url.rfind('/').unwrap_or(0)..]);
        eprintln!("│ Redis           : {}", self.redis_url);
        eprintln!("│ VCS root        : {}", self.vcs_workspace_root);
        let kafka_poll = match self.kafka_max_poll_interval_ms {
            Some(ms) => format!("{}ms (override)", domain::entities::poll_interval::clamp_poll_interval_ms(ms)),
            None => "auto".to_string(),
        };
        eprintln!("│ Kafka           : {} (max.poll.interval: {})", self.kafka_brokers, kafka_poll);
        eprintln!("│ IPFS            : {}", self.ipfs_api_url);
        eprintln!(
            "│ Ollama (Oracle) : {} ({}, num_ctx={})",
            self.ollama_url,
            self.ollama_model,
            infrastructure::llm::ollama_service::clamp_ollama_num_ctx(self.ollama_num_ctx),
        );
        eprintln!("│ Ollama (Sensei) : {} ({})", self.sensei_ollama_url, self.sensei_ollama_model);
        eprintln!("│ JWT secret      : {}...", &self.jwt_secret[..8.min(self.jwt_secret.len())]);
        eprintln!("│ Cookie Secure   : {} (Max-Age: {}s)", self.cookie_secure.as_str(), self.jwt_duration_secs);
        eprintln!("│ Federation      : {} ({})", self.federation_domain, if self.federation_enabled { "enabled" } else { "disabled" });
        eprintln!("│ GitHub OAuth    : {}", if self.github_client_id.is_some() { "configured" } else { "not configured" });
        eprintln!("│ Tensai          : {}", if self.tensai_consumer_enabled { "enabled" } else { "disabled" });
        eprintln!("│ Oracle          : {}", if self.oracle_consumer_enabled { "enabled" } else { "disabled" });
        eprintln!("│ Sensei          : {}", if self.sensei_enabled { "enabled" } else { "disabled" });
        eprintln!("│ Embedding       : {} ({}d)", if self.embedding_enabled { "enabled" } else { "disabled" }, self.embedding_dimensions);
        eprintln!("│ Chakra          : {} ({}w, max {}/repo)", if self.chakra_enabled { "enabled" } else { "disabled" }, self.chakra_worker_count, self.chakra_max_webhooks_per_repo);
        eprintln!("│ Jutsu Runner    : {} ({}w, stage:{}s, pipeline:{}s)", if self.jutsu_enabled { "enabled" } else { "disabled" }, self.jutsu_worker_count, self.jutsu_stage_timeout_secs, self.jutsu_pipeline_timeout_secs);
        let configured = |b: bool| if b { "configured" } else { "-" };
        eprintln!(
            "│ LLM providers   : gemini:{} openai:{} deepseek:{} vllm:{}",
            configured(self.gemini_api_key.is_some()),
            configured(self.openai_api_key.is_some()),
            configured(self.deepseek_api_key.is_some()),
            configured(self.vllm_base_url.is_some()),
        );
        eprintln!(
            "│ LLM routes      : oracle={} sensei={} kage_bunshin={} sannin={} ronin={} (fallback: {}, timeout: {}s)",
            self.llm_route_oracle, self.llm_route_sensei, self.llm_route_kage_bunshin,
            self.llm_route_sannin, self.llm_route_ronin,
            if self.llm_fallback_enabled { "on" } else { "off" }, self.llm_external_timeout_secs,
        );
        eprintln!(
            "│ Swarm           : {} ({}w, agent:{}s, run_timeout:{}s)",
            if self.swarm_enabled { "enabled" } else { "disabled" },
            self.swarm_worker_count,
            self.swarm_agent_timeout_secs,
            self.swarm_run_timeout_secs,
        );
        eprintln!("└───────────────────────────────────────────────────────────────────────────────");
    }
}

// ── Config Error ──────────────────────────────────────────────────────

/// Erreur de configuration — variables d'environnement manquantes.
#[derive(Debug)]
pub struct ConfigError {
    pub missing_vars: Vec<String>,
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "❌ Configuration invalide — variables manquantes :")?;
        for var in &self.missing_vars {
            writeln!(f, "   • {}", var)?;
        }
        writeln!(f, "\n   Consultez .env.example pour la liste complète.")
    }
}

impl std::error::Error for ConfigError {}

// ── Helper functions ──────────────────────────────────────────────────

/// Lit une variable d'environnement requise. Ajoute une erreur si absente.
fn require_env(key: &str, errors: &mut Vec<String>) -> Option<String> {
    match env::var(key) {
        Ok(val) if !val.trim().is_empty() => Some(val),
        _ => {
            errors.push(format!("{} (requis, pas de défaut)", key));
            None
        }
    }
}

/// Lit une variable d'environnement avec valeur par défaut.
fn env_or(key: &str, default: &str) -> String {
    env::var(key).unwrap_or_else(|_| default.to_string())
}

/// Lit une variable optionnelle (absente ou vide → `None`).
fn env_opt(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Parse un `u64` optionnel depuis une variable d'env (absent/vide → `None`,
/// invalide → warning + `None` pour ne jamais bloquer le démarrage).
fn parse_opt_u64(raw: Option<&str>, key: &str) -> Option<u64> {
    let s = raw?.trim();
    if s.is_empty() {
        return None;
    }
    match s.parse::<u64>() {
        Ok(v) => Some(v),
        Err(_) => {
            eprintln!("⚠️  {key} invalide ({s:?}) — calcul automatique utilisé");
            None
        }
    }
}

/// Parse un `u32` optionnel avec défaut (absent/vide → défaut, invalide → warning + défaut).
fn parse_u32_with_default(raw: Option<&str>, key: &str, default: u32) -> u32 {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return default;
    };
    match s.parse::<u32>() {
        Ok(v) => v,
        Err(_) => {
            eprintln!("⚠️  {key} invalide ({s:?}) — défaut {default} utilisé");
            default
        }
    }
}

/// Parse `COOKIE_SECURE` (`auto` | `true` | `false`, Phase P6).
/// Défaut `Auto` si absent, vide ou invalide (avec avertissement).
fn parse_cookie_secure(
    raw: Option<&str>,
) -> presentation::rest::auth_middleware::CookieSecure {
    use presentation::rest::auth_middleware::CookieSecure;
    match CookieSecure::parse(raw) {
        Some(policy) => policy,
        None => {
            eprintln!("⚠️  COOKIE_SECURE invalide ({raw:?}) — défaut 'auto' utilisé");
            CookieSecure::Auto
        }
    }
}

/// Lit et parse une variable d'environnement numérique avec valeur par défaut.
fn env_parse<T: std::str::FromStr>(key: &str, default: T) -> T {
    env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Lit une variable d'environnement booléenne (false/0 = false, sinon = défaut).
fn env_bool(key: &str, default: bool) -> bool {
    env::var(key)
        .map(|v| v != "false" && v != "0")
        .unwrap_or(default)
}

/// Sanitise le domaine fédéré en supprimant schéma, espaces et trailing slash.
///
/// Le `FEDERATION_DOMAIN` doit être un domaine nu (ex: `forge.shinobi.dev`)
/// sans schéma `https://`. Cette fonction corrige les erreurs de copier-coller
/// fréquentes dans `.env` (espaces, schéma inclus, trailing slash).
///
/// ## Exemples
/// - `" https://forge.shinobi.dev "` → `"forge.shinobi.dev"`
/// - `"http://localhost:3000/"` → `"localhost:3000"`
/// - `"localhost:3000"` → `"localhost:3000"` (inchangé)
fn sanitize_federation_domain(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let clean = without_scheme.trim_end_matches('/');
    if clean != trimmed {
        eprintln!(
            "⚠️  FEDERATION_DOMAIN sanitized: {:?} → {:?} (stripped scheme/spaces/slash)",
            raw, clean
        );
    }
    clean.to_string()
}

// ── Tests ─────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_secret_is_redacted_in_debug_and_display() {
        let s = Secret("sk-super-secret".to_string());
        assert_eq!(format!("{s:?}"), "Secret(***)");
        assert_eq!(format!("{s}"), "***");
        assert_eq!(s.expose(), "sk-super-secret");
    }

    #[test]
    fn test_sanitize_plain_domain() {
        assert_eq!(sanitize_federation_domain("localhost:3000"), "localhost:3000");
    }

    #[test]
    fn test_sanitize_strips_https_scheme() {
        assert_eq!(
            sanitize_federation_domain("https://forge.shinobi.dev"),
            "forge.shinobi.dev"
        );
    }

    #[test]
    fn test_sanitize_strips_http_scheme() {
        assert_eq!(
            sanitize_federation_domain("http://localhost:3000"),
            "localhost:3000"
        );
    }

    #[test]
    fn test_sanitize_strips_spaces_and_scheme() {
        assert_eq!(
            sanitize_federation_domain(" https://reliably-recognize-payback.ngrok-free.dev "),
            "reliably-recognize-payback.ngrok-free.dev"
        );
    }

    #[test]
    fn test_sanitize_strips_trailing_slash() {
        assert_eq!(
            sanitize_federation_domain("https://forge.shinobi.dev/"),
            "forge.shinobi.dev"
        );
    }

    #[test]
    fn test_parse_opt_u64_handles_empty_valid_and_invalid() {
        assert_eq!(parse_opt_u64(None, "KAFKA_MAX_POLL_INTERVAL_MS"), None);
        assert_eq!(parse_opt_u64(Some("   "), "KAFKA_MAX_POLL_INTERVAL_MS"), None);
        assert_eq!(parse_opt_u64(Some("1200000"), "KAFKA_MAX_POLL_INTERVAL_MS"), Some(1_200_000));
        assert_eq!(parse_opt_u64(Some(" 900000 "), "KAFKA_MAX_POLL_INTERVAL_MS"), Some(900_000));
        assert_eq!(parse_opt_u64(Some("auto"), "KAFKA_MAX_POLL_INTERVAL_MS"), None);
        assert_eq!(parse_opt_u64(Some("-10"), "KAFKA_MAX_POLL_INTERVAL_MS"), None);
    }

    #[test]
    fn test_parse_u32_with_default_handles_empty_valid_and_invalid() {
        assert_eq!(parse_u32_with_default(None, "OLLAMA_NUM_CTX", 8192), 8192);
        assert_eq!(parse_u32_with_default(Some("  "), "OLLAMA_NUM_CTX", 8192), 8192);
        assert_eq!(parse_u32_with_default(Some("4096"), "OLLAMA_NUM_CTX", 8192), 4096);
        assert_eq!(parse_u32_with_default(Some(" 8192 "), "OLLAMA_NUM_CTX", 4096), 8192);
        assert_eq!(parse_u32_with_default(Some("8k"), "OLLAMA_NUM_CTX", 8192), 8192);
        assert_eq!(parse_u32_with_default(Some("-1"), "OLLAMA_NUM_CTX", 8192), 8192);
    }

    #[test]
    fn test_parse_cookie_secure_defaults_to_auto() {
        use presentation::rest::auth_middleware::CookieSecure;
        assert_eq!(parse_cookie_secure(None), CookieSecure::Auto);
        assert_eq!(parse_cookie_secure(Some("")), CookieSecure::Auto);
        assert_eq!(parse_cookie_secure(Some("auto")), CookieSecure::Auto);
        assert_eq!(parse_cookie_secure(Some("true")), CookieSecure::Always);
        assert_eq!(parse_cookie_secure(Some("false")), CookieSecure::Never);
        assert_eq!(parse_cookie_secure(Some("bogus")), CookieSecure::Auto);
    }
}

