//! Entités Pipeline & PipelineStage — Phase 40 (Jutsu Runner Natif) 🥷⚡
//!
//! Représentent un pipeline CI/CD natif et ses étapes d'exécution.
//!
//! ## Sémantique
//! - Un **Pipeline** est une exécution complète d'un `jutsu.yml` pour un commit donné.
//! - Chaque pipeline contient N **PipelineStages** (les étapes, exécutées séquentiellement en V1).
//! - Le `trigger_event` indique ce qui a déclenché le pipeline (push, mr_created, tag, manual,
//!   kage_bunshin — Phase D1).
//! - Le `status` du pipeline est calculé dynamiquement à partir des statuts des stages.
//!
//! ## Workflow
//! ```text
//! Pipeline: queued → running → success/failure/error/cancelled
//! Stage:    pending → running → success/failure/error/skipped
//! ```

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

// ── PipelineStatus ──────────────────────────────────────────────────

/// Statut global d'un pipeline CI/CD.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PipelineStatus {
    /// En attente d'exécution (dans la file Kafka).
    Queued,
    /// En cours d'exécution (au moins un stage a démarré).
    Running,
    /// Tous les stages ont réussi ✅.
    Success,
    /// Au moins un stage a échoué ❌.
    Failure,
    /// Erreur infrastructure (Docker crash, timeout, etc.) ⚠️.
    Error,
    /// Annulé manuellement.
    Cancelled,
}

impl PipelineStatus {
    /// Convertit depuis la valeur SQL VARCHAR.
    pub fn from_sql(s: &str) -> Option<Self> {
        match s {
            "queued" => Some(Self::Queued),
            "running" => Some(Self::Running),
            "success" => Some(Self::Success),
            "failure" => Some(Self::Failure),
            "error" => Some(Self::Error),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    /// Convertit vers la valeur SQL VARCHAR.
    pub fn as_sql_str(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Error => "error",
            Self::Cancelled => "cancelled",
        }
    }
}

impl std::fmt::Display for PipelineStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_sql_str())
    }
}

// ── PipelineStageStatus ─────────────────────────────────────────────

/// Statut d'une étape individuelle d'un pipeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PipelineStageStatus {
    /// En attente (dépendances pas encore satisfaites ou pas encore lancé).
    Pending,
    /// En cours d'exécution dans le container Docker.
    Running,
    /// Le container s'est terminé avec exit code 0 ✅.
    Success,
    /// Le container s'est terminé avec exit code ≠ 0 ❌.
    Failure,
    /// Erreur infrastructure (image introuvable, Docker crash, timeout) ⚠️.
    Error,
    /// Ignoré car une dépendance a échoué.
    Skipped,

    // ── Phase 41 — Kage Bunshin (影分身) ──────────────────────────
    /// Kage Bunshin en cours : Sensei analyse les logs + shadow re-run 🥷.
    /// Vegapunk Tweak #4 : statut visible dans l'UI (shuriken animé).
    Healing,
    /// Stage réparé par Kage Bunshin — MR auto créée 🥷✅.
    Healed,
}

impl PipelineStageStatus {
    /// Convertit depuis la valeur SQL VARCHAR.
    pub fn from_sql(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(Self::Pending),
            "running" => Some(Self::Running),
            "success" => Some(Self::Success),
            "failure" => Some(Self::Failure),
            "error" => Some(Self::Error),
            "skipped" => Some(Self::Skipped),
            "healing" => Some(Self::Healing),
            "healed" => Some(Self::Healed),
            _ => None,
        }
    }

    /// Convertit vers la valeur SQL VARCHAR.
    pub fn as_sql_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Error => "error",
            Self::Skipped => "skipped",
            Self::Healing => "healing",
            Self::Healed => "healed",
        }
    }

    /// Phase 42-pre-Fix — `true` si le stage a atteint un état final.
    ///
    /// États non-terminaux : `pending`, `running`, `healing`.
    pub fn is_terminal(&self) -> bool {
        !matches!(self, Self::Pending | Self::Running | Self::Healing)
    }
}

impl std::fmt::Display for PipelineStageStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_sql_str())
    }
}

// ── TriggerEvent ────────────────────────────────────────────────────

