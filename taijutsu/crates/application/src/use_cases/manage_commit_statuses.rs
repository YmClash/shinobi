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

use std::sync::Arc;

use tracing::info;
use uuid::Uuid;

use domain::entities::commit_status::{CombinedStatus, CommitStatus, CommitStatusState};
use domain::entities::merge_guard::{is_reserved_context, RESERVED_STATUS_PREFIX};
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
        // ── 1-3. Valider state / context / commit_id ──
        let status_state = Self::validate(commit_id, state, context)?;

        // ── 4. Résoudre le dépôt via owner/name ──
        let owner_actor = self
            .actor_repo
            .find_by_handle(owner)
            .await?
            .ok_or_else(|| DomainError::NotFound {
                entity_type: "Actor",
                id: Uuid::nil(),
            })?;

        let repo = self
            .repo_repo
            .find_by_owner_and_name(&owner_actor.id, repo_name)
            .await?
            .ok_or_else(|| DomainError::NotFound {
                entity_type: "Repository",
                id: Uuid::nil(),
            })?;

        // ── 4b. Phase 43-D — RBAC + espace réservé `jutsu/*` ──
        let role = self.repo_repo.get_role(&actor_id, &repo.id).await?;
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

    /// Liste tous les statuts d'un commit.
    pub async fn list_statuses(
        &self,
        owner: &str,
        repo_name: &str,
        commit_id: &str,
    ) -> Result<Vec<CommitStatus>, DomainError> {
        let repo = self.resolve_repo(owner, repo_name).await?;
        self.commit_status_repo.list_by_commit(&repo.id, commit_id).await
    }

    /// Calcule le statut combiné d'un commit.
    ///
    /// Logique GitHub-style :
    /// - `Success` si **tous** les statuts sont `Success`
    /// - `Pending` si ≥1 est `Pending` (et aucun `Failure`/`Error`)
    /// - `Failure` sinon
    pub async fn combined_status(
        &self,
        owner: &str,
        repo_name: &str,
        commit_id: &str,
    ) -> Result<CombinedStatus, DomainError> {
        let repo = self.resolve_repo(owner, repo_name).await?;
        let statuses = self.commit_status_repo.list_by_commit(&repo.id, commit_id).await?;
        Ok(CombinedStatus::from_statuses(statuses))
    }

    // ── Helper privé ─────────────────────────────────────────────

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
}
