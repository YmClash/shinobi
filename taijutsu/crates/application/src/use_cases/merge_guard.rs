//! Use Case: EvaluateMergeGuards — Phase 43-D (Merge Guards) 🛡️
//!
//! Source de vérité unique des protections du merge, partagée par :
//! - `MergeMrUseCase` (refus 409 / bypass owner) ;
//! - `GET /mrs/{n}/merge-guard` (panneau Makimono).
//!
//! Étapes : SHA de tête de la branche source (dépôt source : fork ou local)
//! → statuts du SHA dans le dépôt cible (+ fork si cross-repo)
//! → fusion de confiance (`merge_trusted_statuses`) → `evaluate_merge_guards`.
//!
//! Fail-closed : une erreur de lecture des statuts est propagée (le merge
//! échoue plutôt que de passer sans vérification).

use std::sync::Arc;

use tracing::warn;

use domain::entities::merge_guard::{
    evaluate_merge_guards, merge_trusted_statuses, GuardKind, MergeGuardReport, MergeGuardRules,
};
use domain::entities::merge_request::MergeRequest;
use domain::errors::DomainError;
use domain::ports::commit_status_repository::CommitStatusRepository;
use domain::ports::vcs_engine::{RefKind, VcsEngine};

pub struct EvaluateMergeGuardsUseCase {
    vcs: Arc<dyn VcsEngine>,
    status_repo: Arc<dyn CommitStatusRepository>,
}

impl EvaluateMergeGuardsUseCase {
    pub fn new(vcs: Arc<dyn VcsEngine>, status_repo: Arc<dyn CommitStatusRepository>) -> Self {
        Self { vcs, status_repo }
    }

    /// Évalue les protections d'une MR selon les règles de son dépôt cible.
    ///
    /// Aucune règle active → rapport vide, **sans aucune I/O**.
    pub async fn evaluate(
        &self,
        rules: MergeGuardRules,
        mr: &MergeRequest,
    ) -> Result<MergeGuardReport, DomainError> {
        if !rules.any() {
            return Ok(MergeGuardReport { rules, ..Default::default() });
        }
        let head = self.source_head(mr).await;
        let Some(sha) = head.clone() else {
            return Ok(evaluate_merge_guards(rules, None, &[]));
        };

        let target = self.status_repo.list_by_commit(&mr.repository_id, &sha).await?;
        let fork = match mr.source_repository_id {
            Some(src) if src != mr.repository_id => self.status_repo.list_by_commit(&src, &sha).await?,
            _ => Vec::new(),
        };
        let statuses = merge_trusted_statuses(target, fork);
        Ok(evaluate_merge_guards(rules, head, &statuses))
    }

    /// Tête de la branche source (SHA) dans le dépôt source (fork ou local).
    async fn source_head(&self, mr: &MergeRequest) -> Option<String> {
        let source_repo = mr.source_repository_id.unwrap_or(mr.repository_id);
        match self.vcs.list_refs(&source_repo).await {
            Ok(refs) => refs
                .into_iter()
                .find(|r| r.kind == RefKind::Branch && r.name == mr.source_branch)
                .map(|r| r.target),
            Err(e) => {
                warn!(mr_id = %mr.id, error = %e, "🛡️ Merge Guards — refs illisibles");
                None
            }
        }
    }
}

