//! Port — Journal d'audit générique par dépôt (Phase D2 / Session 8 Ch3) 📒
//!
//! Table `repo_audit_events` (migration 038) : `event_type` + `payload` JSON.
//! Premier usage : contournements de protection de branche par l'owner.

use async_trait::async_trait;
use uuid::Uuid;

use crate::entities::repo_audit::RepoAuditEvent;
use crate::errors::DomainError;

#[async_trait]
pub trait RepoAuditRepository: Send + Sync {
    /// Enregistre un événement d'audit.
    async fn record(&self, event: &RepoAuditEvent) -> Result<(), DomainError>;

    /// Session 8 Ch3 — Liste paginée (ordre anti-chronologique déterministe
    /// `created_at DESC, id DESC`) des événements d'audit d'un dépôt,
    /// avec filtre optionnel sur `event_type`. Retourne `(items, total)`.
    async fn list_by_repo(
        &self,
        repository_id: &Uuid,
        event_type: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<(Vec<RepoAuditEvent>, i64), DomainError>;
}

