//! Use Case : Gestion des Commit Statuses — Phase 39 (Le Pont CI/CD) 🌉
//!
//! Permet aux pipelines CI/CD externes de reporter le statut de leurs
//! builds dans Shinobi via l'API REST.
//!
//! ## Méthodes
//! - `create_or_update_status()` : UPSERT un statut (POST)
//! - `list_statuses()` : Liste les statuts d'un commit (GET)
//! - `combined_status()` : Calcule le statut combiné (GET /combined)
//!
//! ## Sécurité
//! - L'acteur doit être authentifié (JWT ou PAT)
//! - Le dépôt doit exister (résolu via owner/repo_name)
//! - Validation du state au niveau applicatif (pas de VARCHAR invalide)
//! - **Phase 43-D** — écriture publique réservée aux collaborateurs
//!   (owner/maintainer/contributor) ; l'espace `jutsu/*` est réservé aux
//!   rapporteurs internes (Jutsu Runner, Swarm) → un tiers ne peut ni lever
//!   un veto du Tribunal ni maquiller une CI pour passer les Merge Guards.
//! - **Phase D9** — héritage RBAC plafonné (`contributor`) pour les Service
//!   Accounts (`parent_id`), validation `target_url` (`http://`/`https://`),
//!   contrôle d'accès en lecture sur dépôts privés.

use std::sync::Arc;

use tracing::{debug, info};
use uuid::Uuid;

use domain::entities::actor::{check_repo_read_access, effective_repo_role};
use domain::entities::commit_status::{
    validate_target_url, CombinedStatus, CommitStatus, CommitStatusState,
};
use domain::entities::merge_guard::{is_reserved_context, RESERVED_STATUS_PREFIX};
use domain::entities::repository::Repository;
use domain::errors::DomainError;
use domain::ports::actor_repository::ActorRepository;
use domain::ports::commit_status_repository::CommitStatusRepository;
use domain::ports::repo_repository::RepoRepository;

/// Use case CRUD pour les statuts de commit CI/CD.
pub struct ManageCommitStatusesUseCase {
    commit_status_repo: Arc<dyn CommitStatusRepository>,
    repo_repo: Arc<dyn RepoRepository>,
    actor_repo: Arc<dyn ActorRepository>,
}

impl ManageCommitStatusesUseCase {
    /// Construit le use case.
    pub fn new(
        commit_status_repo: Arc<dyn CommitStatusRepository>,
        repo_repo: Arc<dyn RepoRepository>,
        actor_repo: Arc<dyn ActorRepository>,
    ) -> Self {
        Self {
            commit_status_repo,
            repo_repo,
            actor_repo,
        }
    }

    /// Crée ou met à jour un statut de commit.
    ///
    /// # Validations
    /// - Le dépôt existe (résolu via owner/repo_name)
    /// - Le state est valide (pending | success | failure | error)
    /// - Le context n'est pas vide
    /// - Le commit_id n'est pas vide
    pub async fn create_or_update_status(
        &self,
        actor_id: Uuid,
        owner: &str,
        repo_name: &str,
        commit_id: &str,
        state: &str,
        context: &str,
        description: Option<String>,
        target_url: Option<String>,
    ) -> Result<CommitStatus, DomainError> {
        // ── 1-3. Valider state / context / commit_id / target_url ──
        let status_state = Self::validate(commit_id, state, context)?;
        let target_url = Self::normalize_and_validate_target_url(target_url)?;

        // ── 4. Résoudre le dépôt via owner/name ──
        let repo = self.resolve_repo(owner, repo_name).await?;

        // ── 4b. Phase 43-D / D9 — RBAC (héritage Service Account plafonné) + `jutsu/*` réservé ──
        let role = resolve_effective_repo_role(
            self.actor_repo.as_ref(),
            self.repo_repo.as_ref(),
            &actor_id,
            &repo,
        )
        .await?;
        check_public_status_write(role.as_deref(), context)?;

        // ── 5. Construire et upsert ──
        self.upsert(actor_id, repo.id, commit_id, status_state, context, description, target_url)
            .await
    }

