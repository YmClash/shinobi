//! Port — Traçabilité des contournements de protection de branche (Phase D2) 🔒
//!
//! Chaque push direct de l'owner sur une branche protégée (autorisé par
//! `owner_can_push`) est enregistré : table `branch_protection_bypasses`
//! (migration 038), consultable plus tard (UI / audit).

use async_trait::async_trait;

use crate::entities::branch_protection::BranchProtectionBypass;
use crate::errors::DomainError;

#[async_trait]
pub trait BranchProtectionAuditRepository: Send + Sync {
    /// Enregistre un contournement effectif (push accepté par le backend Git).
    async fn record_bypass(&self, bypass: &BranchProtectionBypass) -> Result<(), DomainError>;
}

