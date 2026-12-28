//! Privacy Shield (Phase 42) — Le « Douanier » des LLM 🔒
//!
//! Règle **unique** de confidentialité appliquée à tous les agents IA
//! (Kage Bunshin, Oracle, Sensei, Swarm) avant tout envoi de code à un LLM :
//!
//! ```text
//! provider routé == "ollama"   → LLM routé (local, toujours autorisé)
//! allow_external_llm == true   → LLM routé (Gemini, OpenAI, DeepSeek, vLLM…)
//! sinon, LLM local disponible  → LLM local (repli confidentialité)
//! sinon                        → Denied (Fail-Closed : aucun octet ne sort)
//! ```
//!
//! > **Classification de `vllm` (Phase 42-pre V2)** : `vllm` (vLLM / LM Studio /
//! > serveur OpenAI-compatible) est délibérément traité comme fournisseur
//! > **externe** (`!= "ollama"`), car `VLLM_BASE_URL` peut pointer vers un hôte
//! > réseau ou cloud tiers. Il requiert donc `allow_external_llm = true` (fail-closed).

use std::sync::Arc;

use tracing::info;

use domain::entities::llm_routing::{LlmRoute, LlmTask};
use domain::ports::llm_router::LlmRouter;
use domain::ports::llm_service::LlmService;

/// Provider considéré comme local : le code ne quitte jamais l'infrastructure.
///
/// Tout autre provider (y compris `vllm` / LM Studio) est considéré comme
/// externe et exige `allow_external_llm = true` sur le dépôt cible.
pub const LOCAL_PROVIDER: &str = "ollama";

/// Mode de confidentialité effectif (exposé à l'UI Sensei).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyMode {
    /// La route est déjà locale (Ollama).
    Local,
    /// Le dépôt a opté pour l'envoi à un LLM externe.
    ExternalAllowed,
    /// LLM externe refusé → repli sur le LLM local.
    LocalFallback,
}

/// Résultat de la sélection du LLM.
#[derive(Clone)]
pub enum LlmChoice {
    /// LLM autorisé à traiter le code.
    Use {
        llm: Arc<dyn LlmService>,
        mode: PrivacyMode,
    },
    /// Aucun LLM autorisé : l'envoi externe est interdit et le local est absent.
    Denied,
}

/// Sélectionne le LLM autorisé à voir le code d'un dépôt.
///
/// - `agent` : libellé pour les logs (ex: `"Oracle"`)
/// - `routed` : LLM routé par le Hub d'Agents (peut être externe)
/// - `local` : LLM Ollama de repli (`None` si indisponible)
/// - `allow_external_llm` : opt-in confidentialité du dépôt
pub fn select_llm(
    agent: &str,
    routed: &Arc<dyn LlmService>,
    local: Option<&Arc<dyn LlmService>>,
    allow_external_llm: bool,
) -> LlmChoice {
    if routed.provider() == LOCAL_PROVIDER {
        return LlmChoice::Use {
            llm: routed.clone(),
            mode: PrivacyMode::Local,
        };
    }
    if allow_external_llm {
        return LlmChoice::Use {
            llm: routed.clone(),
            mode: PrivacyMode::ExternalAllowed,
        };
    }
    match local {
        Some(l) => {
            info!(
                agent,
                routed_provider = %routed.provider(),
                local_model = %l.model_name(),
                "🔒 {agent} — repli local (confidentialité : LLM externe non autorisé pour ce dépôt)"
            );
            LlmChoice::Use {
                llm: l.clone(),
                mode: PrivacyMode::LocalFallback,
            }
        }
        None => LlmChoice::Denied,
    }
}

/// Phase 42-pre V2 — Résout le LLM candidat (surcharge par dépôt > défaut serveur)
/// puis applique systématiquement le Privacy Shield ([`select_llm`]).
///
/// Si une surcharge de route est définie sur le dépôt et que le routeur ne peut
/// fournir aucun LLM (ex. `ollama` demandé alors qu'Ollama est absent), échoue
/// fermé ([`LlmChoice::Denied`]) afin de ne jamais basculer sur un LLM externe.
pub fn resolve_and_select_llm(
    agent: &str,
    task: LlmTask,
    default_routed: &Arc<dyn LlmService>,
    router: Option<&Arc<dyn LlmRouter>>,
    override_route: Option<LlmRoute>,
    local: Option<&Arc<dyn LlmService>>,
    allow_external_llm: bool,
) -> LlmChoice {
    let candidate = match (override_route, router) {
        (Some(route), Some(r)) => match r.resolve_for_task(task, Some(route)) {
            Some(llm) => llm,
            None => return LlmChoice::Denied,
        },
        _ => default_routed.clone(),
    };
    select_llm(agent, &candidate, local, allow_external_llm)
}

// ── Support de tests partagé ─────────────────────────────────────────

#[cfg(test)]
pub(crate) mod test_support {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use async_trait::async_trait;
    use tokio::sync::mpsc;

    use domain::errors::DomainError;
    use domain::ports::llm_service::{LlmResponse, LlmService, LlmStreamChunk};

    /// LLM espion : provider/modèle configurables + compteur d'appels.
    pub(crate) struct SpyLlm {
        pub provider: &'static str,
        pub model: &'static str,
        pub response: String,
        pub calls: AtomicUsize,
        pub json_calls: AtomicUsize,
    }

    impl SpyLlm {
        pub(crate) fn arc(provider: &'static str, model: &'static str) -> Arc<SpyLlm> {
            Self::with_response(provider, model, "Review OK.\n<score>0.80</score>")
        }