    /// Phase 42-pre-Fix — Reporte un statut pour un dépôt connu par son UUID.
    ///
    /// Utilisé par les reporters **internes** (Jutsu Runner, Kage Bunshin,
    /// watchdog) qui connaissent déjà le `repository_id` : évite la
    /// résolution `owner/name` (source du bug « Repository [0000…] »).
    pub async fn report_for_repository(
        &self,
        actor_id: Uuid,
        repository_id: Uuid,
        commit_id: &str,
        state: &str,
        context: &str,
        description: Option<String>,
    ) -> Result<CommitStatus, DomainError> {
        let status_state = Self::validate(commit_id, state, context)?;

        // Vérifier l'existence du dépôt (FK + message d'erreur explicite)
        self.repo_repo
            .find_by_id(&repository_id)
            .await?
            .ok_or(DomainError::NotFound {
                entity_type: "Repository",
                id: repository_id,
            })?;

        self.upsert(actor_id, repository_id, commit_id, status_state, context, description, None)
            .await
    }

    /// Validation commune (state, context, commit_id).
    fn validate(
        commit_id: &str,
        state: &str,
        context: &str,
    ) -> Result<CommitStatusState, DomainError> {
        // ── 1. Valider le state ──
        let status_state = CommitStatusState::from_sql(state)
            .ok_or_else(|| DomainError::BusinessRule(
                format!("État invalide: '{}'. Valeurs autorisées: pending, success, failure, error", state),
            ))?;

        // ── 2. Valider le context ──
        if context.is_empty() {
            return Err(DomainError::BusinessRule(
                "Le context ne peut pas être vide".to_string(),
            ));
        }
        if context.len() > 255 {
            return Err(DomainError::BusinessRule(
                "Le context ne peut pas dépasser 255 caractères".to_string(),
            ));
        }

        // ── 3. Valider le commit_id ──
        if commit_id.is_empty() {
            return Err(DomainError::BusinessRule(
                "Le commit_id ne peut pas être vide".to_string(),
            ));
        }
        if commit_id.len() > 64 {
            return Err(DomainError::BusinessRule(
                "Le commit_id ne peut pas dépasser 64 caractères".to_string(),
            ));
        }

        Ok(status_state)
    }

