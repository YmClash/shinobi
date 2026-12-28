//! Port: LlmRouter — Routage dynamique des LLM par tâche et par dépôt (Phase 42-pre V2) 🧠🔌
//!
//! Permet aux use cases (Oracle, Sensei, Kage Bunshin, Swarm) et à l'API REST
//! de résoudre un `Arc<dyn LlmService>` à partir des instances pré-construites au
//! démarrage, en respectant :
//! - la surcharge éventuelle du dépôt (`Repository::llm_routes`),
//! - la séparation des instances locales (`oracle_local_llm` vs `sensei_local_llm`),
//! - zéro recréation de `reqwest::Client` par requête.

use std::sync::Arc;

use crate::entities::llm_routing::{LlmRoute, LlmTask, ServerDefaultRoutes};
use crate::ports::llm_service::LlmService;

/// Contrat de routage dynamique des LLM.
pub trait LlmRouter: Send + Sync {
    /// Résout le LLM candidat pour `task`, avec surcharge optionnelle du dépôt.
    ///
    /// Si `override_route` est `None`, utilise la route serveur par défaut de `task`.
    /// Si `override_route` pointe vers un fournisseur distant non configuré,
    /// replie proprement sur le LLM local de `task` (avec log `warn!`).
    ///
    /// ⚠️ Le **Privacy Shield** (`llm_privacy::select_llm`) doit toujours être
    /// appliqué *après* cet appel.
    fn resolve_for_task(
        &self,
        task: LlmTask,
        override_route: Option<LlmRoute>,
    ) -> Option<Arc<dyn LlmService>>;

    /// Fournisseurs distants réellement configurés sur le serveur
    /// (`gemini`, `openai`, `deepseek`, `vllm`).
    fn available_remotes(&self) -> Vec<LlmRoute>;

    /// Identifiants logiques de tous les fournisseurs actifs sur le serveur
    /// (`ollama` si au moins un local est disponible + distants configurés).
    ///
    /// Hygiène : aucune URL interne, aucun nom de modèle/clé, aucun détail d'infra.
    fn available_providers(&self) -> Vec<LlmRoute>;

    /// Routes globales par défaut configurées sur le serveur.
    fn default_routes(&self) -> ServerDefaultRoutes;
}

