//! Use Case: ManageLabels — CRUD labels + assign/unassign à une issue.
//!
//! Phase S8-Ch1 : RBAC par rôle écriture effectif (`resolve_effective_repo_role`
//! + `check_repo_write_role`) et scoping strict par `repository_id` (anti-IDOR).

use std::sync::Arc;
use tracing::{info, instrument};
use uuid::Uuid;
use domain::entities::issue::{IssueEvent, IssueEventType, IssueLabel};
use domain::errors::DomainError;
use domain::ports::actor_repository::ActorRepository;
use domain::ports::issue_repository::IssueRepository;
use domain::ports::repo_repository::RepoRepository;

use crate::use_cases::manage_commit_statuses::{
    check_repo_write_role, resolve_effective_repo_role,
};

pub struct ManageLabelsUseCase {
    issue_repo: Arc<dyn IssueRepository>,
    repo_repo: Arc<dyn RepoRepository>,
    actor_repo: Arc<dyn ActorRepository>,
}

impl ManageLabelsUseCase {
    pub fn new(
        issue_repo: Arc<dyn IssueRepository>,
        repo_repo: Arc<dyn RepoRepository>,
        actor_repo: Arc<dyn ActorRepository>,
    ) -> Self {
        Self { issue_repo, repo_repo, actor_repo }
    }

    async fn require_write(
        &self,
        actor_id: &Uuid,
        repo_id: &Uuid,
        action: &str,
    ) -> Result<(), DomainError> {
        let repo_entity = self
            .repo_repo
            .find_by_id(repo_id)
            .await?
            .ok_or_else(|| DomainError::NotFound {
                entity_type: "Repository",
                id: *repo_id,
            })?;
        let role = resolve_effective_repo_role(
            self.actor_repo.as_ref(),
            self.repo_repo.as_ref(),
            actor_id,
            &repo_entity,
        )
        .await?;
        check_repo_write_role(role.as_deref(), action)
    }

    #[instrument(skip(self), fields(repo = %repo_id))]
    pub async fn create_label(&self, actor_id: &Uuid, repo_id: &Uuid, name: String, color: String, description: Option<String>) -> Result<IssueLabel, DomainError> {
        self.require_write(actor_id, repo_id, "créer des labels").await?;
        if name.trim().is_empty() {
            return Err(DomainError::BusinessRule("Le nom du label ne peut pas être vide".to_string()));
        }
        let label = IssueLabel::new(*repo_id, name, color, description);
        self.issue_repo.save_label(&label).await?;
        info!(label_id = %label.id, name = %label.name, "🏷️ Label créé");
        Ok(label)
    }

    pub async fn list_labels(&self, repo_id: &Uuid) -> Result<Vec<IssueLabel>, DomainError> {
        self.issue_repo.list_labels(repo_id).await
    }

    pub async fn delete_label(&self, actor_id: &Uuid, repo_id: &Uuid, label_id: &Uuid) -> Result<bool, DomainError> {
        self.require_write(actor_id, repo_id, "supprimer des labels").await?;
        let deleted = self.issue_repo.delete_label(repo_id, label_id).await?;
        if !deleted {
            return Err(DomainError::NotFound {
                entity_type: "IssueLabel",
                id: *label_id,
            });
        }
        Ok(true)
    }

    pub async fn add_label(&self, actor_id: &Uuid, repo_id: &Uuid, issue_number: i32, label_id: &Uuid) -> Result<(), DomainError> {
        self.require_write(actor_id, repo_id, "ajouter des labels").await?;
        if !self.issue_repo.label_belongs_to_repo(repo_id, label_id).await? {
            return Err(DomainError::NotFound {
                entity_type: "IssueLabel",
                id: *label_id,
            });
        }
        let issue = self.issue_repo.find_by_repo_and_number(repo_id, issue_number).await?
            .ok_or_else(|| DomainError::NotFound { entity_type: "Issue", id: Uuid::nil() })?;
        self.issue_repo.add_label_to_issue(&issue.id, label_id).await?;
        let event = IssueEvent::new(issue.id, *actor_id, IssueEventType::LabelAdded, serde_json::json!({"label_id": label_id}));
        self.issue_repo.save_event(&event).await?;
        Ok(())
    }