/// Décide si le merge peut avoir lieu au vu du rapport.
///
/// - non bloqué → `Ok(vec![])` (un éventuel `bypass` est ignoré) ;
/// - bloqué sans bypass → `MergeBlocked` (409) ;
/// - bloqué + bypass par un non-owner → `Forbidden` (403) ;
/// - bloqué + bypass par l'owner → `Ok(familles contournées)` (à tracer).
pub fn authorize_merge(
    report: &MergeGuardReport,
    bypass: bool,
    role: &str,
) -> Result<Vec<GuardKind>, DomainError> {
    if !report.is_blocked() {
        return Ok(Vec::new());
    }
    if !bypass {
        return Err(DomainError::MergeBlocked { reasons: report.summary() });
    }
    if role != "owner" {
        return Err(DomainError::Forbidden(
            "Seul le propriétaire peut contourner les protections du merge".to_string(),
        ));
    }
    Ok(report.blocking_kinds())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    use async_trait::async_trait;
    use domain::entities::commit_status::{CommitStatus, CommitStatusState};
    use domain::entities::content_id::ContentId;
    use domain::ports::vcs_engine::{FileDiff, RefInfo, TreeEntry};
    use uuid::Uuid;

    // ── Mocks ──

    /// VCS : seules les refs sont utilisées (branche → SHA).
    struct RefsVcs {
        refs: HashMap<Uuid, Vec<RefInfo>>,
    }

    #[async_trait]
    impl VcsEngine for RefsVcs {
        async fn list_refs(&self, repo: &Uuid) -> Result<Vec<RefInfo>, DomainError> {
            Ok(self.refs.get(repo).cloned().unwrap_or_default())
        }
        async fn init_workspace(&self, _: &Uuid, _: &Uuid) -> Result<(), DomainError> { Ok(()) }
        async fn create_operation(&self, _: &Uuid, _: &str, _: &[String], _: &[(String, Vec<u8>)]) -> Result<ContentId, DomainError> { Ok(ContentId::new("m")) }
        async fn resolve_head(&self, _: &Uuid) -> Result<Option<ContentId>, DomainError> { Ok(None) }
        async fn diff_since(&self, _: &Uuid, _: &ContentId) -> Result<Vec<String>, DomainError> { Ok(vec![]) }
        async fn list_tree(&self, _: &Uuid, _: &str, _: &str) -> Result<Vec<TreeEntry>, DomainError> { Ok(vec![]) }
        async fn read_blob(&self, _: &Uuid, _: &str, _: &str) -> Result<Vec<u8>, DomainError> { Ok(vec![]) }
        async fn diff_content(&self, _: &Uuid, _: &ContentId) -> Result<Vec<FileDiff>, DomainError> { Ok(vec![]) }
        async fn can_fast_forward(&self, _: &Uuid, _: &str, _: &str) -> Result<bool, DomainError> { Ok(true) }
        async fn merge_fast_forward(&self, _: &Uuid, _: &str, _: &str) -> Result<ContentId, DomainError> { Ok(ContentId::new("m")) }
        async fn squash_merge(&self, _: &Uuid, _: &str, _: &str, _: &str) -> Result<ContentId, DomainError> { Ok(ContentId::new("m")) }
        async fn diff_merge_base(&self, _: &Uuid, _: &str, _: &str) -> Result<Vec<FileDiff>, DomainError> { Ok(vec![]) }
        async fn clone_workspace(&self, _: &Uuid, _: &Uuid, _: &Uuid, _: &Uuid) -> Result<(), DomainError> { Ok(()) }
        async fn fetch_fork_refs(&self, _: &Uuid, _: &Uuid) -> Result<(), DomainError> { Ok(()) }
        async fn cleanup_fork_remote(&self, _: &Uuid, _: &Uuid) -> Result<(), DomainError> { Ok(()) }
        async fn delete_branch(&self, _: &Uuid, _: &str) -> Result<bool, DomainError> { Ok(true) }
    }

    /// Statuts par (dépôt, SHA) + compteur d'appels (court-circuit sans I/O).
    #[derive(Default)]
    struct MemStatuses {
        by_repo: HashMap<Uuid, Vec<CommitStatus>>,
        calls: Mutex<u32>,
    }

    #[async_trait]
    impl CommitStatusRepository for MemStatuses {
        async fn upsert(&self, s: &CommitStatus) -> Result<CommitStatus, DomainError> { Ok(s.clone()) }
        async fn list_by_commit(&self, repo: &Uuid, sha: &str) -> Result<Vec<CommitStatus>, DomainError> {
            *self.calls.lock().unwrap() += 1;
            Ok(self.by_repo.get(repo).cloned().unwrap_or_default().into_iter().filter(|s| s.commit_id == sha).collect())
        }
        async fn find_by_context(&self, _: &Uuid, _: &str, _: &str) -> Result<Option<CommitStatus>, DomainError> { Ok(None) }
    }

    const SHA: &str = "deadbeef";
    const BOTH: MergeGuardRules = MergeGuardRules {
        ci_mode: domain::entities::merge_guard::CiGuardMode::GreenIfPresent,
        swarm_veto_blocks: true,
    };

    fn branch(name: &str) -> RefInfo {
        RefInfo { name: name.into(), target: SHA.into(), kind: RefKind::Branch }
    }

    fn st(repo: Uuid, ctx: &str, state: CommitStatusState) -> CommitStatus {
        CommitStatus::new(repo, SHA.into(), ctx.into(), state, None, None, None)
    }

    fn mr(target: Uuid, source: Option<Uuid>) -> MergeRequest {
        let mut m = MergeRequest::new(target, Uuid::new_v4(), 1, "t".into(), None, "feature".into(), "main".into());
        m.source_repository_id = source;
        m
    }

    fn uc(refs: HashMap<Uuid, Vec<RefInfo>>, statuses: MemStatuses) -> (EvaluateMergeGuardsUseCase, Arc<MemStatuses>) {
        let s = Arc::new(statuses);
        (EvaluateMergeGuardsUseCase::new(Arc::new(RefsVcs { refs }), s.clone()), s)
    }

    // ── EvaluateMergeGuardsUseCase ──

    #[tokio::test]
    async fn no_rule_skips_all_io() {
        let target = Uuid::new_v4();
        let (uc, statuses) = uc(HashMap::new(), MemStatuses::default());
        let r = uc.evaluate(MergeGuardRules::default(), &mr(target, None)).await.unwrap();
        assert!(!r.is_blocked());
        assert_eq!(*statuses.calls.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn intra_repo_reads_head_statuses() {
        let target = Uuid::new_v4();
        let mut mem = MemStatuses::default();
        mem.by_repo.insert(target, vec![
            st(target, "jutsu/E2E", CommitStatusState::Success),
            st(target, "jutsu/swarm", CommitStatusState::Failure),
        ]);
        let (uc, statuses) = uc(HashMap::from([(target, vec![branch("feature")])]), mem);
        let r = uc.evaluate(BOTH, &mr(target, None)).await.unwrap();
        assert_eq!(r.head_sha.as_deref(), Some(SHA));
        assert_eq!(r.blocking_kinds(), vec![GuardKind::Swarm]);
        assert_eq!(*statuses.calls.lock().unwrap(), 1, "intra-repo : une seule lecture");
    }

    #[tokio::test]
    async fn cross_repo_fork_cannot_fake_swarm_or_external_ci() {
        let (target, fork) = (Uuid::new_v4(), Uuid::new_v4());
        let mut mem = MemStatuses::default();
        mem.by_repo.insert(target, vec![st(target, "jutsu/swarm", CommitStatusState::Failure)]);
        mem.by_repo.insert(fork, vec![
            st(fork, "jutsu/swarm", CommitStatusState::Success), // ignoré
            st(fork, "drone/build", CommitStatusState::Success), // ignoré (non réservé)
            st(fork, "jutsu/E2E", CommitStatusState::Pending),   // runner Jutsu → cru
        ]);
        // La tête est lue dans le fork.
        let (uc, _) = uc(HashMap::from([(fork, vec![branch("feature")])]), mem);
        let r = uc.evaluate(BOTH, &mr(target, Some(fork))).await.unwrap();
        assert_eq!(r.blocking_kinds(), vec![GuardKind::Ci, GuardKind::Swarm]);
        assert_eq!(r.checks[0].contexts, vec!["jutsu/E2E".to_string()]);
    }

    #[tokio::test]
    async fn missing_source_branch_blocks() {
        let target = Uuid::new_v4();
        let (uc, _) = uc(HashMap::new(), MemStatuses::default());
        let r = uc.evaluate(BOTH, &mr(target, None)).await.unwrap();
        assert!(r.head_sha.is_none());
        assert!(r.is_blocked());
    }

    // ── authorize_merge ──

    fn blocked_report() -> MergeGuardReport {
        let t = Uuid::new_v4();
        evaluate_merge_guards(BOTH, Some(SHA.into()), &[st(t, "jutsu/swarm", CommitStatusState::Failure)])
    }

    #[test]
    fn open_gate_ignores_bypass() {
        let r = evaluate_merge_guards(BOTH, Some(SHA.into()), &[]);
        assert_eq!(authorize_merge(&r, true, "maintainer").unwrap(), vec![]);
    }

    #[test]
    fn blocked_without_bypass_is_merge_blocked() {
        let err = authorize_merge(&blocked_report(), false, "owner").unwrap_err();
        assert!(matches!(err, DomainError::MergeBlocked { ref reasons } if reasons.contains("veto")));
    }

    #[test]
    fn maintainer_cannot_bypass() {
        let err = authorize_merge(&blocked_report(), true, "maintainer").unwrap_err();
        assert!(matches!(err, DomainError::Forbidden(_)));
    }

    #[test]
    fn owner_bypass_returns_bypassed_kinds() {
        assert_eq!(authorize_merge(&blocked_report(), true, "owner").unwrap(), vec![GuardKind::Swarm]);
    }
}