/// Événement déclencheur d'un pipeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TriggerEvent {
    /// Déclenché par un git push.
    Push,
    /// Déclenché par la création d'une Merge Request.
    MrCreated,
    /// Déclenché par la création d'un tag.
    Tag,
    /// Déclenché manuellement (API REST ou CLI).
    Manual,
    /// Phase D1 — Déclenché par Kage Bunshin sur le commit de tête de la
    /// branche shadow (`kage-bunshin/*`) après création de la MR auto-fix.
    /// Ne peut **jamais** relancer un auto-heal (anti-boucle).
    #[serde(rename = "kage_bunshin")]
    KageBunshin,
}

impl TriggerEvent {
    /// Convertit depuis la valeur SQL VARCHAR.
    pub fn from_sql(s: &str) -> Option<Self> {
        match s {
            "push" => Some(Self::Push),
            "mr_created" => Some(Self::MrCreated),
            "tag" => Some(Self::Tag),
            "manual" => Some(Self::Manual),
            "kage_bunshin" => Some(Self::KageBunshin),
            _ => None,
        }
    }

    /// Convertit vers la valeur SQL VARCHAR.
    pub fn as_sql_str(&self) -> &'static str {
        match self {
            Self::Push => "push",
            Self::MrCreated => "mr_created",
            Self::Tag => "tag",
            Self::Manual => "manual",
            Self::KageBunshin => "kage_bunshin",
        }
    }

    /// Phase D1 — `true` si le filtre `on:` du `jutsu.yml` est ignoré.
    ///
    /// Un déclenchement manuel ou Kage Bunshin est une demande explicite :
    /// le `jutsu.yml` déclare souvent `on: [push]` seulement.
    pub fn bypasses_on_filter(&self) -> bool {
        matches!(self, Self::Manual | Self::KageBunshin)
    }
}

impl std::fmt::Display for TriggerEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_sql_str())
    }
}

// ── Pipeline ────────────────────────────────────────────────────────

/// Pipeline CI/CD natif — une exécution complète du `jutsu.yml`.
///
/// Chaque push/MR/tag peut déclencher un pipeline qui orchestre
/// l'exécution séquentielle des stages dans des containers Docker.
#[derive(Debug, Clone)]
pub struct Pipeline {
    /// Identifiant unique.
    pub id: Uuid,
    /// Dépôt associé.
    pub repository_id: Uuid,
    /// SHA du commit Git à builder.
    pub commit_id: String,
    /// Événement déclencheur.
    pub trigger_event: TriggerEvent,
    /// Statut global du pipeline.
    pub status: PipelineStatus,
    /// Nom du pipeline (depuis `jutsu.yml` → `name:`).
    pub pipeline_name: Option<String>,
    /// Début d'exécution.
    pub started_at: Option<DateTime<Utc>>,
    /// Fin d'exécution.
    pub finished_at: Option<DateTime<Utc>>,
    /// Durée totale en millisecondes.
    pub duration_ms: Option<i32>,
    /// Acteur ayant déclenché le pipeline (humain ou service account).
    pub creator_id: Option<Uuid>,
    /// Phase D1 — Branche (ou ref) ayant déclenché le pipeline, si connue
    /// (ex. `main`, `kage-bunshin/build/4d26b098`). `None` pour les
    /// pipelines antérieurs à la Phase D1.
    pub ref_name: Option<String>,
    /// Date de création en base.
    pub created_at: DateTime<Utc>,
    /// Date de dernière mise à jour.
    pub updated_at: DateTime<Utc>,
}

impl Pipeline {
    /// Construit un nouveau pipeline en status `queued`.
    pub fn new(
        repository_id: Uuid,
        commit_id: String,
        trigger_event: TriggerEvent,
        pipeline_name: Option<String>,
        creator_id: Option<Uuid>,
    ) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            repository_id,
            commit_id,
            trigger_event,
            status: PipelineStatus::Queued,
            pipeline_name,
            started_at: None,
            finished_at: None,
            duration_ms: None,
            creator_id,
            ref_name: None,
            created_at: now,
            updated_at: now,
        }
    }

    /// Phase D1 — Renseigne la branche déclenchante (normalisée, sans `refs/heads/`).
    pub fn with_ref_name(mut self, ref_name: Option<&str>) -> Self {
        self.ref_name = ref_name
            .map(normalize_branch)
            .filter(|r| !r.is_empty())
            .map(str::to_string);
        self
    }

    /// Phase D1 — `true` si un échec de ce pipeline peut déclencher Kage Bunshin.
    pub fn auto_heal_allowed(&self) -> bool {
        auto_heal_allowed(&self.trigger_event, self.ref_name.as_deref())
    }
}

