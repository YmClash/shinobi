//! Use Case: UpdateRepoSettings — Réglages d'un dépôt (Phase 42-pre-Fix).
//!
//! V2 minimale : opt-in de confidentialité IA `allow_external_llm`.
//! **Réservé au owner** (un maintainer ne peut pas décider d'envoyer le
//! code du dépôt à un tiers).
//!
//! Phase 43-D — Merge Guards 🛡️ : protections du merge, également owner-only
//! (un maintainer ne peut pas lever la protection qu'il devrait respecter).
//! Phase D2 — Protection de branche au push 🔒 : même règle owner-only.

use std::sync::Arc;

use tracing::{info, instrument};
use uuid::Uuid;

use domain::entities::branch_protection::{sanitize_patterns, BranchProtectionRules};
use domain::entities::merge_guard::MergeGuardRules;
use domain::errors::DomainError;
use domain::ports::repo_repository::RepoRepository;

pub struct UpdateRepoSettingsUseCase {
    repo_repo: Arc<dyn RepoRepository>,
}

impl UpdateRepoSettingsUseCase {
    pub fn new(repo_repo: Arc<dyn RepoRepository>) -> Self {
        Self { repo_repo }
    }

    /// Active/désactive l'envoi du code à un LLM externe.
    ///
    /// # Errors
    /// - `Forbidden` : l'acteur n'est pas owner du dépôt.
    /// - `NotFound` : dépôt inexistant.
    #[instrument(skip(self))]
    pub async fn set_allow_external_llm(
        &self,
        actor_id: &Uuid,
        repository_id: &Uuid,
        allow: bool,
    ) -> Result<(), DomainError> {
        let role = self.repo_repo.get_role(actor_id, repository_id).await?;
        if role.as_deref() != Some("owner") {
            return Err(DomainError::Forbidden(
                "Seul le propriétaire peut modifier la politique de confidentialité IA".to_string(),
            ));
        }

        if !self.repo_repo.update_llm_policy(repository_id, allow).await? {
            return Err(DomainError::NotFound {
                entity_type: "Repository",
                id: *repository_id,
            });
        }

        info!(
            actor_id = %actor_id,
            repository_id = %repository_id,
            allow_external_llm = allow,
            "🔒 Politique de confidentialité IA mise à jour"
        );
        Ok(())
    }

    /// Phase 43-D — Met à jour les protections du merge.
    ///
    /// # Errors
    /// - `Forbidden` : l'acteur n'est pas owner du dépôt.
    /// - `NotFound` : dépôt inexistant.
    #[instrument(skip(self))]
    pub async fn set_merge_guards(
        &self,
        actor_id: &Uuid,
        repository_id: &Uuid,
        rules: MergeGuardRules,
    ) -> Result<(), DomainError> {
        let role = self.repo_repo.get_role(actor_id, repository_id).await?;
        if role.as_deref() != Some("owner") {
            return Err(DomainError::Forbidden(
                "Seul le propriétaire peut modifier les protections du merge".to_string(),
            ));
        }

        if !self.repo_repo.update_merge_guards(repository_id, rules).await? {
            return Err(DomainError::NotFound {
                entity_type: "Repository",
                id: *repository_id,
            });
        }

        info!(
            actor_id = %actor_id,
            repository_id = %repository_id,
            ci_mode = rules.ci_mode.as_sql_str(),
            swarm_veto_blocks = rules.swarm_veto_blocks,
            "🛡️ Merge Guards mis à jour"
        );
        Ok(())
    }

