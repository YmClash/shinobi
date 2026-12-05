//! Port — Journal d'audit générique par dépôt (Phase D2) 📒
//!
//! Table `repo_audit_events` (migration 038) : `event_type` + `payload` JSON.
//! Premier usage : contournements de protection de branche par l'owner.

use async_trait::async_trait;

use crate::entities::repo_audit::RepoAuditEvent;
use crate::errors::DomainError;

#[async_trait]
pub trait RepoAuditRepository: Send + Sync {
    /// Enregistre un événement d'audit.
    async fn record(&self, event: &RepoAuditEvent) -> Result<(), DomainError>;
}

