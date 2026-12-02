//! Port: EventPublisher — Contrat de publication événementielle (Nen).
//!
//! Ce trait abstrait le bus d'événements sous-jacent (Kafka, in-memory, etc.).
//! L'adaptateur concret dans infrastructure/ implémente le transport réel.
//!
//! ## Pattern
//! Fire-and-Forget avec gestion d'erreur : l'appelant est notifié si la
//! publication échoue, mais l'opération VCS n'est PAS annulée (at-most-once).
//!
//! ## Topics
//! - `shinobi.vcs.operations` : opérations VCS créées (→ Tensai consumer)
//! - `shinobi.tensai.analysis-complete` : analyse sémantique terminée (→ downstream)

use async_trait::async_trait;
use uuid::Uuid;

use crate::entities::operation::Operation;
use crate::entities::swarm::SwarmRequest;
use crate::entities::webhook::WebhookEvent;
use crate::errors::DomainError;

/// Résumé d'analyse sémantique publié sur le bus après traitement Tensai.
///
/// Contient uniquement les métriques — pas les chunks eux-mêmes (trop volumineux).
/// Les consommateurs downstream peuvent interroger l'API REST/gRPC pour les détails.
#[derive(Debug, Clone, serde::Serialize)]
pub struct AnalysisCompleteSummary {
    /// ID de l'opération analysée.
    pub operation_id: Uuid,
    /// ID du dépôt auquel appartient l'opération (Phase 10A — isolation multi-tenant).
    pub repository_id: Uuid,
    /// Nombre de fichiers analysés (langages supportés).
    pub analyzed_files: usize,
    /// Nombre de fichiers ignorés (langages non supportés).
    pub skipped_files: usize,
    /// Nombre total de chunks sémantiques extraits.
    pub total_chunks: usize,
    /// Nombre de chunks avec embedding vectoriel.
    pub embedded_count: usize,
    /// Durée de l'analyse en millisecondes.
    pub duration_ms: u64,
}

/// Contrat de publication d'événements métier.
///
/// Conçu pour le pattern événementiel : chaque mutation métier
/// significative est propagée sur le bus pour les consommateurs
/// downstream (CI/CD, monitoring, IA, webhooks).
#[async_trait]
pub trait EventPublisher: Send + Sync {
    /// Publie un événement "opération créée" sur le bus.
    ///
    /// Topic: `shinobi.vcs.operations`
    /// La clé du message est l'`operation.id` (partitionnement Kafka).
    async fn publish_operation_created(
        &self,
        operation: &Operation,
    ) -> Result<(), DomainError>;

    /// Publie un événement "analyse sémantique terminée" sur le bus.
    ///
    /// Topic: `shinobi.tensai.analysis-complete` (topic dédié, PAS le topic VCS
    /// pour éviter la boucle infinie du consumer Tensai).
    async fn publish_analysis_complete(
        &self,
        summary: &AnalysisCompleteSummary,
    ) -> Result<(), DomainError>;

    /// Publie un événement webhook sur le bus Chakra (Phase 34-V2).
    ///
    /// Topic: `shinobi.events.webhooks`
    /// Le ChakraConsumer en background dispatche vers les endpoints HTTP abonnés.
    /// Fire-and-forget : le Use Case ne bloque pas sur la livraison HTTP.
    ///
    /// Si le système Chakra est désactivé, cette méthode retourne `Ok(())`
    /// silencieusement (graceful degradation).
    async fn publish_webhook_event(
        &self,
        event: &WebhookEvent,
    ) -> Result<(), DomainError>;

    /// Publie un événement "pipeline requested" pour le Jutsu Runner (Phase 40).
    ///
    /// Topic: `shinobi.jutsu.pipeline`
    /// Déclenché par le hook post-push ou le trigger REST quand un pipeline
    /// doit être exécuté.
    ///
    /// Le message contient les informations nécessaires au JutsuConsumer
    /// pour lancer l'exécution du pipeline :
    /// - `repository_id` : UUID du dépôt
    /// - `commit_id` : SHA du commit à builder
    /// - `trigger_event` : type de déclencheur (push, mr_created, tag, manual)
    /// - `pipeline_id` : UUID du pipeline pré-créé par le trigger endpoint
    ///   (Some pour manual trigger, None pour git push auto-trigger)
    ///
    /// Si le système Jutsu est désactivé, cette méthode retourne `Ok(())`
    /// silencieusement (graceful degradation).
    async fn publish_pipeline_requested(
        &self,
        repository_id: Uuid,
        commit_id: &str,
        trigger_event: &str,
        pipeline_id: Option<Uuid>,
    ) -> Result<(), DomainError>;

    /// Phase D1 — Variante transportant la branche déclenchante (`ref_name`,
    /// champ JSON optionnel `ref_name`), lue par la garde anti-boucle.
    ///
    /// Implémentation par défaut : ignore la ref (mocks de test, publishers
    /// sans transport). Le publisher Kafka la surcharge.
    async fn publish_pipeline_requested_with_ref(
        &self,
        repository_id: Uuid,
        commit_id: &str,
        trigger_event: &str,
        pipeline_id: Option<Uuid>,
        ref_name: Option<&str>,
    ) -> Result<(), DomainError> {
        let _ = ref_name;
        self.publish_pipeline_requested(repository_id, commit_id, trigger_event, pipeline_id)
            .await
    }

    /// Phase 41 — Publie une demande Kage Bunshin sur un topic Kafka dédié.
    ///
    /// Topic: `shinobi.jutsu.kage-bunshin`
    ///
    /// ## Vegapunk Tweak #10 — File dédiée
    /// Le Kage Bunshin s'exécute dans son propre consumer (pas dans les
    /// workers pipeline). L'inférence LLM (30-60s) ne bloque plus
    /// les 2 workers du `JutsuConsumer` normal.
    ///
    /// Le message contient toutes les informations nécessaires au
    /// `KageBunshinConsumer` pour exécuter le heal :
    /// - `pipeline_id` : UUID du pipeline parent
    /// - `stage_id` : UUID du stage en échec
    /// - `stage_name` : nom du stage
    /// - `stage_image` : image Docker du stage
    /// - `stage_commands` : commandes du stage
    /// - `error_logs` : logs d'erreur du container
    /// - `repository_id` : UUID du dépôt
    /// - `commit_id` : SHA du commit
    async fn publish_kage_bunshin_requested(
        &self,
        pipeline_id: Uuid,
        stage_id: Uuid,
        stage_name: &str,
        stage_image: &str,
        stage_commands: &[String],
        error_logs: &str,
        repository_id: Uuid,
        commit_id: &str,
    ) -> Result<(), DomainError>;

    /// Phase 43 — Publie une demande de jugement du Swarm (Tribunal multi-agents).
    ///
    /// Topic: `shinobi.jutsu.swarm` — clé = `repository_id`.
    ///
    /// Défaut : no-op (`Ok(())`) — graceful degradation pour les adaptateurs
    /// et mocks qui n'implémentent pas le Swarm.
    async fn publish_swarm_requested(&self, _request: &SwarmRequest) -> Result<(), DomainError> {
        Ok(())
    }
}
