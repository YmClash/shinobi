//! Registre & routage des LLM par tâche et par dépôt (Phase 42-pre / V2 — Hub d'Agents 🧠🔌).
//!
//! Le « Mercenary Switch » : chaque tâche (Oracle, Sensei, Kage Bunshin, Sannin,
//! Ronin) se voit attribuer un `Arc<dyn LlmService>` pré-construit au démarrage
//! selon la route globale serveur ou la surcharge par dépôt (`Repository::llm_routes`).
//!
//! ## Règles de résolution
//! | Route | Résultat |
//! |---|---|
//! | `ollama` | LLM local pré-construit de la tâche (`oracle_local` ou `sensei_local`) |
//! | `gemini` / `openai` / `deepseek` / `vllm` | adaptateur distant pré-construit (si configuré), sinon local + `warn!` |
//! | `auto` | premier distant configuré (gemini > openai > deepseek > vllm), sinon local |
//!
//! Si un distant est choisi, qu'un LLM local existe et que le repli est activé,
//! le distant est enveloppé dans un `FallbackLlmService` (clone d'`Arc` uniquement,
//! aucune recréation de `reqwest::Client`).
//!
//! 🔒 **Privacy Shield (Phase 42 / V2)** : le garde-fou `allow_external_llm` par
//! dépôt s'applique **toujours** après la résolution de la route (dans les use cases).

use std::sync::Arc;
use std::time::Duration;

use tracing::{info, warn};

pub use domain::entities::llm_routing::{LlmRoute, LlmTask, ServerDefaultRoutes};
use domain::ports::llm_router::LlmRouter;
use domain::ports::llm_service::LlmService;

use super::fallback_service::FallbackLlmService;
use super::gemini_service::GeminiService;
use super::openai_compatible_service::OpenAiCompatibleService;

/// Ordre de préférence pour la route `auto`.
const AUTO_PRIORITY: [LlmRoute; 4] = [LlmRoute::Gemini, LlmRoute::OpenAi, LlmRoute::DeepSeek, LlmRoute::Vllm];

/// Paramètres d'un fournisseur distant (déjà validés par la config).
///
/// ⚠️ Pas de `Debug` : contient une clé d'API.
#[derive(Clone)]
pub struct RemoteProviderConfig {
    pub api_key: Option<String>,
    pub model: String,
    pub base_url: String,
}

/// Configuration du Hub d'Agents (construite depuis `config.rs`).
#[derive(Clone)]
pub struct LlmHubConfig {
    pub gemini: Option<RemoteProviderConfig>,
    pub openai: Option<RemoteProviderConfig>,
    pub deepseek: Option<RemoteProviderConfig>,
    pub vllm: Option<RemoteProviderConfig>,
    pub fallback_enabled: bool,
    pub external_timeout: Duration,
}

/// Registre des adaptateurs distants et locaux pré-construits au démarrage.
pub struct LlmRegistry {
    remotes: Vec<(LlmRoute, Arc<dyn LlmService>)>,
    fallback_enabled: bool,
    /// Ollama #1 (Oracle commits + juges Swarm, `OLLAMA_NUM_CTX`).
    oracle_local: Option<Arc<dyn LlmService>>,
    /// Ollama #2 (Sensei chat + Kage Bunshin, `SENSEI_OLLAMA_NUM_CTX = 4096`).
    sensei_local: Option<Arc<dyn LlmService>>,
    /// Routes globales par défaut configurées dans l'environnement.
    default_routes: ServerDefaultRoutes,
}