    pub async fn remove_label(&self, actor_id: &Uuid, repo_id: &Uuid, issue_number: i32, label_id: &Uuid) -> Result<(), DomainError> {
        self.require_write(actor_id, repo_id, "retirer des labels").await?;
        if !self.issue_repo.label_belongs_to_repo(repo_id, label_id).await? {
            return Err(DomainError::NotFound {
                entity_type: "IssueLabel",
                id: *label_id,
            });
        }
        let issue = self.issue_repo.find_by_repo_and_number(repo_id, issue_number).await?
            .ok_or_else(|| DomainError::NotFound { entity_type: "Issue", id: Uuid::nil() })?;
        self.issue_repo.remove_label_from_issue(repo_id, &issue.id, label_id).await?;
        let event = IssueEvent::new(issue.id, *actor_id, IssueEventType::LabelRemoved, serde_json::json!({"label_id": label_id}));
        self.issue_repo.save_event(&event).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use chrono::{DateTime, Utc};
    use std::collections::HashMap;
    use std::sync::Mutex;
    use domain::entities::actor::{Actor, ActorType};
    use domain::entities::issue::{Issue, IssueComment, IssueStatus};
    use domain::entities::repository::{Repository, Visibility};
    use domain::ports::actor_repository::PatInfo;
    use crate::use_cases::close_issue::CloseIssueUseCase;
    use crate::use_cases::create_issue::validate_issue_labels;
    use crate::use_cases::update_issue::{UpdateIssueCommand, UpdateIssueUseCase};

    struct MemActorRepo(Vec<Actor>);

    #[async_trait]
    impl ActorRepository for MemActorRepo {
        async fn save(&self, _: &Actor) -> Result<(), DomainError> { Ok(()) }
        async fn find_by_id(&self, id: &Uuid) -> Result<Option<Actor>, DomainError> {
            Ok(self.0.iter().find(|a| a.id == *id).cloned())
        }
        async fn find_by_handle(&self, _: &str) -> Result<Option<Actor>, DomainError> { Ok(None) }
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
        repos: HashMap<Uuid, Repository>,
        roles: HashMap<(Uuid, Uuid), String>,
    }

    #[async_trait]
    impl RepoRepository for MemRepoRepo {
        async fn save(&self, _: &Repository) -> Result<(), DomainError> { Ok(()) }
        async fn find_by_id(&self, id: &Uuid) -> Result<Option<Repository>, DomainError> {
            Ok(self.repos.get(id).cloned())
        }
        async fn find_by_owner_and_name(&self, _: &Uuid, _: &str) -> Result<Option<Repository>, DomainError> { Ok(None) }
        async fn list_by_owner(&self, _: &Uuid) -> Result<Vec<Repository>, DomainError> { Ok(vec![]) }
        async fn list_public(&self, _: usize) -> Result<Vec<Repository>, DomainError> { Ok(vec![]) }
        async fn add_collaborator(&self, _: &Uuid, _: &Uuid, _: &str) -> Result<(), DomainError> { Ok(()) }
        async fn is_collaborator(&self, actor_id: &Uuid, repo_id: &Uuid) -> Result<bool, DomainError> {
            Ok(self.roles.contains_key(&(*actor_id, *repo_id)))
        }
        async fn get_role(&self, actor_id: &Uuid, repo_id: &Uuid) -> Result<Option<String>, DomainError> {
            Ok(self.roles.get(&(*actor_id, *repo_id)).cloned())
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
    struct MemIssueRepo {
        issues: Mutex<Vec<Issue>>,
        labels: Mutex<Vec<IssueLabel>>,
        assignments: Mutex<Vec<(Uuid, Uuid)>>,
    }

    #[async_trait]
    impl IssueRepository for MemIssueRepo {
        async fn save(&self, issue: &Issue) -> Result<(), DomainError> {
            self.issues.lock().unwrap().push(issue.clone());
            Ok(())
        }
        async fn find_by_id(&self, id: &Uuid) -> Result<Option<Issue>, DomainError> {
            Ok(self.issues.lock().unwrap().iter().find(|i| i.id == *id).cloned())
        }
        async fn find_by_repo_and_number(&self, repo_id: &Uuid, number: i32) -> Result<Option<Issue>, DomainError> {
            Ok(self.issues.lock().unwrap().iter().find(|i| i.repository_id == *repo_id && i.number == number).cloned())
        }
        async fn list_by_repo(&self, _: &Uuid, _: Option<IssueStatus>, _: usize, _: usize) -> Result<Vec<Issue>, DomainError> { Ok(vec![]) }
        async fn update_status(&self, id: &Uuid, status: IssueStatus, closed_by: Option<Uuid>, closed_at: Option<DateTime<Utc>>) -> Result<bool, DomainError> {
            let mut guard = self.issues.lock().unwrap();
            if let Some(i) = guard.iter_mut().find(|i| i.id == *id) {
                i.status = status;
                i.closed_by = closed_by;
                i.closed_at = closed_at;
                return Ok(true);
            }
            Ok(false)
        }
        async fn update_title(&self, id: &Uuid, title: &str) -> Result<bool, DomainError> {
            let mut guard = self.issues.lock().unwrap();
            if let Some(i) = guard.iter_mut().find(|i| i.id == *id) {
                i.title = title.to_string();
                return Ok(true);
            }
            Ok(false)
        }
        async fn update_body(&self, _: &Uuid, _: Option<&str>) -> Result<bool, DomainError> { Ok(true) }
        async fn update_assignee(&self, _: &Uuid, _: Option<Uuid>) -> Result<bool, DomainError> { Ok(true) }
        async fn next_number(&self, _: &Uuid) -> Result<i32, DomainError> { Ok(1) }
        async fn count_by_repo(&self, _: &Uuid, _: Option<IssueStatus>) -> Result<i64, DomainError> { Ok(0) }
        async fn save_comment(&self, _: &IssueComment) -> Result<(), DomainError> { Ok(()) }
        async fn list_comments(&self, _: &Uuid) -> Result<Vec<IssueComment>, DomainError> { Ok(vec![]) }
        async fn update_comment(&self, _: &Uuid, _: &str) -> Result<bool, DomainError> { Ok(true) }
        async fn delete_comment(&self, _: &Uuid) -> Result<bool, DomainError> { Ok(true) }
        async fn save_event(&self, _: &IssueEvent) -> Result<(), DomainError> { Ok(()) }
        async fn list_events(&self, _: &Uuid) -> Result<Vec<IssueEvent>, DomainError> { Ok(vec![]) }
        async fn save_label(&self, label: &IssueLabel) -> Result<(), DomainError> {
            self.labels.lock().unwrap().push(label.clone());
            Ok(())
        }
        async fn list_labels(&self, repo_id: &Uuid) -> Result<Vec<IssueLabel>, DomainError> {
            Ok(self.labels.lock().unwrap().iter().filter(|l| l.repository_id == *repo_id).cloned().collect())
        }
        async fn delete_label(&self, repo_id: &Uuid, label_id: &Uuid) -> Result<bool, DomainError> {
            let mut guard = self.labels.lock().unwrap();
            let before = guard.len();
            guard.retain(|l| !(l.id == *label_id && l.repository_id == *repo_id));
            Ok(guard.len() < before)
        }
        async fn label_belongs_to_repo(&self, repo_id: &Uuid, label_id: &Uuid) -> Result<bool, DomainError> {
            Ok(self.labels.lock().unwrap().iter().any(|l| l.id == *label_id && l.repository_id == *repo_id))
        }
        async fn add_label_to_issue(&self, issue_id: &Uuid, label_id: &Uuid) -> Result<(), DomainError> {
            self.assignments.lock().unwrap().push((*issue_id, *label_id));
            Ok(())
        }
        async fn remove_label_from_issue(&self, repo_id: &Uuid, issue_id: &Uuid, label_id: &Uuid) -> Result<(), DomainError> {
            if self.label_belongs_to_repo(repo_id, label_id).await? {
                self.assignments.lock().unwrap().retain(|(i, l)| !(*i == *issue_id && *l == *label_id));
            }
            Ok(())
        }
        async fn get_issue_labels(&self, _: &Uuid) -> Result<Vec<IssueLabel>, DomainError> { Ok(vec![]) }
    }

    #[tokio::test]
    async fn labels_and_issue_mutations_enforce_write_role_and_prevent_cross_repo_idor() {
        let owner = Actor::new("naruto", "Naruto", ActorType::Human);
        let owner_bot = Actor::new_service_account("naruto-ci-bot", "CI Bot", owner.id);
        let viewer = Actor::new("hinata", "Hinata", ActorType::Human);
        let stranger = Actor::new("ymclash", "YmClash", ActorType::Human);

        let repo_a = Repository::new(owner.id, "kunai-calc", "Kunai Calc");
        let mut repo_b = Repository::new(owner.id, "bankai", "Bankai");
        repo_b.visibility = Visibility::Private;

        let issue_a = Issue::new(repo_a.id, owner.id, 1, "Bug #1".into(), None);
        let label_b = IssueLabel::new(repo_b.id, "secret-label".into(), "#ff0000".into(), None);

        let issue_repo = Arc::new(MemIssueRepo::default());
        issue_repo.save(&issue_a).await.unwrap();
        issue_repo.save_label(&label_b).await.unwrap();

        let repo_repo = Arc::new(MemRepoRepo {
            repos: HashMap::from([(repo_a.id, repo_a.clone()), (repo_b.id, repo_b.clone())]),
            roles: HashMap::from([((viewer.id, repo_a.id), "viewer".to_string())]),
        });
        let actor_repo = Arc::new(MemActorRepo(vec![
            owner.clone(),
            owner_bot.clone(),
            viewer.clone(),
            stranger.clone(),
        ]));

        let labels_uc = ManageLabelsUseCase::new(issue_repo.clone(), repo_repo.clone(), actor_repo.clone());
        let close_uc = CloseIssueUseCase::new(issue_repo.clone(), repo_repo.clone(), actor_repo.clone(), None);
        let update_uc = UpdateIssueUseCase::new(issue_repo.clone(), repo_repo.clone(), actor_repo.clone());

        // 1. Viewer et tiers refusés (403) sur create_label / update / close
        for forbidden_actor in [&viewer.id, &stranger.id] {
            assert!(matches!(
                labels_uc.create_label(forbidden_actor, &repo_a.id, "bug".into(), "#f00".into(), None).await,
                Err(DomainError::Forbidden(_))
            ));
            assert!(matches!(
                close_uc.close(forbidden_actor, &repo_a.id, 1).await,
                Err(DomainError::Forbidden(_))
            ));
            assert!(matches!(
                update_uc.execute(UpdateIssueCommand {
                    actor_id: *forbidden_actor,
                    repository_id: repo_a.id,
                    issue_number: 1,
                    title: Some("Hijack".into()),
                    body: None,
                }).await,
                Err(DomainError::Forbidden(_))
            ));
        }

        // 2. Service Account hérité de l'owner autorisé en écriture (plafonné contributor)
        let label_a = labels_uc
            .create_label(&owner_bot.id, &repo_a.id, "bot-label".into(), "#0f0".into(), None)
            .await
            .expect("service account of owner can create labels");
        labels_uc
            .add_label(&owner_bot.id, &repo_a.id, 1, &label_a.id)
            .await
            .expect("service account of owner can assign label");

        // 3. Anti-IDOR cross-repo : impossible d'assigner, retirer ou supprimer label_b depuis repo_a
        assert!(matches!(
            labels_uc.add_label(&owner.id, &repo_a.id, 1, &label_b.id).await,
            Err(DomainError::NotFound { entity_type: "IssueLabel", .. })
        ));
        assert!(matches!(
            labels_uc.remove_label(&owner.id, &repo_a.id, 1, &label_b.id).await,
            Err(DomainError::NotFound { entity_type: "IssueLabel", .. })
        ));
        assert!(matches!(
            labels_uc.delete_label(&owner.id, &repo_a.id, &label_b.id).await,
            Err(DomainError::NotFound { entity_type: "IssueLabel", .. })
        ));
        // label_b existe toujours dans repo_b
        assert!(issue_repo.label_belongs_to_repo(&repo_b.id, &label_b.id).await.unwrap());

        // 4. Validation atomique label_ids avant création d'issue : rejette si le 2e label est hors dépôt
        assert!(matches!(
            validate_issue_labels(issue_repo.as_ref(), &repo_a.id, &[label_a.id, label_b.id]).await,
            Err(DomainError::NotFound { entity_type: "IssueLabel", id }) if id == label_b.id
        ));
        assert!(validate_issue_labels(issue_repo.as_ref(), &repo_a.id, &[label_a.id]).await.is_ok());

        // 5. Retrait + suppression légitimes sur repo_a + close/reopen par owner
        labels_uc.remove_label(&owner.id, &repo_a.id, 1, &label_a.id).await.unwrap();
        assert!(labels_uc.delete_label(&owner.id, &repo_a.id, &label_a.id).await.unwrap());
        close_uc.close(&owner_bot.id, &repo_a.id, 1).await.unwrap();
        close_uc.reopen(&owner.id, &repo_a.id, 1).await.unwrap();
    }
}
