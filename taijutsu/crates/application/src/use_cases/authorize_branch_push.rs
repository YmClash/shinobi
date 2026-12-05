//! Use Case: AuthorizeBranchPush — Phase D2 (Protection de branche au push) 🔒
//!
//! Point de décision unique pour toute écriture de refs par un humain ou un
//! agent (Git HTTP aujourd'hui ; SSH / édition web demain). La règle vit dans
//! le domaine ([`authorize_branch_push`]) ; ce use case :
//! 1. qualifie l'acteur (owner / collaborateur / agent IA) ;
//! 2. applique la politique et journalise la décision ;
//! 3. après acceptation par le backend Git, **trace** chaque contournement
//!    owner (table `branch_protection_bypasses`), avec détection a posteriori
//!    du force-push (non fast-forward).

use std::sync::Arc;

use chrono::Utc;
use tracing::{info, warn};
use uuid::Uuid;

use domain::entities::actor::Actor;
use domain::entities::branch_protection::{
    authorize_branch_push, BranchProtectionBypass, PushDecision, PusherKind, RefUpdate, RefUpdateKind,
};
use domain::entities::repository::Repository;
use domain::ports::branch_protection_audit::BranchProtectionAuditRepository;
use domain::ports::vcs_engine::VcsEngine;

/// Qualifie l'acteur qui pousse. Un agent IA reste un agent IA, même si son
/// parent est l'owner (jamais de contournement — décision Phase D2).
pub fn pusher_kind(actor: &Actor, repository: &Repository) -> PusherKind {
    if actor.is_ai() {
        PusherKind::AiAgent
    } else if actor.id == repository.owner_id {
        PusherKind::Owner
    } else {
        PusherKind::Collaborator
    }
}

/// Use case de protection de branche au push.
pub struct AuthorizeBranchPushUseCase {
    audit: Option<Arc<dyn BranchProtectionAuditRepository>>,
}

impl AuthorizeBranchPushUseCase {
    pub fn new(audit: Option<Arc<dyn BranchProtectionAuditRepository>>) -> Self {
        Self { audit }
    }

    /// Décide (sans I/O) si la poussée est autorisée et journalise la décision.
    pub fn decide(&self, actor: &Actor, repository: &Repository, updates: &[RefUpdate]) -> PushDecision {
        let pusher = pusher_kind(actor, repository);
        let decision = authorize_branch_push(&repository.branch_protection, pusher, updates);
        match &decision {
            PushDecision::Allowed => {}
            PushDecision::AllowedWithBypass { bypassed } => warn!(
                actor = %actor.handle,
                repo_id = %repository.id,
                refs = ?bypassed.iter().map(|u| u.ref_name.as_str()).collect::<Vec<_>>(),
                "⚠️🛡️ Push direct de l'owner sur une branche protégée (contournement tracé)"
            ),
            PushDecision::Rejected { rejections } => info!(
                actor = %actor.handle,
                pusher = ?pusher,
                repo_id = %repository.id,
                refs = ?rejections.iter().map(|r| r.ref_name.as_str()).collect::<Vec<_>>(),
                "🛡️ Push refusé : branche protégée"
            ),
        }
        decision
    }