impl LlmRegistry {
    /// Construit les adaptateurs distants configurés. Un adaptateur qui échoue
    /// à s'initialiser est ignoré avec un `warn!` (jamais bloquant).
    pub fn from_config(cfg: &LlmHubConfig) -> Self {
        let mut remotes: Vec<(LlmRoute, Arc<dyn LlmService>)> = Vec::new();
        let timeout = cfg.external_timeout;

        if let Some(g) = &cfg.gemini {
            match GeminiService::new(g.api_key.as_deref().unwrap_or_default(), &g.model, &g.base_url, timeout) {
                Ok(s) => remotes.push((LlmRoute::Gemini, Arc::new(s))),
                Err(e) => warn!(error = %e, "⚠️ Hub LLM — Gemini ignoré"),
            }
        }

        let openai_like = [
            (LlmRoute::OpenAi, "openai", &cfg.openai),
            (LlmRoute::DeepSeek, "deepseek", &cfg.deepseek),
            (LlmRoute::Vllm, "vllm", &cfg.vllm),
        ];
        for (route, label, provider) in openai_like {
            if let Some(p) = provider {
                match OpenAiCompatibleService::new(label, &p.base_url, &p.model, p.api_key.as_deref(), timeout) {
                    Ok(s) => remotes.push((route, Arc::new(s))),
                    Err(e) => warn!(provider = label, error = %e, "⚠️ Hub LLM — fournisseur ignoré"),
                }
            }
        }

        info!(
            providers = ?remotes.iter().map(|(r, _)| r.to_string()).collect::<Vec<_>>(),
            fallback = cfg.fallback_enabled,
            "🧠 Hub d'Agents — fournisseurs distants disponibles"
        );

        Self {
            remotes,
            fallback_enabled: cfg.fallback_enabled,
            oracle_local: None,
            sensei_local: None,
            default_routes: ServerDefaultRoutes::default(),
        }
    }

    /// Constructeur direct (tests / injection).
    pub fn with_remotes(remotes: Vec<(LlmRoute, Arc<dyn LlmService>)>, fallback_enabled: bool) -> Self {
        Self {
            remotes,
            fallback_enabled,
            oracle_local: None,
            sensei_local: None,
            default_routes: ServerDefaultRoutes::default(),
        }
    }

    /// Phase 42-pre V2 — Enregistre les 2 instances Ollama pré-construites au
    /// démarrage (conserve strictement le split `oracle_local` vs `sensei_local`
    /// et leurs `num_ctx` respectifs).
    pub fn with_locals(
        mut self,
        oracle_local: Option<Arc<dyn LlmService>>,
        sensei_local: Option<Arc<dyn LlmService>>,
    ) -> Self {
        self.oracle_local = oracle_local;
        self.sensei_local = sensei_local;
        self
    }

    /// Phase 42-pre V2 — Enregistre les routes globales serveur par défaut.
    pub fn with_default_routes(mut self, default_routes: ServerDefaultRoutes) -> Self {
        self.default_routes = default_routes;
        self
    }

    /// Instance locale pré-construite associée à chaque tâche.
    fn local_for_task(&self, task: LlmTask) -> Option<Arc<dyn LlmService>> {
        match task {
            LlmTask::Oracle | LlmTask::Sannin | LlmTask::Ronin => self.oracle_local.clone(),
            LlmTask::Sensei | LlmTask::KageBunshin => self.sensei_local.clone(),
        }
    }

    /// Fournisseurs distants disponibles.
    pub fn available(&self) -> Vec<LlmRoute> {
        self.remotes.iter().map(|(r, _)| *r).collect()
    }

    fn remote(&self, route: LlmRoute) -> Option<Arc<dyn LlmService>> {
        self.remotes.iter().find(|(r, _)| *r == route).map(|(_, s)| s.clone())
    }

    /// Résout le LLM d'une tâche.
    ///
    /// - `route` : route demandée
    /// - `local` : LLM Ollama de la tâche (`None` si indisponible/désactivé)
    pub fn resolve(
        &self,
        task: LlmTask,
        route: LlmRoute,
        local: Option<Arc<dyn LlmService>>,
    ) -> Option<Arc<dyn LlmService>> {
        let remote = match route {
            LlmRoute::Ollama => None,
            LlmRoute::Auto => AUTO_PRIORITY.iter().find_map(|r| self.remote(*r)),
            specific => {
                let r = self.remote(specific);
                if r.is_none() {
                    warn!(
                        %task, %route,
                        "⚠️ Hub LLM — fournisseur demandé non configuré, repli sur Ollama"
                    );
                }
                r
            }
        };

        let resolved: Option<Arc<dyn LlmService>> = match (remote, local) {
            (Some(remote), Some(local)) if self.fallback_enabled => {
                Some(Arc::new(FallbackLlmService::new(remote, local)))
            }
            (Some(remote), _) => Some(remote),
            (None, local) => local,
        };

        match &resolved {
            Some(llm) => info!(
                %task, %route,
                provider = %llm.provider(),
                model = %llm.model_name(),
                "🧠 Hub LLM — tâche routée"
            ),
            None => warn!(%task, %route, "⚠️ Hub LLM — aucun LLM disponible pour cette tâche"),
        }

        resolved
    }
}

