//! Port: SwarmRepository — Phase 43 (Tribunal de Revue Multi-Agents) 🐝
//!
//! Persistance des jugements du Swarm (`swarm_runs`).
//!
//! ## Garanties
//! - **Un jugement par (MR, commit)** : index unique `(mr_id, commit_sha)`.
//! - **Claim compare-and-set** : un replay Kafka ou un double déclencheur
//!   (ouverture + push simultanés) ne produit jamais deux délibérations.
//! - **Transitions gardées** : `queued → running → completed|failed|skipped`,
//!   chaque `UPDATE` vérifie l'état source (le watchdog et le worker ne
//!   peuvent pas finaliser deux fois le même run).

use std::time::Duration;

use async_trait::async_trait;
use uuid::Uuid;

use crate::entities::swarm::{AgentResult, FinalVerdict, SwarmRun};
use crate::errors::DomainError;

/// Issue d'une tentative de claim.
#[derive(Debug, Clone)]
pub enum ClaimOutcome {
    /// Le run est à nous (`queued`).
    ///
    /// `reset = true` : un run terminé sur ce commit a été réinitialisé
    /// (relance forcée) — `run.id` est l'ID **existant**, ses reviews
    /// doivent être purgées.
    Claimed { run: SwarmRun, reset: bool },
    /// Un jugement est déjà en cours sur ce commit.
    AlreadyActive(SwarmRun),
    /// Ce commit a déjà été jugé (et la demande n'est pas forcée).
    AlreadyDone(SwarmRun),
}

/// Contrat de persistance des runs du Swarm.
#[async_trait]
pub trait SwarmRepository: Send + Sync {
    /// Réserve le jugement `(run.mr_id, run.commit_sha)`.
    ///
    /// - Aucun run → insertion `queued`.
    /// - Run terminé + `force` → réinitialisation `queued` (même ID).
    /// - Sinon → `AlreadyActive` / `AlreadyDone`.
    async fn claim(&self, run: &SwarmRun, force: bool) -> Result<ClaimOutcome, DomainError>;

    /// `queued → running`. Retourne `false` si le run n'était plus `queued`.
    async fn mark_running(&self, id: &Uuid) -> Result<bool, DomainError>;

    /// Heartbeat (Phase D7) : rafraîchit `updated_at` d'un run `running` pour
    /// prouver au watchdog que la délibération progresse (ex. 3 juges Ollama
    /// sérialisés). Retourne `false` si le run n'est plus `running`.
    async fn touch_running(&self, id: &Uuid) -> Result<bool, DomainError>;

    /// `running → completed` avec le verdict du Reduce.
    async fn complete(
        &self,
        id: &Uuid,
        verdict: Option<FinalVerdict>,
        combined_score: Option<i16>,
        agent_results: &[AgentResult],
    ) -> Result<bool, DomainError>;

    /// `queued|running → failed` (erreur inattendue, aucun juge disponible…).
    async fn fail(
        &self,
        id: &Uuid,
        error: &str,
        agent_results: &[AgentResult],
    ) -> Result<bool, DomainError>;

    /// `queued|running → skipped` (ex : Privacy Shield refuse tous les juges).
    async fn skip(
        &self,
        id: &Uuid,
        reason: &str,
        agent_results: &[AgentResult],
    ) -> Result<bool, DomainError>;

    /// Retrouve un run par son ID.
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<SwarmRun>, DomainError>;

    /// Dernier run d'une MR (le plus récent `created_at`).
    async fn latest_for_mr(&self, mr_id: &Uuid) -> Result<Option<SwarmRun>, DomainError>;

    /// Historique des runs d'une MR (plus récent d'abord).
    async fn list_for_mr(&self, mr_id: &Uuid, limit: i64) -> Result<Vec<SwarmRun>, DomainError>;

    /// Watchdog : passe en `failed` les runs `queued|running` inactifs depuis
    /// plus de `older_than`. Retourne les runs expirés (pour le commit status).
    async fn expire_stale(&self, older_than: Duration) -> Result<Vec<SwarmRun>, DomainError>;
}