    /// Phase D9 — Nettoie et valide `target_url` (vide/espaces → `None`, sinon `http(s)://` strict).
    fn normalize_and_validate_target_url(
        target_url: Option<String>,
    ) -> Result<Option<String>, DomainError> {
        let Some(raw) = target_url else {
            return Ok(None);
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        validate_target_url(trimmed)?;
        Ok(Some(trimmed.to_string()))
    }

    /// Construit et upsert le statut.
    #[allow(clippy::too_many_arguments)]
    async fn upsert(
        &self,
        actor_id: Uuid,
        repository_id: Uuid,
        commit_id: &str,
        status_state: CommitStatusState,
        context: &str,
        description: Option<String>,
        target_url: Option<String>,
    ) -> Result<CommitStatus, DomainError> {
        let state_str = status_state.as_sql_str();
        let status = CommitStatus::new(
            repository_id,
            commit_id.to_string(),
            context.to_string(),
            status_state,
            description,
            target_url,
            Some(actor_id),
        );

        let result = self.commit_status_repo.upsert(&status).await?;

        info!(
            repo_id = %repository_id,
            commit_id = %commit_id,
            context = %context,
            state = %state_str,
            "🌉 Commit status upserted"
        );

        Ok(result)
    }

    /// Liste tous les statuts d'un commit (Phase D9 : contrôle de lecture sur dépôt privé).
    pub async fn list_statuses(
        &self,
        actor_id: Uuid,
        owner: &str,
        repo_name: &str,
        commit_id: &str,
    ) -> Result<Vec<CommitStatus>, DomainError> {
        let repo = self.resolve_repo(owner, repo_name).await?;
        self.ensure_read_access(&actor_id, &repo).await?;
        self.commit_status_repo.list_by_commit(&repo.id, commit_id).await
    }

    /// Calcule le statut combiné d'un commit (Phase D9 : contrôle de lecture sur dépôt privé).
    ///
    /// Logique GitHub-style :
    /// - `Success` si **tous** les statuts sont `Success`
    /// - `Pending` si ≥1 est `Pending` (et aucun `Failure`/`Error`)
    /// - `Failure` sinon
    pub async fn combined_status(
        &self,
        actor_id: Uuid,
        owner: &str,
        repo_name: &str,
        commit_id: &str,
    ) -> Result<CombinedStatus, DomainError> {
        let repo = self.resolve_repo(owner, repo_name).await?;
        self.ensure_read_access(&actor_id, &repo).await?;
        let statuses = self.commit_status_repo.list_by_commit(&repo.id, commit_id).await?;
        Ok(CombinedStatus::from_statuses(statuses))
    }

    // ── Helpers privés ───────────────────────────────────────────

    /// Phase D9 — Vérifie le droit de lecture (zéro requête supplémentaire sur dépôt public).
    async fn ensure_read_access(
        &self,
        actor_id: &Uuid,
        repo: &Repository,
    ) -> Result<(), DomainError> {
        if repo.is_public() {
            return Ok(());
        }
        let role = resolve_effective_repo_role(
            self.actor_repo.as_ref(),
            self.repo_repo.as_ref(),
            actor_id,
            repo,
        )
        .await?;
        check_repo_read_access(false, role.as_deref())
    }

    /// Résout un dépôt via owner/name.
    async fn resolve_repo(
        &self,
        owner: &str,
        repo_name: &str,
    ) -> Result<domain::entities::repository::Repository, DomainError> {
        let owner_actor = self
            .actor_repo
            .find_by_handle(owner)
            .await?
            .ok_or_else(|| DomainError::NotFound {
                entity_type: "Actor",
                id: Uuid::nil(),
            })?;

        self.repo_repo
            .find_by_owner_and_name(&owner_actor.id, repo_name)
            .await?
            .ok_or_else(|| DomainError::NotFound {
                entity_type: "Repository",
                id: Uuid::nil(),
            })
    }
}

/// Phase D9 — Résout le rôle effectif d'un acteur sur un dépôt, avec héritage
/// RBAC Phase 25 **plafonné** (`contributor`) pour les Service Accounts.
///
/// 1. Un rôle direct (`owner_id` ou table `collaborators`) prime toujours :
///    permet aussi à la future session *Fellow* de restreindre explicitement
///    un bot en `viewer`.
/// 2. Sans rôle direct, un `AiAgent` muni d'un `parent_id` hérite du rôle de
///    son parent humain via la règle pure [`effective_repo_role`] (plafonné à
///    `contributor`, jamais `owner` ni `maintainer`).
///
/// Partagé entre `POST /statuses` (Phase D9), `GET /statuses` sur dépôt privé
/// et `POST /pipelines/trigger` (Phase D1/D9).
pub async fn resolve_effective_repo_role(
    actor_repo: &dyn ActorRepository,
    repo_repo: &dyn RepoRepository,
    actor_id: &Uuid,
    repo: &Repository,
) -> Result<Option<String>, DomainError> {
    let direct = if *actor_id == repo.owner_id {
        Some("owner".to_string())
    } else {
        repo_repo.get_role(actor_id, &repo.id).await?
    };
    if direct.is_some() {
        return Ok(direct);
    }

    let Some(actor) = actor_repo.find_by_id(actor_id).await? else {
        return Ok(None);
    };
    if !actor.is_ai() {
        return Ok(None);
    }
    let Some(parent_id) = actor.parent_id else {
        return Ok(None);
    };

    let parent_role = if parent_id == repo.owner_id {
        Some("owner".to_string())
    } else {
        repo_repo.get_role(&parent_id, &repo.id).await?
    };

    let inherited = effective_repo_role(None, true, parent_role.as_deref()).map(str::to_string);
    if let Some(ref role) = inherited {
        debug!(
            bot_id = %actor.id,
            bot_handle = %actor.handle,
            parent_id = %parent_id,
            repo_id = %repo.id,
            effective_role = %role,
            "🤖 Rôle effectif hérité (plafonné) pour le Service Account"
        );
    }
    Ok(inherited)
}

/// Phase D1 — Garde de rôle partagé : collaborateur avec droit d'écriture
/// (`owner` | `maintainer` | `contributor`), ni `viewer` ni anonyme.
///
/// Réutilisé par l'écriture de statuts (Phase 43-D) et par le déclenchement
/// manuel de pipelines (Phase D1). `action` complète le message d'erreur.
pub fn check_repo_write_role(role: Option<&str>, action: &str) -> Result<(), DomainError> {
    match role {
        Some("owner" | "maintainer" | "contributor") => Ok(()),
        _ => Err(DomainError::Forbidden(format!(
            "Seuls les collaborateurs du dépôt peuvent {action}"
        ))),
    }
}

/// Phase 43-D — Autorise une écriture de statut via l'API **publique**.
///
/// - collaborateur avec droit d'écriture requis (pas `viewer`, pas anonyme) ;
/// - espace `jutsu/*` interdit (réservé aux rapporteurs internes).
pub fn check_public_status_write(role: Option<&str>, context: &str) -> Result<(), DomainError> {
    check_repo_write_role(role, "publier un statut de commit")?;
    if is_reserved_context(context) {
        return Err(DomainError::Forbidden(format!(
            "Le contexte `{context}` est réservé : l'espace `{RESERVED_STATUS_PREFIX}*` appartient aux rapporteurs internes de Shinobi"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_write_role_shared_guard() {
        // Phase D1 — même garde pour les statuts et le déclenchement manuel.
        for role in ["owner", "maintainer", "contributor"] {
            assert!(check_repo_write_role(Some(role), "déclencher un pipeline").is_ok());
        }
        for role in [Some("viewer"), None] {
            let err = check_repo_write_role(role, "déclencher un pipeline").unwrap_err();
            assert!(matches!(err, DomainError::Forbidden(ref m) if m.contains("déclencher un pipeline")));
        }
    }

    #[test]
    fn collaborators_can_publish_external_contexts() {
        for role in ["owner", "maintainer", "contributor"] {
            assert!(check_public_status_write(Some(role), "drone/build").is_ok());
        }
    }

    #[test]
    fn viewers_and_strangers_are_forbidden() {
        for role in [Some("viewer"), None] {
            let err = check_public_status_write(role, "drone/build").unwrap_err();
            assert!(matches!(err, DomainError::Forbidden(_)));
        }
    }

    #[test]
    fn reserved_namespace_is_refused_even_for_owner() {
        for ctx in ["jutsu/swarm", "jutsu/E2E"] {
            let err = check_public_status_write(Some("owner"), ctx).unwrap_err();
            assert!(matches!(err, DomainError::Forbidden(ref m) if m.contains("réservé")));
        }
    }

    // ── Phase D9 — Tests use case (Service Account, target_url, dépôt privé) ──

    use std::collections::HashMap;
    use std::sync::Mutex;
    use async_trait::async_trait;
    use domain::entities::actor::{Actor, ActorType};
    use domain::entities::repository::Visibility;
    use domain::ports::actor_repository::PatInfo;

    struct MemActorRepo(Vec<Actor>);

    #[async_trait]
    impl ActorRepository for MemActorRepo {
        async fn save(&self, _: &Actor) -> Result<(), DomainError> { Ok(()) }
        async fn find_by_id(&self, id: &Uuid) -> Result<Option<Actor>, DomainError> {
            Ok(self.0.iter().find(|a| a.id == *id).cloned())
        }
        async fn find_by_handle(&self, handle: &str) -> Result<Option<Actor>, DomainError> {
            Ok(self.0.iter().find(|a| a.handle == handle).cloned())
        }
        async fn find_by_email(&self, _: &str) -> Result<Option<Actor>, DomainError> { Ok(None) }
        async fn save_credential(&self, _: &Uuid, _: &str, _: &str, _: Option<&str>, _: Option<&str>) -> Result<(), DomainError> { Ok(()) }
        async fn find_credential_hash(&self, _: &Uuid, _: &str) -> Result<Option<String>, DomainError> { Ok(None) }
        async fn find_all_credential_hashes(&self, _: &Uuid, _: &str) -> Result<Vec<String>, DomainError> { Ok(vec![]) }
        async fn find_actor_by_credential_hash(&self, _: &str, _: &str) -> Result<Option<Actor>, DomainError> { Ok(None) }
        async fn find_by_github_id(&self, _: i64) -> Result<Option<Actor>, DomainError> { Ok(None) }
        async fn update_github_id(&self, _: &Uuid, _: i64) -> Result<(), DomainError> { Ok(()) }
        async fn update_github_token(&self, _: &Uuid, _: &str) -> Result<(), DomainError> { Ok(()) }
        async fn get_github_token(&self, _: &Uuid) -> Result<Option<String>, DomainError> { Ok(None) }
        async fn list_pats(&self, _: &Uuid) -> Result<Vec<PatInfo>, DomainError> { Ok(vec![]) }
        async fn list_service_accounts(&self, _: &Uuid) -> Result<Vec<Actor>, DomainError> { Ok(vec![]) }
        async fn delete_service_account(&self, _: &Uuid) -> Result<bool, DomainError> { Ok(false) }
    }

    struct MemRepoRepo {
        repo: Repository,
        roles: HashMap<Uuid, String>,
    }

    #[async_trait]
    impl RepoRepository for MemRepoRepo {
        async fn save(&self, _: &Repository) -> Result<(), DomainError> { Ok(()) }
        async fn find_by_id(&self, id: &Uuid) -> Result<Option<Repository>, DomainError> {
            Ok((self.repo.id == *id).then(|| self.repo.clone()))
        }
        async fn find_by_owner_and_name(&self, owner_id: &Uuid, name: &str) -> Result<Option<Repository>, DomainError> {
            Ok((self.repo.owner_id == *owner_id && self.repo.name == name).then(|| self.repo.clone()))
        }
        async fn list_by_owner(&self, _: &Uuid) -> Result<Vec<Repository>, DomainError> { Ok(vec![]) }
        async fn list_public(&self, _: usize) -> Result<Vec<Repository>, DomainError> { Ok(vec![]) }
        async fn add_collaborator(&self, _: &Uuid, _: &Uuid, _: &str) -> Result<(), DomainError> { Ok(()) }
        async fn is_collaborator(&self, actor_id: &Uuid, _: &Uuid) -> Result<bool, DomainError> {
            Ok(self.roles.contains_key(actor_id))
        }
        async fn get_role(&self, actor_id: &Uuid, _: &Uuid) -> Result<Option<String>, DomainError> {
            Ok(self.roles.get(actor_id).cloned())
        }
        async fn update_mirror_synced_at(&self, _: &Uuid) -> Result<(), DomainError> { Ok(()) }
        async fn soft_delete(&self, _: &Uuid) -> Result<bool, DomainError> { Ok(false) }
        async fn restore(&self, _: &Uuid) -> Result<bool, DomainError> { Ok(false) }
        async fn hard_delete(&self, _: &Uuid) -> Result<bool, DomainError> { Ok(false) }
        async fn list_deleted_by_owner(&self, _: &Uuid) -> Result<Vec<Repository>, DomainError> { Ok(vec![]) }
        async fn list_expired_trash(&self, _: i64) -> Result<Vec<Repository>, DomainError> { Ok(vec![]) }
        async fn count_forks(&self, _: &Uuid) -> Result<u64, DomainError> { Ok(0) }
        async fn find_fork_by_owner(&self, _: &Uuid, _: &Uuid) -> Result<Option<Repository>, DomainError> { Ok(None) }
    }

    #[derive(Default)]
    struct MemStatusRepo(Mutex<Vec<CommitStatus>>);

    #[async_trait]
    impl CommitStatusRepository for MemStatusRepo {
        async fn upsert(&self, status: &CommitStatus) -> Result<CommitStatus, DomainError> {
            let mut guard = self.0.lock().unwrap();
            guard.retain(|s| !(s.repository_id == status.repository_id && s.commit_id == status.commit_id && s.context == status.context));
            guard.push(status.clone());
            Ok(status.clone())
        }
        async fn list_by_commit(&self, repo_id: &Uuid, commit_id: &str) -> Result<Vec<CommitStatus>, DomainError> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .iter()
                .filter(|s| s.repository_id == *repo_id && s.commit_id == commit_id)
                .cloned()
                .collect())
        }
        async fn find_by_context(&self, _: &Uuid, _: &str, _: &str) -> Result<Option<CommitStatus>, DomainError> {
            Ok(None)
        }
    }

    fn make_repo(owner_id: Uuid, visibility: Visibility) -> Repository {
        Repository {
            id: Uuid::new_v4(),
            owner_id,
            name: "kunai-calc".to_string(),
            display_name: "Kunai Calc".to_string(),
            description: None,
            visibility,
            default_branch: "main".to_string(),
            created_at: chrono::Utc::now(),
            mirror_source_url: None,
            mirror_synced_at: None,
            deleted_at: None,
            forked_from_id: None,
            allow_external_llm: false,
            llm_routes: Default::default(),
            merge_guards: Default::default(),
            branch_protection: Default::default(),
        }
    }

    #[tokio::test]
    async fn service_account_of_owner_can_publish_external_status_but_not_reserved() {
        let owner = Actor::new("naruto", "Naruto", ActorType::Human);
        let bot = Actor::new_service_account("naruto-ci-bot", "CI Bot", owner.id);
        let stranger = Actor::new("sasuke", "Sasuke", ActorType::Human);
        let stranger_bot = Actor::new_service_account("sasuke-ci-bot", "Sasuke Bot", stranger.id);
        let repo = make_repo(owner.id, Visibility::Public);

        let uc = ManageCommitStatusesUseCase::new(
            Arc::new(MemStatusRepo::default()),
            Arc::new(MemRepoRepo { repo, roles: HashMap::from([(owner.id, "owner".to_string())]) }),
            Arc::new(MemActorRepo(vec![owner.clone(), bot.clone(), stranger.clone(), stranger_bot.clone()])),
        );

        // Bot de l'owner → autorisé sur un contexte externe, creator_id = bot
        let ok = uc
            .create_or_update_status(
                bot.id,
                "naruto",
                "kunai-calc",
                "deadbeef",
                "success",
                "drone/build",
                Some("Passed".into()),
                Some("https://ci.example.com/builds/1".into()),
            )
            .await
            .unwrap();
        assert_eq!(ok.creator_id, Some(bot.id));
        assert_eq!(ok.target_url.as_deref(), Some("https://ci.example.com/builds/1"));

        // Bot de l'owner → toujours refusé sur l'espace réservé `jutsu/*`
        let err = uc
            .create_or_update_status(bot.id, "naruto", "kunai-calc", "deadbeef", "success", "jutsu/ci", None, None)
            .await
            .unwrap_err();
        assert!(matches!(err, DomainError::Forbidden(ref m) if m.contains("réservé")));

        // Bot d'un tiers → refusé
        let err = uc
            .create_or_update_status(stranger_bot.id, "naruto", "kunai-calc", "deadbeef", "success", "drone/build", None, None)
            .await
            .unwrap_err();
        assert!(matches!(err, DomainError::Forbidden(_)));
    }

    #[tokio::test]
    async fn service_account_explicit_viewer_role_blocks_write_even_if_parent_is_owner() {
        let owner = Actor::new("naruto", "Naruto", ActorType::Human);
        let restricted_bot = Actor::new_service_account("naruto-readonly-bot", "RO Bot", owner.id);
        let repo = make_repo(owner.id, Visibility::Public);

        let uc = ManageCommitStatusesUseCase::new(
            Arc::new(MemStatusRepo::default()),
            Arc::new(MemRepoRepo {
                repo,
                roles: HashMap::from([
                    (owner.id, "owner".to_string()),
                    (restricted_bot.id, "viewer".to_string()),
                ]),
            }),
            Arc::new(MemActorRepo(vec![owner, restricted_bot.clone()])),
        );

        let err = uc
            .create_or_update_status(restricted_bot.id, "naruto", "kunai-calc", "deadbeef", "success", "ci/test", None, None)
            .await
            .unwrap_err();
        assert!(matches!(err, DomainError::Forbidden(_)));
    }

    #[tokio::test]
    async fn create_status_validates_target_url_and_normalizes_blank() {
        let owner = Actor::new("naruto", "Naruto", ActorType::Human);
        let repo = make_repo(owner.id, Visibility::Public);
        let uc = ManageCommitStatusesUseCase::new(
            Arc::new(MemStatusRepo::default()),
            Arc::new(MemRepoRepo { repo, roles: HashMap::from([(owner.id, "owner".to_string())]) }),
            Arc::new(MemActorRepo(vec![owner.clone()])),
        );

        let err = uc
            .create_or_update_status(
                owner.id,
                "naruto",
                "kunai-calc",
                "deadbeef",
                "success",
                "ci/test",
                None,
                Some("javascript:alert(1)".into()),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, DomainError::BusinessRule(_)));

        let blank = uc
            .create_or_update_status(
                owner.id,
                "naruto",
                "kunai-calc",
                "deadbeef",
                "success",
                "ci/test",
                None,
                Some("   ".into()),
            )
            .await
            .unwrap();
        assert_eq!(blank.target_url, None);
    }

    #[tokio::test]
    async fn private_repo_status_reads_require_repo_access() {
        let owner = Actor::new("naruto", "Naruto", ActorType::Human);
        let bot = Actor::new_service_account("naruto-ci-bot", "CI Bot", owner.id);
        let stranger = Actor::new("sasuke", "Sasuke", ActorType::Human);
        let repo = make_repo(owner.id, Visibility::Private);

        let uc = ManageCommitStatusesUseCase::new(
            Arc::new(MemStatusRepo::default()),
            Arc::new(MemRepoRepo { repo, roles: HashMap::from([(owner.id, "owner".to_string())]) }),
            Arc::new(MemActorRepo(vec![owner.clone(), bot.clone(), stranger.clone()])),
        );

        assert!(uc.list_statuses(owner.id, "naruto", "kunai-calc", "deadbeef").await.is_ok());
        assert!(uc.list_statuses(bot.id, "naruto", "kunai-calc", "deadbeef").await.is_ok());
        assert!(uc.combined_status(bot.id, "naruto", "kunai-calc", "deadbeef").await.is_ok());
        assert!(matches!(
            uc.list_statuses(stranger.id, "naruto", "kunai-calc", "deadbeef").await,
            Err(DomainError::Forbidden(_))
        ));
        assert!(matches!(
            uc.combined_status(stranger.id, "naruto", "kunai-calc", "deadbeef").await,
            Err(DomainError::Forbidden(_))
        ));
    }
}