impl LlmRouter for LlmRegistry {
    fn resolve_for_task(
        &self,
        task: LlmTask,
        override_route: Option<LlmRoute>,
    ) -> Option<Arc<dyn LlmService>> {
        let route = override_route.unwrap_or_else(|| self.default_routes.for_task(task));
        let local = self.local_for_task(task);
        let remote = match route {
            LlmRoute::Ollama => None,
            LlmRoute::Auto => AUTO_PRIORITY.iter().find_map(|r| self.remote(*r)),
            specific => {
                let r = self.remote(specific);
                if r.is_none() {
                    warn!(
                        %task, %route,
                        "⚠️ Hub LLM (routage par dépôt) — fournisseur demandé non configuré, repli sur Ollama"
                    );
                }
                r
            }
        };

        match (remote, local) {
            (Some(remote), Some(local)) if self.fallback_enabled => {
                Some(Arc::new(FallbackLlmService::new(remote, local)))
            }
            (Some(remote), _) => Some(remote),
            (None, local) => local,
        }
    }

    fn available_remotes(&self) -> Vec<LlmRoute> {
        self.available()
    }

    fn available_providers(&self) -> Vec<LlmRoute> {
        let mut providers = Vec::with_capacity(self.remotes.len() + 1);
        if self.oracle_local.is_some() || self.sensei_local.is_some() {
            providers.push(LlmRoute::Ollama);
        }
        for (route, _) in &self.remotes {
            if !providers.contains(route) {
                providers.push(*route);
            }
        }
        providers
    }

