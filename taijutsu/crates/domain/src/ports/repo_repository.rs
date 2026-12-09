//! Port: RepoRepository — Contrat de persistence des dépôts.
//!
//! Ce trait définit le contrat pour sauvegarder et retrouver des dépôts
//! de code versionné dans la Forge Sociale multi-tenant.

use async_trait::async_trait;
use uuid::Uuid;

use crate::entities::repository::Repository;
use crate::errors::DomainError;

/// Contrat de persistence pour les dépôts de la Forge Sociale.
///
/// Implémenté par `PostgresRepoRepository` dans la couche infrastructure.
#[async_trait]
pub trait RepoRepository: Send + Sync {
    /// Persiste un nouveau dépôt.
    async fn save(&self, repo: &Repository) -> Result<(), DomainError>;

    /// Retrouve un dépôt par son identifiant.
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<Repository>, DomainError>;

    /// Retrouve un dépôt par son propriétaire et son nom slug.
    /// Contrainte UNIQUE (owner_id, name) en base.
    async fn find_by_owner_and_name(
        &self,
        owner_id: &Uuid,
        name: &str,
    ) -> Result<Option<Repository>, DomainError>;

    /// Liste tous les dépôts d'un propriétaire.
    async fn list_by_owner(&self, owner_id: &Uuid) -> Result<Vec<Repository>, DomainError>;

    /// Liste les dépôts publics (exploration / landing page).
    async fn list_public(&self, limit: usize) -> Result<Vec<Repository>, DomainError>;

    /// Ajoute un collaborateur au dépôt avec un rôle donné.
    /// Idempotent : `ON CONFLICT DO NOTHING` côté PostgreSQL.
    async fn add_collaborator(
        &self,
        actor_id: &Uuid,
        repo_id: &Uuid,
        role: &str,
    ) -> Result<(), DomainError>;

    /// Vérifie si un acteur est collaborateur d'un dépôt (Phase 19A — RBAC).
    async fn is_collaborator(
        &self,
        actor_id: &Uuid,
        repo_id: &Uuid,
    ) -> Result<bool, DomainError>;

    /// Retourne le rôle d'un acteur dans un dépôt (Phase 19A — RBAC).
    /// Retourne None si l'acteur n'est pas collaborateur.
    async fn get_role(
        &self,
        actor_id: &Uuid,
        repo_id: &Uuid,
    ) -> Result<Option<String>, DomainError>;

    /// Met à jour le timestamp `mirror_synced_at` à NOW() (Phase 19B — GitHub Import).
    async fn update_mirror_synced_at(&self, repo_id: &Uuid) -> Result<(), DomainError>;

    // ── Phase 24 — Soft Delete (Corbeille) ───────────────────────────

    /// Marque un dépôt comme supprimé (soft delete → corbeille).
    /// Retourne `true` si le dépôt existait et a été marqué.
    async fn soft_delete(&self, repo_id: &Uuid) -> Result<bool, DomainError>;

    /// Restaure un dépôt depuis la corbeille (annule le soft delete).
    /// Retourne `true` si le dépôt existait et a été restauré.
    async fn restore(&self, repo_id: &Uuid) -> Result<bool, DomainError>;

    /// Supprime définitivement un dépôt et ses données (CASCADE).
    /// Utilisé par la purge automatique après le délai de rétention.
    async fn hard_delete(&self, repo_id: &Uuid) -> Result<bool, DomainError>;

    /// Liste les dépôts en corbeille d'un propriétaire.
    async fn list_deleted_by_owner(&self, owner_id: &Uuid) -> Result<Vec<Repository>, DomainError>;

    /// Liste les dépôts à purger (deleted_at plus ancien que le seuil donné).
    async fn list_expired_trash(&self, retention_secs: i64) -> Result<Vec<Repository>, DomainError>;

    // ── Phase 37B — Fork Local (Le Dédoublement) ────────────────

    /// Compte le nombre de forks d'un dépôt donné.
    async fn count_forks(&self, repo_id: &Uuid) -> Result<u64, DomainError>;

    /// Vérifie si un owner possède déjà un fork du dépôt source.
    /// Retourne le fork existant si trouvé.
    async fn find_fork_by_owner(
        &self,
        owner_id: &Uuid,
        source_repo_id: &Uuid,
    ) -> Result<Option<Repository>, DomainError>;

    // ── Phase 42-pre-Fix — Confidentialité IA ───────────────────

    /// Active/désactive l'envoi du code à un LLM externe pour ce dépôt.
    /// Retourne `true` si le dépôt existe. Défaut : non supporté (mocks).
    async fn update_llm_policy(&self, _repo_id: &Uuid, _allow: bool) -> Result<bool, DomainError> {
        Err(DomainError::Internal("update_llm_policy non implémenté".into()))
    }

    /// Phase 42-pre V2 — Remplace les surcharges de routage LLM du dépôt (`llm_routes` JSONB).
    /// Retourne `true` si le dépôt existe. Défaut : non supporté (mocks).
    async fn update_llm_routes(
        &self,
        _repo_id: &Uuid,
        _routes: &crate::entities::llm_routing::RepoLlmRoutes,
    ) -> Result<bool, DomainError> {
        Err(DomainError::Internal("update_llm_routes non implémenté".into()))
    }

    // ── Phase 43-D — Merge Guards 🛡️ ──

    /// Met à jour les protections du merge du dépôt.
    /// Retourne `true` si le dépôt existe. Défaut : non supporté (mocks).
    async fn update_merge_guards(
        &self,
        _repo_id: &Uuid,
        _rules: crate::entities::merge_guard::MergeGuardRules,
    ) -> Result<bool, DomainError> {
        Err(DomainError::Internal("update_merge_guards non implémenté".into()))
    }

    // ── Phase D2 — Protection de branche au push 🔒 ──

    /// Met à jour les branches protégées du dépôt.
    /// Retourne `true` si le dépôt existe. Défaut : non supporté (mocks).
    async fn update_branch_protection(
        &self,
        _repo_id: &Uuid,
        _rules: &crate::entities::branch_protection::BranchProtectionRules,
    ) -> Result<bool, DomainError> {
        Err(DomainError::Internal("update_branch_protection non implémenté".into()))
    }

    // ── Phase 42-pre V2 — Visibilité du dépôt (public ↔ private) 👁️ ──

    /// Met à jour la visibilité d'un dépôt (`public` ↔ `private`).
    /// Retourne `true` si le dépôt existe. Défaut : non supporté (mocks).
    async fn update_visibility(
        &self,
        _repo_id: &Uuid,
        _visibility: crate::entities::repository::Visibility,
    ) -> Result<bool, DomainError> {
        Err(DomainError::Internal("update_visibility non implémenté".into()))
    }
}
