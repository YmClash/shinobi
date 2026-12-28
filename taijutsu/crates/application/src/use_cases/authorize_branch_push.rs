//! Use Case: AuthorizeBranchPush — Phase D2 (Protection de branche au push) 🔒
//!
//! Point de décision unique pour toute écriture de refs par un humain ou un
//! agent (Git HTTP aujourd'hui ; SSH / édition web demain). La règle vit dans
//! le domaine ([`authorize_branch_push`]) ; ce use case :
//! 1. qualifie l'acteur (owner / collaborateur / agent IA) ;
//! 2. applique la politique et journalise la décision ;
//! 3. après acceptation par le backend Git, **trace** chaque contournement
//!    owner (journal `repo_audit_events`), avec détection a posteriori
//!    du force-push (non fast-forward).

use std::sync::Arc;

use chrono::Utc;
use tracing::{info, warn};
use uuid::Uuid;

use domain::entities::actor::Actor;
use domain::entities::branch_protection::{
    authorize_branch_push, BranchProtectionBypass, PushDecision, PusherKind, RefUpdate, RefUpdateKind,
};
use domain::entities::pipeline::normalize_branch;
use domain::entities::repository::Repository;
use domain::entities::repo_audit::RepoAuditEvent;
use domain::ports::repo_audit::RepoAuditRepository;
use domain::ports::vcs_engine::{RefKind, VcsEngine};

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
    audit: Option<Arc<dyn RepoAuditRepository>>,
}

impl AuthorizeBranchPushUseCase {
    pub fn new(audit: Option<Arc<dyn RepoAuditRepository>>) -> Self {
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
        // Le CGI peut répondre 200 tout en refusant une ref (`ng` interne :
        // verrou, non fast-forward refusé par Git…) : on ne trace que les refs
        // qui pointent réellement sur le nouveau SHA. Refs illisibles → on
        // trace quand même (mieux vaut une trace en trop qu'un contournement invisible).
        let current = vcs.list_refs(&repository_id).await.ok();
        for u in bypassed {
            if let (Some(refs), Some(branch)) = (&current, u.branch()) {
                let moved = refs.iter().any(|r| {
                    r.kind == RefKind::Branch && normalize_branch(&r.name) == branch && r.target == u.new_sha
                });
                if !moved {
                    info!(repo_id = %repository_id, ref_name = %u.ref_name, "🛡️ Ref non mise à jour par Git — aucune trace");
                    continue;
                }
            }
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
            if let Err(e) = audit.record(&RepoAuditEvent::from(&bypass)).await {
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
    use domain::ports::vcs_engine::{FileDiff, TreeEntry};
    use domain::ports::vcs_engine::RefInfo;

    const A: &str = "1111111111111111111111111111111111111111";
    const B: &str = "2222222222222222222222222222222222222222";

    #[derive(Default)]
    struct MemAudit(Mutex<Vec<RepoAuditEvent>>);

    #[async_trait]
    impl RepoAuditRepository for MemAudit {
        async fn record(&self, b: &RepoAuditEvent) -> Result<(), DomainError> {
            self.0.lock().unwrap().push(b.clone());
            Ok(())
        }

        async fn list_by_repo(
            &self,
            repository_id: &Uuid,
            event_type: Option<&str>,
            limit: usize,
            offset: usize,
        ) -> Result<(Vec<RepoAuditEvent>, i64), DomainError> {
            let mut items: Vec<RepoAuditEvent> = self
                .0
                .lock()
                .unwrap()
                .iter()
                .filter(|e| {
                    e.repository_id == *repository_id
                        && event_type.is_none_or(|t| e.event_type == t)
                })
                .cloned()
                .collect();
            items.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| b.id.cmp(&a.id)));
            let total = items.len() as i64;
            let page = items.into_iter().skip(offset).take(limit).collect();
            Ok((page, total))
        }
    }

    /// VCS : ascendance (`can_fast_forward`) + refs actuelles (`list_refs`).
    struct FfVcs {
        ff: bool,
        /// `None` → `list_refs` en erreur (vérification impossible).
        refs: Option<Vec<RefInfo>>,
    }

    #[async_trait]
    impl VcsEngine for FfVcs {
        async fn can_fast_forward(&self, _: &Uuid, _: &str, _: &str) -> Result<bool, DomainError> { Ok(self.ff) }
        async fn list_refs(&self, _: &Uuid) -> Result<Vec<RefInfo>, DomainError> {
            self.refs.clone().ok_or_else(|| DomainError::Internal("refs illisibles".into()))
        }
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

    fn main_at(sha: &str) -> Option<Vec<RefInfo>> {
        Some(vec![RefInfo { name: "main".into(), target: sha.into(), kind: RefKind::Branch }])
    }

    #[tokio::test]
    async fn bypass_is_recorded_with_force_detection() {
        let audit = Arc::new(MemAudit::default());
        let uc = AuthorizeBranchPushUseCase::new(Some(audit.clone()));
        let (actor, repo) = (Uuid::new_v4(), Uuid::new_v4());

        // Non fast-forward → forced = Some(true).
        uc.record_bypasses(&FfVcs { ff: false, refs: main_at(B) }, actor, repo, &[RefUpdate::new("refs/heads/main", A, B)]).await;
        // Création → forced = None.
        uc.record_bypasses(&FfVcs { ff: true, refs: main_at(B) }, actor, repo, &[RefUpdate::new("refs/heads/main", ZERO_SHA, B)]).await;
        // Fast-forward → forced = Some(false).
        uc.record_bypasses(&FfVcs { ff: true, refs: main_at(B) }, actor, repo, &[RefUpdate::new("refs/heads/main", A, B)]).await;

        let rows = audit.0.lock().unwrap();
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| r.event_type == "branch_protection_bypass"));
        assert_eq!((rows[0].payload["kind"].as_str(), rows[0].payload["forced"].as_bool()), (Some("update"), Some(true)));
        assert_eq!(rows[1].payload["kind"], "create");
        assert!(rows[1].payload["forced"].is_null());
        assert_eq!(rows[2].payload["forced"], false);
        assert!(rows.iter().all(|r| r.actor_id == actor && r.repository_id == repo));
    }

    #[tokio::test]
    async fn no_phantom_trace_when_git_did_not_move_the_ref() {
        // Le CGI a répondu 200 mais `main` pointe toujours sur l'ancien SHA.
        let audit = Arc::new(MemAudit::default());
        let uc = AuthorizeBranchPushUseCase::new(Some(audit.clone()));
        uc.record_bypasses(&FfVcs { ff: true, refs: main_at(A) }, Uuid::new_v4(), Uuid::new_v4(), &[RefUpdate::new("refs/heads/main", A, B)]).await;
        assert!(audit.0.lock().unwrap().is_empty());

        // Refs illisibles : on trace quand même (pas de contournement invisible).
        uc.record_bypasses(&FfVcs { ff: true, refs: None }, Uuid::new_v4(), Uuid::new_v4(), &[RefUpdate::new("refs/heads/main", A, B)]).await;
        assert_eq!(audit.0.lock().unwrap().len(), 1);
    }
}