    fn default_routes(&self) -> ServerDefaultRoutes {
        self.default_routes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use domain::errors::DomainError;
    use domain::ports::llm_service::{LlmResponse, LlmStreamChunk};
    use tokio::sync::mpsc;

    struct Named(&'static str);

    #[async_trait]
    impl LlmService for Named {
        async fn generate(&self, _p: &str, _s: &str) -> Result<LlmResponse, DomainError> {
            unimplemented!()
        }
        async fn generate_stream(
            &self,
            _p: &str,
            _s: &str,
        ) -> Result<mpsc::Receiver<LlmStreamChunk>, DomainError> {
            unimplemented!()
        }
        fn model_name(&self) -> &str {
            self.0
        }
        fn provider(&self) -> &str {
            self.0
        }
    }

    fn local() -> Option<Arc<dyn LlmService>> {
        Some(Arc::new(Named("ollama")))
    }

    fn reg(remotes: &[LlmRoute], fallback: bool) -> LlmRegistry {
        let names = |r: &LlmRoute| -> &'static str {
            match r {
                LlmRoute::Gemini => "gemini",
                LlmRoute::OpenAi => "openai",
                LlmRoute::DeepSeek => "deepseek",
                LlmRoute::Vllm => "vllm",
                _ => "?",
            }
        };
        LlmRegistry::with_remotes(
            remotes.iter().map(|r| (*r, Arc::new(Named(names(r))) as Arc<dyn LlmService>)).collect(),
            fallback,
        )
    }

    #[test]
    fn parses_routes() {
        assert_eq!("GEMINI".parse::<LlmRoute>().unwrap(), LlmRoute::Gemini);
        assert_eq!(" lmstudio ".parse::<LlmRoute>().unwrap(), LlmRoute::Vllm);
        assert!("claude".parse::<LlmRoute>().is_err());
    }

    #[test]
    fn ollama_route_returns_local() {
        let r = reg(&[LlmRoute::Gemini], true);
        let llm = r.resolve(LlmTask::Sensei, LlmRoute::Ollama, local()).unwrap();
        assert_eq!(llm.provider(), "ollama");
    }

    #[test]
    fn auto_without_remote_returns_local() {
        let r = reg(&[], true);
        let llm = r.resolve(LlmTask::KageBunshin, LlmRoute::Auto, local()).unwrap();
        assert_eq!(llm.provider(), "ollama");
    }

    #[test]
    fn auto_respects_priority() {
        let r = reg(&[LlmRoute::Vllm, LlmRoute::OpenAi], false);
        let llm = r.resolve(LlmTask::KageBunshin, LlmRoute::Auto, local()).unwrap();
        assert_eq!(llm.provider(), "openai");
    }

    #[test]
    fn missing_specific_provider_falls_back_to_local() {
        let r = reg(&[LlmRoute::OpenAi], true);
        let llm = r.resolve(LlmTask::Oracle, LlmRoute::Gemini, local()).unwrap();
        assert_eq!(llm.provider(), "ollama");
    }

    #[test]
    fn remote_is_wrapped_with_fallback_but_reports_remote_identity() {
        let r = reg(&[LlmRoute::Gemini], true);
        let llm = r.resolve(LlmTask::KageBunshin, LlmRoute::Gemini, local()).unwrap();
        assert_eq!(llm.provider(), "gemini");
        assert_eq!(llm.model_name(), "gemini");
    }

    #[test]
    fn remote_without_local_still_works() {
        let r = reg(&[LlmRoute::DeepSeek], true);
        let llm = r.resolve(LlmTask::KageBunshin, LlmRoute::DeepSeek, None).unwrap();
        assert_eq!(llm.provider(), "deepseek");
    }

    #[test]
    fn nothing_available_returns_none() {
        let r = reg(&[], true);
        assert!(r.resolve(LlmTask::Sensei, LlmRoute::Auto, None).is_none());
    }

    #[test]
    fn router_preserves_oracle_vs_sensei_local_split_and_overrides() {
        struct Tagged(&'static str, &'static str);
        #[async_trait]
        impl LlmService for Tagged {
            async fn generate(&self, _: &str, _: &str) -> Result<LlmResponse, DomainError> {
                unimplemented!()
            }
            async fn generate_stream(
                &self,
                _: &str,
                _: &str,
            ) -> Result<mpsc::Receiver<LlmStreamChunk>, DomainError> {
                unimplemented!()
            }
            fn model_name(&self) -> &str { self.1 }
            fn provider(&self) -> &str { self.0 }
        }

        let oracle_local: Arc<dyn LlmService> = Arc::new(Tagged("ollama", "granite3-dense:2b"));
        let sensei_local: Arc<dyn LlmService> = Arc::new(Tagged("ollama", "smollm2:1.7b"));
        let defaults = ServerDefaultRoutes {
            oracle: LlmRoute::Gemini,
            sensei: LlmRoute::Gemini,
            kage_bunshin: LlmRoute::Auto,
            sannin: LlmRoute::Gemini,
            ronin: LlmRoute::Gemini,
        };
        let router = reg(&[LlmRoute::Gemini], true)
            .with_locals(Some(oracle_local), Some(sensei_local))
            .with_default_routes(defaults);

        // Sans surcharge → suit la route serveur (Gemini).
        assert_eq!(router.resolve_for_task(LlmTask::Sannin, None).unwrap().provider(), "gemini");

        // Surcharge `ollama` → respecte le split local (granite pour Oracle/Sannin/Ronin, smollm2 pour Sensei/KageBunshin).
        assert_eq!(
            router.resolve_for_task(LlmTask::Sannin, Some(LlmRoute::Ollama)).unwrap().model_name(),
            "granite3-dense:2b"
        );
        assert_eq!(
            router.resolve_for_task(LlmTask::Oracle, Some(LlmRoute::Ollama)).unwrap().model_name(),
            "granite3-dense:2b"
        );
        assert_eq!(
            router.resolve_for_task(LlmTask::Sensei, Some(LlmRoute::Ollama)).unwrap().model_name(),
            "smollm2:1.7b"
        );
        assert_eq!(
            router.resolve_for_task(LlmTask::KageBunshin, Some(LlmRoute::Ollama)).unwrap().model_name(),
            "smollm2:1.7b"
        );

        // Fournisseur non configuré au runtime → repli propre sur le local de la tâche.
        assert_eq!(
            router.resolve_for_task(LlmTask::Sensei, Some(LlmRoute::DeepSeek)).unwrap().model_name(),
            "smollm2:1.7b"
        );

        // Hygiène : uniquement des identifiants logiques.
        assert_eq!(router.available_providers(), vec![LlmRoute::Ollama, LlmRoute::Gemini]);
        assert_eq!(router.available_remotes(), vec![LlmRoute::Gemini]);
        assert_eq!(router.default_routes(), defaults);
    }
}
