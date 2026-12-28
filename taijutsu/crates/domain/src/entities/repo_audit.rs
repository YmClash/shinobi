//! Entité RepoAuditEvent — Phase D2 (Traçabilité générique par dépôt) 📒
//!
//! Journal d'audit léger : un `event_type` + un `payload` JSON. Premier usage :
//! les contournements de protection de branche par l'owner
//! ([`EVENT_BRANCH_PROTECTION_BYPASS`]). Pensé pour accueillir plus tard les
//! contournements des Merge Guards (`guards_bypassed`) sans nouvelle migration.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::entities::branch_protection::BranchProtectionBypass;

/// Push direct de l'owner sur une branche protégée (Phase D2).
pub const EVENT_BRANCH_PROTECTION_BYPASS: &str = "branch_protection_bypass";

/// Événement d'audit d'un dépôt (table `repo_audit_events`, migration 038).
#[derive(Debug, Clone, PartialEq)]
pub struct RepoAuditEvent {
    pub id: Uuid,
    pub repository_id: Uuid,
    pub actor_id: Uuid,
    pub event_type: String,
    pub payload: serde_json::Value,
    pub created_at: DateTime<Utc>,
}

impl From<&BranchProtectionBypass> for RepoAuditEvent {
    fn from(b: &BranchProtectionBypass) -> Self {
        Self {
            id: b.id,
            repository_id: b.repository_id,
            actor_id: b.actor_id,
            event_type: EVENT_BRANCH_PROTECTION_BYPASS.to_string(),
            payload: serde_json::json!({
                "ref_name": b.ref_name,
                "old_sha": b.old_sha,
                "new_sha": b.new_sha,
                "kind": b.kind.as_sql_str(),
                "forced": b.forced,
            }),
            created_at: b.created_at,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::branch_protection::RefUpdateKind;

    #[test]
    fn bypass_maps_to_audit_event() {
        let b = BranchProtectionBypass {
            id: Uuid::new_v4(),
            repository_id: Uuid::new_v4(),
            actor_id: Uuid::new_v4(),
            ref_name: "refs/heads/main".into(),
            old_sha: "a".repeat(40),
            new_sha: "b".repeat(40),
            kind: RefUpdateKind::Update,
            forced: Some(true),
            created_at: Utc::now(),
        };
        let e = RepoAuditEvent::from(&b);
        assert_eq!(e.event_type, EVENT_BRANCH_PROTECTION_BYPASS);
        assert_eq!(e.payload["ref_name"], "refs/heads/main");
        assert_eq!(e.payload["kind"], "update");
        assert_eq!(e.payload["forced"], true);
        assert_eq!(e.repository_id, b.repository_id);
    }
}