// ── Phase D1 — Anti-boucle Kage Bunshin ─────────────────────────────

/// Préfixe des branches shadow créées par Kage Bunshin.
pub const SHADOW_BRANCH_PREFIX: &str = "kage-bunshin/";

/// Retire le préfixe `refs/heads/` d'une ref Git.
pub fn normalize_branch(ref_name: &str) -> &str {
    let r = ref_name.trim();
    r.strip_prefix("refs/heads/").unwrap_or(r)
}

/// `true` si la branche est une branche shadow Kage Bunshin.
pub fn is_shadow_branch(ref_name: &str) -> bool {
    normalize_branch(ref_name).starts_with(SHADOW_BRANCH_PREFIX)
}

/// Phase D1 — Double sécurité anti-boucle : un pipeline ne peut déclencher
/// un auto-heal que s'il **n'est pas** issu de Kage Bunshin (garde 1, origine
/// explicite) **et** ne tourne pas sur une branche `kage-bunshin/*` (garde 2,
/// couvre aussi un push humain sur une branche shadow).
pub fn auto_heal_allowed(trigger: &TriggerEvent, ref_name: Option<&str>) -> bool {
    *trigger != TriggerEvent::KageBunshin && !ref_name.is_some_and(is_shadow_branch)
}

// ── PipelineStage ───────────────────────────────────────────────────

/// Étape individuelle d'un pipeline CI/CD.
///
/// Chaque stage s'exécute dans un container Docker isolé.
/// Les logs stdout/stderr sont accumulés dans le champ `logs`.
#[derive(Debug, Clone)]
pub struct PipelineStage {
    /// Identifiant unique.
    pub id: Uuid,
    /// Pipeline parent.
    pub pipeline_id: Uuid,
    /// Nom du stage (ex: "Suiton_Build", "Katon_Test").
    pub name: String,
    /// Image Docker OCI (ex: "rust:1.80-slim").
    pub image: String,
    /// Statut du stage.
    pub status: PipelineStageStatus,
    /// Ordre d'exécution (0-based).
    pub sort_order: i16,
    /// Début d'exécution.
    pub started_at: Option<DateTime<Utc>>,
    /// Fin d'exécution.
    pub finished_at: Option<DateTime<Utc>>,
    /// Durée en millisecondes.
    pub duration_ms: Option<i32>,
    /// Logs stdout/stderr du container.
    pub logs: Option<String>,
    /// Code de sortie du container (0 = succès).
    pub exit_code: Option<i16>,
    /// Date de création en base.
    pub created_at: DateTime<Utc>,
    /// Date de dernière mise à jour.
    pub updated_at: DateTime<Utc>,
}

impl PipelineStage {
    /// Construit un nouveau stage en status `pending`.
    pub fn new(pipeline_id: Uuid, name: String, image: String, sort_order: i16) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            pipeline_id,
            name,
            image,
            status: PipelineStageStatus::Pending,
            sort_order,
            started_at: None,
            finished_at: None,
            duration_ms: None,
            logs: None,
            exit_code: None,
            created_at: now,
            updated_at: now,
        }
    }
}

// ── Phase 42-pre-Fix — Statut final calculé à partir des stages ───────