    /// Phase D2 — Met à jour les branches protégées contre le push direct.
    ///
    /// Les motifs sont normalisés et validés par le domaine
    /// (`sanitize_patterns`) ; retourne les règles effectivement enregistrées.
    ///
    /// # Errors
    /// - `Forbidden` : l'acteur n'est pas owner du dépôt.
    /// - `BusinessRule` : motif invalide (`*` seul, espaces, `*` hors suffixe…).
    /// - `NotFound` : dépôt inexistant.
    #[instrument(skip(self))]
    pub async fn set_branch_protection(
        &self,
        actor_id: &Uuid,
        repository_id: &Uuid,
        patterns: &[String],
        owner_can_push: bool,
    ) -> Result<BranchProtectionRules, DomainError> {
        let role = self.repo_repo.get_role(actor_id, repository_id).await?;
        if role.as_deref() != Some("owner") {
            return Err(DomainError::Forbidden(
                "Seul le propriétaire peut modifier la protection des branches".to_string(),
            ));
        }

        let rules = BranchProtectionRules { patterns: sanitize_patterns(patterns)?, owner_can_push };
        if !self.repo_repo.update_branch_protection(repository_id, &rules).await? {
            return Err(DomainError::NotFound {
                entity_type: "Repository",
                id: *repository_id,
            });
        }

        info!(
            actor_id = %actor_id,
            repository_id = %repository_id,
            patterns = ?rules.patterns,
            owner_can_push = rules.owner_can_push,
            "🔒 Protection des branches mise à jour"
        );
        Ok(rules)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use async_trait::async_trait;
    use domain::entities::repository::Repository;

    /// Mock minimal : seuls `get_role` et `update_llm_policy` sont utilisés.
    struct MockRepoRepo {
        role: Option<String>,
        calls: Mutex<Vec<bool>>,
        guards: Mutex<Vec<MergeGuardRules>>,
        protections: Mutex<Vec<BranchProtectionRules>>,
    }

    #[async_trait]
    impl RepoRepository for MockRepoRepo {
        async fn save(&self, _: &Repository) -> Result<(), DomainError> { unimplemented!() }
        async fn find_by_id(&self, _: &Uuid) -> Result<Option<Repository>, DomainError> { unimplemented!() }
        async fn find_by_owner_and_name(&self, _: &Uuid, _: &str) -> Result<Option<Repository>, DomainError> { unimplemented!() }
        async fn list_by_owner(&self, _: &Uuid) -> Result<Vec<Repository>, DomainError> { unimplemented!() }
        async fn list_public(&self, _: usize) -> Result<Vec<Repository>, DomainError> { unimplemented!() }
        async fn add_collaborator(&self, _: &Uuid, _: &Uuid, _: &str) -> Result<(), DomainError> { unimplemented!() }
        async fn is_collaborator(&self, _: &Uuid, _: &Uuid) -> Result<bool, DomainError> { unimplemented!() }
        async fn get_role(&self, _: &Uuid, _: &Uuid) -> Result<Option<String>, DomainError> {
            Ok(self.role.clone())
        }
        async fn update_mirror_synced_at(&self, _: &Uuid) -> Result<(), DomainError> { unimplemented!() }
        async fn soft_delete(&self, _: &Uuid) -> Result<bool, DomainError> { unimplemented!() }
        async fn restore(&self, _: &Uuid) -> Result<bool, DomainError> { unimplemented!() }
        async fn hard_delete(&self, _: &Uuid) -> Result<bool, DomainError> { unimplemented!() }
        async fn list_deleted_by_owner(&self, _: &Uuid) -> Result<Vec<Repository>, DomainError> { unimplemented!() }
        async fn list_expired_trash(&self, _: i64) -> Result<Vec<Repository>, DomainError> { unimplemented!() }
        async fn count_forks(&self, _: &Uuid) -> Result<u64, DomainError> { unimplemented!() }
        async fn find_fork_by_owner(&self, _: &Uuid, _: &Uuid) -> Result<Option<Repository>, DomainError> { unimplemented!() }
        async fn update_llm_policy(&self, _: &Uuid, allow: bool) -> Result<bool, DomainError> {
            self.calls.lock().unwrap().push(allow);
            Ok(true)
        }
        async fn update_merge_guards(&self, _: &Uuid, rules: MergeGuardRules) -> Result<bool, DomainError> {
            self.guards.lock().unwrap().push(rules);
            Ok(true)
        }
        async fn update_branch_protection(&self, _: &Uuid, rules: &BranchProtectionRules) -> Result<bool, DomainError> {
            self.protections.lock().unwrap().push(rules.clone());
            Ok(true)
        }
    }

    fn uc(role: Option<&str>) -> (UpdateRepoSettingsUseCase, Arc<MockRepoRepo>) {
        let repo = Arc::new(MockRepoRepo {
            role: role.map(String::from),
            calls: Mutex::new(vec![]),
            guards: Mutex::new(vec![]),
            protections: Mutex::new(vec![]),
        });
        (UpdateRepoSettingsUseCase::new(repo.clone()), repo)
    }

    #[tokio::test]
    async fn owner_can_toggle() {
        let (uc, repo) = uc(Some("owner"));
        uc.set_allow_external_llm(&Uuid::new_v4(), &Uuid::new_v4(), true).await.unwrap();
        assert_eq!(*repo.calls.lock().unwrap(), vec![true]);
    }

    #[tokio::test]
    async fn maintainer_is_forbidden() {
        let (uc, repo) = uc(Some("maintainer"));
        let err = uc.set_allow_external_llm(&Uuid::new_v4(), &Uuid::new_v4(), true).await.unwrap_err();
        assert!(matches!(err, DomainError::Forbidden(_)));
        assert!(repo.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn non_collaborator_is_forbidden() {
        let (uc, _) = uc(None);
        let err = uc.set_allow_external_llm(&Uuid::new_v4(), &Uuid::new_v4(), false).await.unwrap_err();
        assert!(matches!(err, DomainError::Forbidden(_)));
    }

    // ── Phase 43-D — Merge Guards ──

    const RULES: MergeGuardRules = MergeGuardRules {
        ci_mode: domain::entities::merge_guard::CiGuardMode::GreenRequired,
        swarm_veto_blocks: true,
    };

    #[tokio::test]
    async fn owner_can_set_merge_guards() {
        let (uc, repo) = uc(Some("owner"));
        uc.set_merge_guards(&Uuid::new_v4(), &Uuid::new_v4(), RULES).await.unwrap();
        assert_eq!(*repo.guards.lock().unwrap(), vec![RULES]);
    }

    #[tokio::test]
    async fn maintainer_cannot_lift_merge_guards() {
        for role in [Some("maintainer"), None] {
            let (uc, repo) = uc(role);
            let err = uc.set_merge_guards(&Uuid::new_v4(), &Uuid::new_v4(), MergeGuardRules::default()).await.unwrap_err();
            assert!(matches!(err, DomainError::Forbidden(_)));
            assert!(repo.guards.lock().unwrap().is_empty());
        }
    }

    // ── Phase D2 — Protection de branche ──

    #[tokio::test]
    async fn owner_sets_sanitized_branch_protection() {
        let (uc, repo) = uc(Some("owner"));
        let rules = uc
            .set_branch_protection(&Uuid::new_v4(), &Uuid::new_v4(), &["refs/heads/main".into(), "main".into(), "release/*".into()], false)
            .await
            .unwrap();
        assert_eq!(rules.patterns, vec!["main".to_string(), "release/*".to_string()]);
        assert!(!rules.owner_can_push);
        assert_eq!(*repo.protections.lock().unwrap(), vec![rules]);
    }

    #[tokio::test]
    async fn branch_protection_is_owner_only_and_validated() {
        let (maintainer_uc, maintainer_repo) = uc(Some("maintainer"));
        let err = maintainer_uc.set_branch_protection(&Uuid::new_v4(), &Uuid::new_v4(), &["main".into()], true).await.unwrap_err();
        assert!(matches!(err, DomainError::Forbidden(_)));
        assert!(maintainer_repo.protections.lock().unwrap().is_empty());

        let (owner_uc, owner_repo) = uc(Some("owner"));
        let err = owner_uc.set_branch_protection(&Uuid::new_v4(), &Uuid::new_v4(), &["*".into()], true).await.unwrap_err();
        assert!(matches!(err, DomainError::BusinessRule(_)));
        assert!(owner_repo.protections.lock().unwrap().is_empty());
    }
}
