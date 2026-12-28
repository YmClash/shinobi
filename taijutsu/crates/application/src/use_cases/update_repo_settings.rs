//! Use Case: UpdateRepoSettings — Réglages d'un dépôt (Phase 42-pre-Fix).
//!
//! V2 minimale : opt-in de confidentialité IA `allow_external_llm`.
//! **Réservé au owner** (un maintainer ne peut pas décider d'envoyer le
//! code du dépôt à un tiers).
//!
//! Phase 43-D — Merge Guards 🛡️ : protections du merge, également owner-only
//! (un maintainer ne peut pas lever la protection qu'il devrait respecter).
//! Phase D2 — Protection de branche au push 🔒 : même règle owner-only.
//! Phase 42-pre V2 — Routage LLM par dépôt 🧠 : surcharges par tâche,
//! également owner-only et validées contre les fournisseurs configurés.

use std::sync::Arc;

use tracing::{info, instrument};
use uuid::Uuid;

use domain::entities::branch_protection::{sanitize_patterns, BranchProtectionRules};
use domain::entities::llm_routing::{LlmRoute, RepoLlmRoutes};
use domain::entities::merge_guard::MergeGuardRules;
use domain::entities::repository::Visibility;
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

    /// Phase 42-pre V2 — Remplace les surcharges de routage LLM du dépôt.
    ///
    /// Les clés `None` sont omises en BDD (`{}` pour revenir aux routes globales).
    /// Le Privacy Shield (`allow_external_llm`) continue de prévaloir à l'exécution.
    ///
    /// # Errors
    /// - `Forbidden` : l'acteur n'est pas owner du dépôt.
    /// - `BusinessRule` : fournisseur distant non configuré sur le serveur (422).
    /// - `NotFound` : dépôt inexistant.
    #[instrument(skip(self, available_remotes))]
    pub async fn set_llm_routes(
        &self,
        actor_id: &Uuid,
        repository_id: &Uuid,
        routes: &RepoLlmRoutes,
        available_remotes: &[LlmRoute],
    ) -> Result<RepoLlmRoutes, DomainError> {
        let role = self.repo_repo.get_role(actor_id, repository_id).await?;
        if role.as_deref() != Some("owner") {
            return Err(DomainError::Forbidden(
                "Seul le propriétaire peut modifier le routage LLM du dépôt".to_string(),
            ));
        }

        routes.validate_against(available_remotes)?;

        if !self.repo_repo.update_llm_routes(repository_id, routes).await? {
            return Err(DomainError::NotFound {
                entity_type: "Repository",
                id: *repository_id,
            });
        }

        info!(
            actor_id = %actor_id,
            repository_id = %repository_id,
            llm_routes = ?routes,
            "🧠 Routage LLM du dépôt mis à jour"
        );
        Ok(routes.clone())
    }

    /// Phase 42-pre V2 — Bascule la visibilité du dépôt (`public` ↔ `private`).
    ///
    /// Option 1A + 2A : autorisé même si des forks existent (ils restent
    /// indépendants) et laisse `allow_external_llm` sous le contrôle explicite
    /// du propriétaire.
    ///
    /// # Errors
    /// - `Forbidden` : l'acteur n'est pas owner du dépôt.
    /// - `NotFound` : dépôt inexistant.
    #[instrument(skip(self))]
    pub async fn set_visibility(
        &self,
        actor_id: &Uuid,
        repository_id: &Uuid,
        visibility: Visibility,
    ) -> Result<Visibility, DomainError> {
        let role = self.repo_repo.get_role(actor_id, repository_id).await?;
        if role.as_deref() != Some("owner") {
            return Err(DomainError::Forbidden(
                "Seul le propriétaire peut modifier la visibilité du dépôt".to_string(),
            ));
        }

        if !self.repo_repo.update_visibility(repository_id, visibility).await? {
            return Err(DomainError::NotFound {
                entity_type: "Repository",
                id: *repository_id,
            });
        }

        info!(
            actor_id = %actor_id,
            repository_id = %repository_id,
            visibility = visibility.as_sql_str(),
            "👁️ Visibilité du dépôt mise à jour"
        );
        Ok(visibility)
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
        llm_routes: Mutex<Vec<RepoLlmRoutes>>,
        visibilities: Mutex<Vec<Visibility>>,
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
        async fn update_llm_routes(&self, _: &Uuid, routes: &RepoLlmRoutes) -> Result<bool, DomainError> {
            self.llm_routes.lock().unwrap().push(routes.clone());
            Ok(true)
        }
        async fn update_visibility(&self, _: &Uuid, visibility: Visibility) -> Result<bool, DomainError> {
            self.visibilities.lock().unwrap().push(visibility);
            Ok(true)
        }
    }

    fn uc(role: Option<&str>) -> (UpdateRepoSettingsUseCase, Arc<MockRepoRepo>) {
        let repo = Arc::new(MockRepoRepo {
            role: role.map(String::from),
            calls: Mutex::new(vec![]),
            guards: Mutex::new(vec![]),
            protections: Mutex::new(vec![]),
            llm_routes: Mutex::new(vec![]),
            visibilities: Mutex::new(vec![]),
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

    // ── Phase 42-pre V2 — Routage LLM par dépôt ──

    #[tokio::test]
    async fn owner_sets_and_resets_llm_routes() {
        let (uc, repo) = uc(Some("owner"));
        let routes = RepoLlmRoutes {
            default: Some(LlmRoute::Ollama),
            sannin: Some(LlmRoute::Gemini),
            ..Default::default()
        };
        let saved = uc
            .set_llm_routes(&Uuid::new_v4(), &Uuid::new_v4(), &routes, &[LlmRoute::Gemini])
            .await
            .unwrap();
        assert_eq!(saved, routes);

        // Reset complet `{}` toujours accepté (même sans fournisseur distant).
        let reset = uc
            .set_llm_routes(&Uuid::new_v4(), &Uuid::new_v4(), &RepoLlmRoutes::default(), &[])
            .await
            .unwrap();
        assert!(reset.is_empty());
        assert_eq!(repo.llm_routes.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn llm_routes_owner_only_and_rejects_unconfigured_remote() {
        let routes = RepoLlmRoutes {
            ronin: Some(LlmRoute::DeepSeek),
            ..Default::default()
        };

        // Non-owner → 403 Forbidden (avant même la validation des providers)
        for role in [Some("maintainer"), None] {
            let (uc, repo) = uc(role);
            let err = uc
                .set_llm_routes(&Uuid::new_v4(), &Uuid::new_v4(), &routes, &[LlmRoute::DeepSeek])
                .await
                .unwrap_err();
            assert!(matches!(err, DomainError::Forbidden(_)));
            assert!(repo.llm_routes.lock().unwrap().is_empty());
        }

        // Owner avec fournisseur distant non configuré → 422 BusinessRule
        let (owner_uc, owner_repo) = uc(Some("owner"));
        let err = owner_uc
            .set_llm_routes(&Uuid::new_v4(), &Uuid::new_v4(), &routes, &[LlmRoute::Gemini])
            .await
            .unwrap_err();
        assert!(matches!(err, DomainError::BusinessRule(_)));
        assert!(owner_repo.llm_routes.lock().unwrap().is_empty());
    }

    // ── Visibilité du dépôt (public ↔ private) ──

    #[tokio::test]
    async fn owner_can_toggle_visibility_and_non_owner_is_forbidden() {
        let (owner_uc, owner_repo) = uc(Some("owner"));
        assert_eq!(
            owner_uc.set_visibility(&Uuid::new_v4(), &Uuid::new_v4(), Visibility::Private).await.unwrap(),
            Visibility::Private
        );
        assert_eq!(
            owner_uc.set_visibility(&Uuid::new_v4(), &Uuid::new_v4(), Visibility::Public).await.unwrap(),
            Visibility::Public
        );
        assert_eq!(
            *owner_repo.visibilities.lock().unwrap(),
            vec![Visibility::Private, Visibility::Public]
        );

        for role in [Some("maintainer"), None] {
            let (other_uc, other_repo) = uc(role);
            let err = other_uc
                .set_visibility(&Uuid::new_v4(), &Uuid::new_v4(), Visibility::Public)
                .await
                .unwrap_err();
            assert!(matches!(err, DomainError::Forbidden(_)));
            assert!(other_repo.visibilities.lock().unwrap().is_empty());
        }
    }
}