    /// Trace les contournements **effectifs** (appelé après succès du backend Git).
    ///
    /// `forced` : pour une mise à jour, `Some(true)` si l'ancien SHA n'est pas
    /// ancêtre du nouveau (force-push) ; `None` si indéterminable. Non fatal.
    pub async fn record_bypasses(
        &self,
        vcs: &dyn VcsEngine,
        actor_id: Uuid,
        repository_id: Uuid,
        bypassed: &[RefUpdate],
    ) {
        let Some(audit) = &self.audit else { return };
        for u in bypassed {
            let kind = u.kind();
            let forced = if kind == RefUpdateKind::Update {
                vcs.can_fast_forward(&repository_id, &u.new_sha, &u.old_sha).await.ok().map(|ff| !ff)
            } else {
                None
            };
            if forced == Some(true) {
                warn!(repo_id = %repository_id, ref_name = %u.ref_name, "⚠️🛡️ Force-push de l'owner sur une branche protégée");
            }
            let bypass = BranchProtectionBypass {
                id: Uuid::new_v4(),
                repository_id,
                actor_id,
                ref_name: u.ref_name.clone(),
                old_sha: u.old_sha.clone(),
                new_sha: u.new_sha.clone(),
                kind,
                forced,
                created_at: Utc::now(),
            };
            if let Err(e) = audit.record_bypass(&bypass).await {
                warn!(repo_id = %repository_id, error = %e, "⚠️ Contournement non enregistré (non fatal)");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use async_trait::async_trait;
    use domain::entities::actor::ActorType;
    use domain::entities::branch_protection::{BranchProtectionRules, ZERO_SHA};
    use domain::entities::content_id::ContentId;
    use domain::errors::DomainError;
    use domain::ports::vcs_engine::{FileDiff, RefInfo, TreeEntry};

    const A: &str = "1111111111111111111111111111111111111111";
    const B: &str = "2222222222222222222222222222222222222222";

    #[derive(Default)]
    struct MemAudit(Mutex<Vec<BranchProtectionBypass>>);

    #[async_trait]
    impl BranchProtectionAuditRepository for MemAudit {
        async fn record_bypass(&self, b: &BranchProtectionBypass) -> Result<(), DomainError> {
            self.0.lock().unwrap().push(b.clone());
            Ok(())
        }
    }

    /// VCS : seule l'ascendance (`can_fast_forward`) est utilisée.
    struct FfVcs(bool);

    #[async_trait]
    impl VcsEngine for FfVcs {
        async fn can_fast_forward(&self, _: &Uuid, _: &str, _: &str) -> Result<bool, DomainError> { Ok(self.0) }
        async fn list_refs(&self, _: &Uuid) -> Result<Vec<RefInfo>, DomainError> { Ok(vec![]) }
        async fn init_workspace(&self, _: &Uuid, _: &Uuid) -> Result<(), DomainError> { Ok(()) }
        async fn create_operation(&self, _: &Uuid, _: &str, _: &[String], _: &[(String, Vec<u8>)]) -> Result<ContentId, DomainError> { Ok(ContentId::new("m")) }
        async fn resolve_head(&self, _: &Uuid) -> Result<Option<ContentId>, DomainError> { Ok(None) }
        async fn diff_since(&self, _: &Uuid, _: &ContentId) -> Result<Vec<String>, DomainError> { Ok(vec![]) }
        async fn list_tree(&self, _: &Uuid, _: &str, _: &str) -> Result<Vec<TreeEntry>, DomainError> { Ok(vec![]) }
        async fn read_blob(&self, _: &Uuid, _: &str, _: &str) -> Result<Vec<u8>, DomainError> { Ok(vec![]) }
        async fn diff_content(&self, _: &Uuid, _: &ContentId) -> Result<Vec<FileDiff>, DomainError> { Ok(vec![]) }
        async fn merge_fast_forward(&self, _: &Uuid, _: &str, _: &str) -> Result<ContentId, DomainError> { Ok(ContentId::new("m")) }
        async fn squash_merge(&self, _: &Uuid, _: &str, _: &str, _: &str) -> Result<ContentId, DomainError> { Ok(ContentId::new("m")) }
        async fn diff_merge_base(&self, _: &Uuid, _: &str, _: &str) -> Result<Vec<FileDiff>, DomainError> { Ok(vec![]) }
        async fn clone_workspace(&self, _: &Uuid, _: &Uuid, _: &Uuid, _: &Uuid) -> Result<(), DomainError> { Ok(()) }
        async fn fetch_fork_refs(&self, _: &Uuid, _: &Uuid) -> Result<(), DomainError> { Ok(()) }
        async fn cleanup_fork_remote(&self, _: &Uuid, _: &Uuid) -> Result<(), DomainError> { Ok(()) }
    }

    fn protected_repo(owner: &Actor) -> Repository {
        let mut r = Repository::new(owner.id, "kunai-calc", "kunai-calc");
        r.branch_protection = BranchProtectionRules { patterns: vec!["main".into()], owner_can_push: true };
        r
    }

    #[test]
    fn ai_agent_of_the_owner_never_bypasses() {
        let owner = Actor::new("naruto", "Naruto", ActorType::Human);
        let agent = Actor::new_service_account("anbu", "ANBU", owner.id);
        let repo = protected_repo(&owner);
        assert_eq!(pusher_kind(&agent, &repo), PusherKind::AiAgent);
        assert_eq!(pusher_kind(&owner, &repo), PusherKind::Owner);

        let uc = AuthorizeBranchPushUseCase::new(None);
        let main = [RefUpdate::new("refs/heads/main", A, B)];
        assert!(uc.decide(&agent, &repo, &main).is_rejected());
        assert!(matches!(uc.decide(&owner, &repo, &main), PushDecision::AllowedWithBypass { .. }));
    }

    #[test]
    fn collaborator_is_rejected() {
        let owner = Actor::new("naruto", "Naruto", ActorType::Human);
        let collab = Actor::new("ymclash", "YmClash", ActorType::Human);
        let repo = protected_repo(&owner);
        assert_eq!(pusher_kind(&collab, &repo), PusherKind::Collaborator);
        let uc = AuthorizeBranchPushUseCase::new(None);
        assert!(uc.decide(&collab, &repo, &[RefUpdate::new("refs/heads/main", A, B)]).is_rejected());
    }

    #[tokio::test]
    async fn bypass_is_recorded_with_force_detection() {
        let audit = Arc::new(MemAudit::default());
        let uc = AuthorizeBranchPushUseCase::new(Some(audit.clone()));
        let (actor, repo) = (Uuid::new_v4(), Uuid::new_v4());

        // Non fast-forward → forced = Some(true).
        uc.record_bypasses(&FfVcs(false), actor, repo, &[RefUpdate::new("refs/heads/main", A, B)]).await;
        // Création → forced = None.
        uc.record_bypasses(&FfVcs(true), actor, repo, &[RefUpdate::new("refs/heads/main", ZERO_SHA, B)]).await;
        // Fast-forward → forced = Some(false).
        uc.record_bypasses(&FfVcs(true), actor, repo, &[RefUpdate::new("refs/heads/main", A, B)]).await;

        let rows = audit.0.lock().unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!((rows[0].kind, rows[0].forced), (RefUpdateKind::Update, Some(true)));
        assert_eq!((rows[1].kind, rows[1].forced), (RefUpdateKind::Create, None));
        assert_eq!(rows[2].forced, Some(false));
        assert!(rows.iter().all(|r| r.actor_id == actor && r.repository_id == repo));
    }
}

