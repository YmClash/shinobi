//! Port: MrRepository — Contrat de persistence des Merge Requests.
//!
//! Ce trait abstrait le stockage des MR, reviews et événements.
//! L'adaptateur concret dans infrastructure/ implémente la persistence PostgreSQL.
//!
//! ## Anti Race-Condition
//! `next_number()` utilise un compteur atomique (table `repo_counters`)
//! au lieu de `MAX(number) + 1` pour garantir l'unicité sous concurrence.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::entities::merge_request::{
    MergeRequest, MrEvent, MrReview, MrStatus,
};
use crate::errors::DomainError;

/// Contrat de persistence pour les Merge Requests.
#[async_trait]
pub trait MrRepository: Send + Sync {
    // ── MergeRequest CRUD ───────────────────────────────────────────────

    /// Persiste une nouvelle MR.
    async fn save(&self, mr: &MergeRequest) -> Result<(), DomainError>;

    /// Retrouve une MR par son ID.
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<MergeRequest>, DomainError>;

    /// Retrouve une MR par son numéro dans un repo.
    async fn find_by_repo_and_number(
        &self,
        repo_id: &Uuid,
        number: i32,
    ) -> Result<Option<MergeRequest>, DomainError>;

    /// Liste les MR d'un repo avec filtre optionnel par status.
    async fn list_by_repo(
        &self,
        repo_id: &Uuid,
        status: Option<MrStatus>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<MergeRequest>, DomainError>;

    /// Met à jour le status d'une MR (transition d'état).
    async fn update_status(
        &self,
        id: &Uuid,
        status: MrStatus,
        merged_by: Option<Uuid>,
        merged_at: Option<DateTime<Utc>>,
        closed_at: Option<DateTime<Utc>>,
    ) -> Result<bool, DomainError>;

    /// Obtient le prochain numéro de MR pour un repo (atomique, anti race-condition).
    ///
    /// Utilise un UPSERT atomique sur `repo_counters` :
    /// ```sql
    /// INSERT INTO repo_counters (repository_id, next_mr_number)
    /// VALUES ($1, 2)
    /// ON CONFLICT (repository_id)
    /// DO UPDATE SET next_mr_number = repo_counters.next_mr_number + 1
    /// RETURNING next_mr_number - 1
    /// ```
    async fn next_number(&self, repo_id: &Uuid) -> Result<i32, DomainError>;

    /// Vérifie qu'aucune MR ouverte n'existe pour la même paire de branches.
    async fn find_open_by_branches(
        &self,
        repo_id: &Uuid,
        source: &str,
        target: &str,
    ) -> Result<Option<MergeRequest>, DomainError>;

    /// Compte les MR d'un repo avec filtre optionnel par status.
    async fn count_by_repo(
        &self,
        repo_id: &Uuid,
        status: Option<MrStatus>,
    ) -> Result<i64, DomainError>;

    /// Phase 43 — MR **ouvertes** dont la branche source `source_branch` vit
    /// dans `repo_id` (intra-repo, ou cross-repo depuis ce fork).
    ///
    /// Utilisé par le Swarm pour juger une MR après un push.
    async fn list_open_by_source(
        &self,
        repo_id: &Uuid,
        source_branch: &str,
    ) -> Result<Vec<MergeRequest>, DomainError>;

    /// Phase D6 — MR cross-repo **ouvertes** ciblant `target_repo_id`
    /// (`repository_id = target_repo_id AND source_repository_id IS NOT NULL`).
    ///
    /// Utilisé par le Swarm en `after_stages` quand un pipeline réussit sur le
    /// dépôt cible pour un commit dont la branche source vit dans un fork.
    async fn list_open_cross_repo_by_target(
        &self,
        target_repo_id: &Uuid,
    ) -> Result<Vec<MergeRequest>, DomainError>;

    /// Session 8 Ch3 — MR intra-repo **ouvertes** issues de Kage Bunshin
    /// (`source_branch LIKE 'kage-bunshin/%'`, `source_repository_id IS NULL`)
    /// ciblant `target_branch` dans `repo_id`.
    ///
    /// Utilisé pour auto-fermer les MR auto-heal obsolètes lors d'un nouveau heal
    /// ou d'une mise à jour/suppression de la branche cible.
    async fn list_open_shadow_mrs_by_target(
        &self,
        repo_id: &Uuid,
        target_branch: &str,
    ) -> Result<Vec<MergeRequest>, DomainError>;

    // ── Reviews ─────────────────────────────────────────────────────────

    /// Persiste une review.
    async fn save_review(&self, review: &MrReview) -> Result<(), DomainError>;

    /// Liste les reviews d'une MR.
    async fn list_reviews(&self, mr_id: &Uuid) -> Result<Vec<MrReview>, DomainError>;

    /// Phase 43 — Supprime les reviews produites par un run du Swarm
    /// (relance manuelle sur le même commit). Retourne le nombre supprimé.
    async fn delete_reviews_by_swarm_run(&self, run_id: &Uuid) -> Result<u64, DomainError>;

    // ── Events (Timeline) ───────────────────────────────────────────────

    /// Persiste un événement de timeline.
    async fn save_event(&self, event: &MrEvent) -> Result<(), DomainError>;

    /// Liste les événements d'une MR (ordre chronologique).
    async fn list_events(&self, mr_id: &Uuid) -> Result<Vec<MrEvent>, DomainError>;
}