/// Calcule le statut final d'un pipeline à partir de ses stages.
///
/// Retourne `None` tant qu'un stage n'est pas terminal (pending/running/healing).
///
/// ## Règles (Kage Bunshin V2 — Fail-Fast)
/// - au moins un stage `error` → `Error`
/// - au moins un stage `failure` **ou `healed`** → `Failure`
///   (un stage `healed` signifie que le correctif vit dans une MR du Sensei :
///   le commit testé reste cassé. Le merge de la MR créera un nouveau commit
///   et donc un nouveau pipeline propre.)
/// - sinon (success/skipped) → `Success`
pub fn compute_pipeline_status(stages: &[PipelineStage]) -> Option<PipelineStatus> {
    if stages.iter().any(|s| !s.status.is_terminal()) {
        return None;
    }
    if stages
        .iter()
        .any(|s| s.status == PipelineStageStatus::Error)
    {
        return Some(PipelineStatus::Error);
    }
    if stages.iter().any(|s| {
        matches!(
            s.status,
            PipelineStageStatus::Failure | PipelineStageStatus::Healed
        )
    }) {
        return Some(PipelineStatus::Failure);
    }
    Some(PipelineStatus::Success)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stage(status: PipelineStageStatus) -> PipelineStage {
        let mut s = PipelineStage::new(Uuid::new_v4(), "s".into(), "img".into(), 0);
        s.status = status;
        s
    }

    #[test]
    fn healing_stage_is_not_terminal() {
        assert!(!PipelineStageStatus::Healing.is_terminal());
        assert!(PipelineStageStatus::Healed.is_terminal());
        assert!(PipelineStageStatus::Skipped.is_terminal());
    }

    #[test]
    fn pending_heal_returns_none() {
        let stages = vec![
            stage(PipelineStageStatus::Healing),
            stage(PipelineStageStatus::Skipped),
        ];
        assert_eq!(compute_pipeline_status(&stages), None);
    }

    #[test]
    fn healed_pipeline_is_failure_fail_fast() {
        let stages = vec![
            stage(PipelineStageStatus::Healed),
            stage(PipelineStageStatus::Skipped),
        ];
        assert_eq!(
            compute_pipeline_status(&stages),
            Some(PipelineStatus::Failure)
        );
    }

    #[test]
    fn error_wins_over_failure() {
        let stages = vec![
            stage(PipelineStageStatus::Failure),
            stage(PipelineStageStatus::Error),
        ];
        assert_eq!(
            compute_pipeline_status(&stages),
            Some(PipelineStatus::Error)
        );
    }

    #[test]
    fn all_success_is_success() {
        let stages = vec![
            stage(PipelineStageStatus::Success),
            stage(PipelineStageStatus::Success),
        ];
        assert_eq!(
            compute_pipeline_status(&stages),
            Some(PipelineStatus::Success)
        );
    }

    // ── Phase D1 — anti-boucle Kage Bunshin ──────────────────────────

    #[test]
    fn trigger_kage_bunshin_roundtrip_and_serde() {
        assert_eq!(
            TriggerEvent::from_sql("kage_bunshin"),
            Some(TriggerEvent::KageBunshin)
        );
        assert_eq!(TriggerEvent::KageBunshin.as_sql_str(), "kage_bunshin");
        assert_eq!(
            serde_json::to_string(&TriggerEvent::KageBunshin).unwrap(),
            "\"kage_bunshin\""
        );
        assert!(TriggerEvent::KageBunshin.bypasses_on_filter());
        assert!(TriggerEvent::Manual.bypasses_on_filter());
        assert!(!TriggerEvent::Push.bypasses_on_filter());
    }

    #[test]
    fn auto_heal_allowed_on_regular_push() {
        assert!(auto_heal_allowed(&TriggerEvent::Push, Some("main")));
        assert!(auto_heal_allowed(&TriggerEvent::Push, None));
        assert!(auto_heal_allowed(
            &TriggerEvent::Manual,
            Some("refs/heads/feature/x")
        ));
    }

    #[test]
    fn auto_heal_refused_for_kage_bunshin_trigger_guard_1() {
        // Même sans ref connue, l'origine explicite suffit.
        assert!(!auto_heal_allowed(&TriggerEvent::KageBunshin, None));
        assert!(!auto_heal_allowed(&TriggerEvent::KageBunshin, Some("main")));
    }

    #[test]
    fn auto_heal_refused_on_shadow_branch_guard_2() {
        // Push humain sur une branche shadow : pas d'auto-heal non plus.
        assert!(!auto_heal_allowed(
            &TriggerEvent::Push,
            Some("kage-bunshin/build/4d26b098")
        ));
        assert!(!auto_heal_allowed(
            &TriggerEvent::Push,
            Some("refs/heads/kage-bunshin/x")
        ));
        assert!(auto_heal_allowed(
            &TriggerEvent::Push,
            Some("feature/kage-bunshin-docs")
        ));
    }

    #[test]
    fn with_ref_name_normalizes() {
        let p = Pipeline::new(Uuid::new_v4(), "abc".into(), TriggerEvent::Push, None, None)
            .with_ref_name(Some("refs/heads/kage-bunshin/a/b"));
        assert_eq!(p.ref_name.as_deref(), Some("kage-bunshin/a/b"));
        assert!(!p.auto_heal_allowed());
        let p = p.with_ref_name(Some("  "));
        assert_eq!(p.ref_name, None);
    }
}