        pub(crate) fn with_response(
            provider: &'static str,
            model: &'static str,
            response: &str,
        ) -> Arc<SpyLlm> {
            Arc::new(SpyLlm {
                provider,
                model,
                response: response.to_string(),
                calls: AtomicUsize::new(0),
                json_calls: AtomicUsize::new(0),
            })
        }

        pub(crate) fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }

        pub(crate) fn json_calls(&self) -> usize {
            self.json_calls.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl LlmService for SpyLlm {
        async fn generate(&self, _: &str, _: &str) -> Result<LlmResponse, DomainError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(LlmResponse {
                content: self.response.clone(),
                model: self.model.to_string(),
                duration_ms: 1,
            })
        }

        async fn generate_json(&self, p: &str, s: &str) -> Result<LlmResponse, DomainError> {
            self.json_calls.fetch_add(1, Ordering::SeqCst);
            self.generate(p, s).await
        }

        async fn generate_stream(
            &self,
            _: &str,
            _: &str,
        ) -> Result<mpsc::Receiver<LlmStreamChunk>, DomainError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let (tx, rx) = mpsc::channel(4);
            let _ = tx
                .send(LlmStreamChunk::Token {
                    content: self.response.clone(),
                })
                .await;
            let _ = tx
                .send(LlmStreamChunk::Done {
                    model: self.model.to_string(),
                    duration_ms: 1,
                })
                .await;
            Ok(rx)
        }

        fn model_name(&self) -> &str {
            self.model
        }

        fn provider(&self) -> &str {
            self.provider
        }
    }

    pub(crate) fn as_dyn(l: &Arc<SpyLlm>) -> Arc<dyn LlmService> {
        l.clone()
    }

    /// Mock LlmRouter minimal pour tester la surcharge par dépôt (`llm_routes`).
    pub(crate) struct MockLlmRouter {
        pub by_route:
            std::collections::HashMap<domain::entities::llm_routing::LlmRoute, Arc<dyn LlmService>>,
        pub fallback: Option<Arc<dyn LlmService>>,
    }

    impl MockLlmRouter {
        pub(crate) fn new(
            entries: impl IntoIterator<
                Item = (domain::entities::llm_routing::LlmRoute, Arc<dyn LlmService>),
            >,
            fallback: Option<Arc<dyn LlmService>>,
        ) -> Arc<Self> {
            Arc::new(Self {
                by_route: entries.into_iter().collect(),
                fallback,
            })
        }
    }

    impl domain::ports::llm_router::LlmRouter for MockLlmRouter {
        fn resolve_for_task(
            &self,
            _task: domain::entities::llm_routing::LlmTask,
            override_route: Option<domain::entities::llm_routing::LlmRoute>,
        ) -> Option<Arc<dyn LlmService>> {
            match override_route {
                Some(r) => self
                    .by_route
                    .get(&r)
                    .cloned()
                    .or_else(|| self.fallback.clone()),
                None => self.fallback.clone(),
            }
        }

        fn available_remotes(&self) -> Vec<domain::entities::llm_routing::LlmRoute> {
            self.by_route
                .keys()
                .copied()
                .filter(|r| r.is_specific_remote())
                .collect()
        }

        fn available_providers(&self) -> Vec<domain::entities::llm_routing::LlmRoute> {
            self.by_route.keys().copied().collect()
        }

        fn default_routes(&self) -> domain::entities::llm_routing::ServerDefaultRoutes {
            domain::entities::llm_routing::ServerDefaultRoutes::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{SpyLlm, as_dyn};
    use super::*;

    fn chosen(c: LlmChoice) -> Option<(String, PrivacyMode)> {
        match c {
            LlmChoice::Use { llm, mode } => Some((llm.provider().to_string(), mode)),
            LlmChoice::Denied => None,
        }
    }

    #[test]
    fn local_provider_is_always_allowed() {
        let routed = SpyLlm::arc("ollama", "granite");
        let c = select_llm("test", &as_dyn(&routed), None, false);
        assert_eq!(chosen(c), Some(("ollama".into(), PrivacyMode::Local)));
    }

    #[test]
    fn external_allowed_uses_routed_llm() {
        let routed = SpyLlm::arc("gemini", "flash");
        let local = SpyLlm::arc("ollama", "smollm2");
        let c = select_llm("test", &as_dyn(&routed), Some(&as_dyn(&local)), true);
        assert_eq!(
            chosen(c),
            Some(("gemini".into(), PrivacyMode::ExternalAllowed))
        );
    }

    #[test]
    fn external_denied_falls_back_to_local() {
        let routed = SpyLlm::arc("gemini", "flash");
        let local = SpyLlm::arc("ollama", "smollm2");
        let c = select_llm("test", &as_dyn(&routed), Some(&as_dyn(&local)), false);
        assert_eq!(
            chosen(c),
            Some(("ollama".into(), PrivacyMode::LocalFallback))
        );
    }

    #[test]
    fn external_denied_without_local_is_denied() {
        let routed = SpyLlm::arc("gemini", "flash");
        let c = select_llm("test", &as_dyn(&routed), None, false);
        assert!(chosen(c).is_none());
    }

    #[test]
    fn privacy_mode_serializes_snake_case() {
        let json = serde_json::to_string(&PrivacyMode::LocalFallback).unwrap();
        assert_eq!(json, "\"local_fallback\"");
    }
}
