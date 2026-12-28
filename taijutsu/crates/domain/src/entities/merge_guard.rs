//! Entité MergeGuard — Phase 43-D (Merge Guards) 🛡️
//!
//! Protection du merge configurable par dépôt (owner-only) :
//! - **Protection CI** (`ci_mode`, Phase D1 — remplace `require_ci_green`) :
//!   tous les contextes hors `jutsu/swarm` doivent être `success` (un `pending`
//!   ou un échec bloque). Mode `green_if_present` : un statut absent passe ;
//!   mode `green_required` : un statut absent **bloque**.
//! - **Veto du Swarm bloquant** (`swarm_veto_blocks`) : `jutsu/swarm = failure`
//!   bloque ; `pending` bloque (le Tribunal délibère) ; `error` ne bloque pas
//!   (panne LLM ≠ veto intellectuel).
//!
//! Un statut **absent** ne bloque pas, sauf en mode CI `green_required`.
//!
//! ## Chaîne de confiance (cross-repo)
//! - L'espace de contextes `jutsu/*` est **réservé** aux rapporteurs internes
//!   (Jutsu Runner, Swarm, Kage Bunshin) : l'API publique le refuse.
//! - Côté fork, seuls les contextes `jutsu/*` (hors `jutsu/swarm`) sont crus.
//! - `jutsu/swarm` n'est lu que depuis le dépôt **cible**.
//! - En cas de conflit de contexte, le dépôt **cible** gagne toujours.
//!
//! Fonctions **pures** : aucune I/O, entièrement testées.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::entities::commit_status::{CommitStatus, CommitStatusState};
use crate::entities::swarm::SWARM_STATUS_CONTEXT;

/// Préfixe des contextes réservés aux rapporteurs internes de Shinobi.
pub const RESERVED_STATUS_PREFIX: &str = "jutsu/";

/// Le contexte appartient-il à l'espace réservé `jutsu/*` ?
pub fn is_reserved_context(context: &str) -> bool {
    context.starts_with(RESERVED_STATUS_PREFIX)
}

// ── Règles ────────────────────────────────────────────────────────────

/// Phase D1 — Mode de la protection CI (remplace le booléen `require_ci_green`).
///
/// Un enum métier évite l'état incohérent « CI obligatoire mais pas verte ».
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CiGuardMode {
    /// Aucune protection CI.
    #[default]
    Off,
    /// La CI publiée doit être verte ; un statut **absent** ne bloque pas
    /// (= ancien `require_ci_green = true`).
    GreenIfPresent,
    /// La CI doit être publiée **et** verte : un statut absent bloque
    /// (protège les MR auto-fix Kage Bunshin et les dépôts à CI externe).
    GreenRequired,
}

impl CiGuardMode {
    /// Valeur SQL (`repositories.ci_guard_mode`).
    pub fn as_sql_str(&self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::GreenIfPresent => "green_if_present",
            Self::GreenRequired => "green_required",
        }
    }

    /// Lecture SQL (valeur inconnue → `None`).
    pub fn from_sql(s: &str) -> Option<Self> {
        match s {
            "off" => Some(Self::Off),
            "green_if_present" => Some(Self::GreenIfPresent),
            "green_required" => Some(Self::GreenRequired),
            _ => None,
        }
    }

    /// La protection CI est-elle active ?
    pub fn is_active(&self) -> bool {
        *self != Self::Off
    }

    /// Correspondance avec l'ancien booléen `require_ci_green` (API dépréciée).
    pub fn from_legacy(require_ci_green: bool) -> Self {
        if require_ci_green { Self::GreenIfPresent } else { Self::Off }
    }
}

/// Règles de protection du merge d'un dépôt (colonnes `repositories`).
///
/// Phase D1 — sérialisation rétro-compatible : expose `ci_mode` **et** le
/// champ déprécié `require_ci_green` (= `ci_mode != off`) ; accepte l'un ou
/// l'autre en entrée (`ci_mode` prioritaire).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "MergeGuardRulesWire", into = "MergeGuardRulesWire")]
pub struct MergeGuardRules {
    /// Mode de la protection CI (tous les contextes hors `jutsu/swarm`).
    pub ci_mode: CiGuardMode,
    /// Le veto du Tribunal (`jutsu/swarm = failure`) bloque le merge.
    pub swarm_veto_blocks: bool,
}

/// Format d'échange JSON de [`MergeGuardRules`] (compatibilité Phase 43-D).
#[derive(Serialize, Deserialize)]
struct MergeGuardRulesWire {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ci_mode: Option<CiGuardMode>,
    /// Déprécié (Phase 43-D) — conservé pour les anciens clients.
    #[serde(default)]
    require_ci_green: bool,
    #[serde(default)]
    swarm_veto_blocks: bool,
}

impl From<MergeGuardRulesWire> for MergeGuardRules {
    fn from(w: MergeGuardRulesWire) -> Self {
        Self {
            ci_mode: w.ci_mode.unwrap_or_else(|| CiGuardMode::from_legacy(w.require_ci_green)),
            swarm_veto_blocks: w.swarm_veto_blocks,
        }
    }
}

impl From<MergeGuardRules> for MergeGuardRulesWire {
    fn from(r: MergeGuardRules) -> Self {
        Self {
            ci_mode: Some(r.ci_mode),
            require_ci_green: r.ci_mode.is_active(),
            swarm_veto_blocks: r.swarm_veto_blocks,
        }
    }
}

impl MergeGuardRules {
    /// Au moins une règle active ?
    pub fn any(&self) -> bool {
        self.ci_mode.is_active() || self.swarm_veto_blocks
    }

    /// Compatibilité : la protection CI est-elle active (quel que soit le mode) ?
    pub fn require_ci_green(&self) -> bool {
        self.ci_mode.is_active()
    }

    /// Phase D1 — Applique un PATCH partiel (champs absents conservés).
    ///
    /// Priorité stricte : `ci_mode` l'emporte **toujours** sur le champ
    /// déprécié `require_ci_green` s'ils sont envoyés ensemble. Seul, le
    /// champ déprécié ne rétrograde jamais un mode actif :
    /// `true` conserve le mode courant s'il est actif (sinon `green_if_present`),
    /// `false` désactive (`off`).
    pub fn apply_patch(
        self,
        ci_mode: Option<CiGuardMode>,
        legacy_require_ci_green: Option<bool>,
        swarm_veto_blocks: Option<bool>,
    ) -> Self {
        let ci_mode = match (ci_mode, legacy_require_ci_green) {
            (Some(mode), _) => mode,
            (None, Some(true)) if self.ci_mode.is_active() => self.ci_mode,
            (None, Some(legacy)) => CiGuardMode::from_legacy(legacy),
            (None, None) => self.ci_mode,
        };
        Self {
            ci_mode,
            swarm_veto_blocks: swarm_veto_blocks.unwrap_or(self.swarm_veto_blocks),
        }
    }
}

// ── Rapport ───────────────────────────────────────────────────────────

/// Famille de vérification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardKind {
    Ci,
    Swarm,
}

impl GuardKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ci => "ci",
            Self::Swarm => "swarm",
        }
    }
}

/// État d'une vérification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardState {
    /// Tout est vert.
    Passing,
    /// En cours (bloque si la règle est active).
    Pending,
    /// En échec (bloque si la règle est active).
    Failing,
    /// Aucun statut publié → ne bloque pas.
    Absent,
    /// Le Tribunal n'a pas pu délibérer (`error`) → ne bloque pas.
    Unavailable,
}

/// Résultat d'une vérification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuardCheck {
    pub kind: GuardKind,
    pub state: GuardState,
    /// Cette vérification empêche-t-elle le merge ?
    pub blocking: bool,
    /// Contextes concernés (ceux en échec/en cours, sinon tous).
    pub contexts: Vec<String>,
    /// Motif lisible (affiché dans l'UI et dans l'erreur 409).
    pub reason: String,
}

/// Rapport complet d'évaluation des protections d'une MR.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeGuardReport {
    pub rules: MergeGuardRules,
    /// SHA de tête évalué (`None` si branche introuvable ou aucune règle).
    pub head_sha: Option<String>,
    /// Une vérification par règle active.
    pub checks: Vec<GuardCheck>,
}

impl MergeGuardReport {
    /// Le merge est-il bloqué ?
    pub fn is_blocked(&self) -> bool {
        self.checks.iter().any(|c| c.blocking)
    }

    /// Familles bloquantes (pour la traçabilité du bypass).
    pub fn blocking_kinds(&self) -> Vec<GuardKind> {
        self.checks.iter().filter(|c| c.blocking).map(|c| c.kind).collect()
    }

    /// Motifs bloquants concaténés.
    pub fn summary(&self) -> String {
        self.checks
            .iter()
            .filter(|c| c.blocking)
            .map(|c| c.reason.as_str())
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

// ── Fusion des statuts ────────────────────────────────────────────────

/// Garde le statut le plus récent de chaque contexte (défense en profondeur :
/// l'UPSERT `(repo, commit, context)` garantit déjà l'unicité par dépôt).
pub fn latest_by_context(statuses: Vec<CommitStatus>) -> Vec<CommitStatus> {
    let mut latest: HashMap<String, CommitStatus> = HashMap::new();
    for s in statuses {
        match latest.get(&s.context) {
            Some(cur) if cur.updated_at >= s.updated_at => {}
            _ => {
                latest.insert(s.context.clone(), s);
            }
        }
    }
    let mut out: Vec<CommitStatus> = latest.into_values().collect();
    out.sort_by(|a, b| a.context.cmp(&b.context));
    out
}

/// Fusionne les statuts du dépôt cible et ceux du fork (MR cross-repo).
///
/// - fork : seuls les contextes réservés `jutsu/*` (runner Jutsu) sont crus,
///   et jamais `jutsu/swarm` (le verdict appartient au dépôt cible) ;
/// - conflit de contexte → **la cible gagne**, quelle que soit la date.
pub fn merge_trusted_statuses(
    target: Vec<CommitStatus>,
    fork: Vec<CommitStatus>,
) -> Vec<CommitStatus> {
    let mut merged = latest_by_context(target);
    for s in latest_by_context(fork) {
        let trusted = is_reserved_context(&s.context) && s.context != SWARM_STATUS_CONTEXT;
        if trusted && !merged.iter().any(|t| t.context == s.context) {
            merged.push(s);
        }
    }
    merged.sort_by(|a, b| a.context.cmp(&b.context));
    merged
}

// ── Évaluation ────────────────────────────────────────────────────────

/// Évalue les protections d'une MR à partir des statuts de son SHA de tête.
pub fn evaluate_merge_guards(
    rules: MergeGuardRules,
    head_sha: Option<String>,
    statuses: &[CommitStatus],
) -> MergeGuardReport {
    if !rules.any() {
        return MergeGuardReport { rules, head_sha, checks: Vec::new() };
    }

    let mut checks = Vec::new();

    if head_sha.is_none() {
        let missing = |kind| GuardCheck {
            kind,
            state: GuardState::Pending,
            blocking: true,
            contexts: Vec::new(),
            reason: "tête de la branche source introuvable".to_string(),
        };
        if rules.require_ci_green() {
            checks.push(missing(GuardKind::Ci));
        }
        if rules.swarm_veto_blocks {
            checks.push(missing(GuardKind::Swarm));
        }
        return MergeGuardReport { rules, head_sha, checks };
    }

    let latest = latest_by_context(statuses.to_vec());

    if rules.require_ci_green() {
        checks.push(ci_check(rules.ci_mode, &latest));
    }
    if rules.swarm_veto_blocks {
        checks.push(swarm_check(&latest));
    }

    MergeGuardReport { rules, head_sha, checks }
}

fn ci_check(mode: CiGuardMode, latest: &[CommitStatus]) -> GuardCheck {
    let ci: Vec<&CommitStatus> = latest.iter().filter(|s| s.context != SWARM_STATUS_CONTEXT).collect();
    if ci.is_empty() {
        // Phase D1 — en mode `green_required`, l'absence de CI bloque.
        let required = mode == CiGuardMode::GreenRequired;
        return GuardCheck {
            kind: GuardKind::Ci,
            state: GuardState::Absent,
            blocking: required,
            contexts: Vec::new(),
            reason: if required {
                "CI obligatoire : aucune CI publiée pour ce commit".to_string()
            } else {
                "aucune CI publiée pour ce commit".to_string()
            },
        };
    }

    let names = |pred: &dyn Fn(&CommitStatusState) -> bool| -> Vec<String> {
        ci.iter().filter(|s| pred(&s.state)).map(|s| s.context.clone()).collect()
    };
    let failing = names(&|st| matches!(st, CommitStatusState::Failure | CommitStatusState::Error));
    let pending = names(&|st| *st == CommitStatusState::Pending);

    if !failing.is_empty() {
        GuardCheck {
            kind: GuardKind::Ci,
            state: GuardState::Failing,
            blocking: true,
            reason: format!("CI en échec ({})", failing.join(", ")),
            contexts: failing,
        }
    } else if !pending.is_empty() {
        GuardCheck {
            kind: GuardKind::Ci,
            state: GuardState::Pending,
            blocking: true,
            reason: format!("CI en cours ({})", pending.join(", ")),
            contexts: pending,
        }
    } else {
        GuardCheck {
            kind: GuardKind::Ci,
            state: GuardState::Passing,
            blocking: false,
            contexts: ci.iter().map(|s| s.context.clone()).collect(),
            reason: "CI verte".to_string(),
        }
    }
}

fn swarm_check(latest: &[CommitStatus]) -> GuardCheck {
    let ctx = vec![SWARM_STATUS_CONTEXT.to_string()];
    let Some(s) = latest.iter().find(|s| s.context == SWARM_STATUS_CONTEXT) else {
        return GuardCheck {
            kind: GuardKind::Swarm,
            state: GuardState::Absent,
            blocking: false,
            contexts: Vec::new(),
            reason: "Tribunal non saisi pour ce commit".to_string(),
        };
    };
    let (state, blocking, reason) = match s.state {
        CommitStatusState::Success => (GuardState::Passing, false, "le Tribunal a approuvé"),
        CommitStatusState::Pending => (GuardState::Pending, true, "le Tribunal délibère"),
        CommitStatusState::Failure => (GuardState::Failing, true, "veto du Tribunal"),
        CommitStatusState::Error => (GuardState::Unavailable, false, "Tribunal indisponible (non bloquant)"),
    };
    GuardCheck { kind: GuardKind::Swarm, state, blocking, contexts: ctx, reason: reason.to_string() }
}

// ── Tests ─────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Utc};
    use uuid::Uuid;

    fn st(context: &str, state: CommitStatusState) -> CommitStatus {
        CommitStatus::new(Uuid::nil(), "abc".into(), context.into(), state, None, None, None)
    }

    fn aged(mut s: CommitStatus, secs: i64) -> CommitStatus {
        s.updated_at = Utc::now() - Duration::seconds(secs);
        s
    }

    const BOTH: MergeGuardRules = MergeGuardRules { ci_mode: CiGuardMode::GreenIfPresent, swarm_veto_blocks: true };
    const CI: MergeGuardRules = MergeGuardRules { ci_mode: CiGuardMode::GreenIfPresent, swarm_veto_blocks: false };
    const SWARM: MergeGuardRules = MergeGuardRules { ci_mode: CiGuardMode::Off, swarm_veto_blocks: true };
    const CI_REQUIRED: MergeGuardRules = MergeGuardRules { ci_mode: CiGuardMode::GreenRequired, swarm_veto_blocks: false };

    fn eval(rules: MergeGuardRules, statuses: &[CommitStatus]) -> MergeGuardReport {
        evaluate_merge_guards(rules, Some("abc".into()), statuses)
    }

    #[test]
    fn no_rule_never_blocks() {
        let r = eval(MergeGuardRules::default(), &[st("jutsu/E2E", CommitStatusState::Failure)]);
        assert!(r.checks.is_empty());
        assert!(!r.is_blocked());
    }

    #[test]
    fn absent_statuses_do_not_block() {
        let r = eval(BOTH, &[]);
        assert!(!r.is_blocked());
        assert!(r.checks.iter().all(|c| c.state == GuardState::Absent));
    }

    #[test]
    fn ci_failure_and_error_block() {
        for state in [CommitStatusState::Failure, CommitStatusState::Error] {
            let r = eval(CI, &[st("jutsu/E2E", CommitStatusState::Success), st("drone/build", state)]);
            assert!(r.is_blocked());
            assert_eq!(r.checks[0].state, GuardState::Failing);
            assert_eq!(r.checks[0].contexts, vec!["drone/build".to_string()]);
        }
    }

    #[test]
    fn ci_pending_blocks() {
        let r = eval(CI, &[st("jutsu/E2E", CommitStatusState::Pending)]);
        assert!(r.is_blocked());
        assert_eq!(r.checks[0].state, GuardState::Pending);
    }

    #[test]
    fn ci_green_passes_and_ignores_swarm_context() {
        let r = eval(CI, &[st("jutsu/E2E", CommitStatusState::Success), st("jutsu/swarm", CommitStatusState::Failure)]);
        assert!(!r.is_blocked(), "le veto Swarm n'est pas une règle CI");
        assert_eq!(r.checks[0].contexts, vec!["jutsu/E2E".to_string()]);
    }

    #[test]
    fn only_swarm_status_means_ci_absent() {
        let r = eval(CI, &[st("jutsu/swarm", CommitStatusState::Success)]);
        assert_eq!(r.checks[0].state, GuardState::Absent);
    }

    #[test]
    fn swarm_veto_blocks() {
        let r = eval(SWARM, &[st("jutsu/swarm", CommitStatusState::Failure)]);
        assert!(r.is_blocked());
        assert_eq!(r.blocking_kinds(), vec![GuardKind::Swarm]);
        assert_eq!(r.summary(), "veto du Tribunal");
    }

    #[test]
    fn swarm_pending_blocks_but_error_does_not() {
        assert!(eval(SWARM, &[st("jutsu/swarm", CommitStatusState::Pending)]).is_blocked());
        let r = eval(SWARM, &[st("jutsu/swarm", CommitStatusState::Error)]);
        assert!(!r.is_blocked());
        assert_eq!(r.checks[0].state, GuardState::Unavailable);
    }

    #[test]
    fn missing_head_blocks_active_rules() {
        let r = evaluate_merge_guards(BOTH, None, &[]);
        assert_eq!(r.checks.len(), 2);
        assert!(r.checks.iter().all(|c| c.blocking));
    }

    #[test]
    fn rerun_failure_then_success_passes() {
        // T2 — seul le dernier statut de chaque contexte compte.
        let r = eval(CI, &[
            aged(st("jutsu/Futon_Check", CommitStatusState::Failure), 60),
            st("jutsu/Futon_Check", CommitStatusState::Success),
        ]);
        assert!(!r.is_blocked());
    }

    #[test]
    fn fork_cannot_mask_target_swarm_veto() {
        // T1 — un jutsu/swarm=success du fork (plus récent) n'écrase pas le veto cible.
        let target = vec![aged(st("jutsu/swarm", CommitStatusState::Failure), 60)];
        let fork = vec![st("jutsu/swarm", CommitStatusState::Success)];
        let merged = merge_trusted_statuses(target, fork);
        assert!(eval(SWARM, &merged).is_blocked());
    }

    #[test]
    fn fork_swarm_status_is_never_trusted() {
        let merged = merge_trusted_statuses(vec![], vec![st("jutsu/swarm", CommitStatusState::Success)]);
        assert!(merged.is_empty());
    }

    #[test]
    fn fork_non_reserved_contexts_are_ignored() {
        let merged = merge_trusted_statuses(vec![], vec![
            st("drone/build", CommitStatusState::Success),
            st("jutsu/E2E", CommitStatusState::Success),
        ]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].context, "jutsu/E2E");
    }

    #[test]
    fn target_wins_on_ci_conflict() {
        let target = vec![aged(st("jutsu/E2E", CommitStatusState::Failure), 60)];
        let fork = vec![st("jutsu/E2E", CommitStatusState::Success)];
        let merged = merge_trusted_statuses(target, fork);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].state, CommitStatusState::Failure);
    }

    #[test]
    fn fork_ci_counts_when_target_has_none() {
        let merged = merge_trusted_statuses(vec![], vec![st("jutsu/E2E", CommitStatusState::Failure)]);
        assert!(eval(CI, &merged).is_blocked());
    }

    #[test]
    fn reserved_prefix_detection() {
        assert!(is_reserved_context("jutsu/swarm"));
        assert!(is_reserved_context("jutsu/E2E"));
        assert!(!is_reserved_context("drone/build"));
        assert!(!is_reserved_context("my-jutsu/x"));
    }

    #[test]
    fn report_serializes_snake_case() {
        let r = eval(SWARM, &[st("jutsu/swarm", CommitStatusState::Failure)]);
        let json = serde_json::to_value(&r).unwrap();
        assert_eq!(json["checks"][0]["kind"], "swarm");
        assert_eq!(json["checks"][0]["state"], "failing");
        assert_eq!(json["rules"]["swarm_veto_blocks"], true);
    }

    // ── Phase D1 — CiGuardMode ───────────────────────────────────────

    #[test]
    fn green_required_blocks_when_ci_absent() {
        let r = eval(CI_REQUIRED, &[]);
        assert!(r.is_blocked());
        assert_eq!(r.checks[0].state, GuardState::Absent);
        assert!(r.summary().contains("CI obligatoire"));
    }

    #[test]
    fn green_required_blocks_when_only_swarm_status() {
        // Cas réel des MR Kage Bunshin avant la Phase D1 : seul jutsu/swarm existe.
        let r = eval(CI_REQUIRED, &[st("jutsu/swarm", CommitStatusState::Success)]);
        assert!(r.is_blocked());
    }

    #[test]
    fn green_required_passes_when_green_and_blocks_when_pending() {
        assert!(!eval(CI_REQUIRED, &[st("jutsu/E2E", CommitStatusState::Success)]).is_blocked());
        assert!(eval(CI_REQUIRED, &[st("jutsu/E2E", CommitStatusState::Pending)]).is_blocked());
        assert!(eval(CI_REQUIRED, &[st("jutsu/E2E", CommitStatusState::Failure)]).is_blocked());
    }

    #[test]
    fn ci_mode_sql_roundtrip() {
        for m in [CiGuardMode::Off, CiGuardMode::GreenIfPresent, CiGuardMode::GreenRequired] {
            assert_eq!(CiGuardMode::from_sql(m.as_sql_str()), Some(m));
        }
        assert_eq!(CiGuardMode::from_sql("bogus"), None);
    }

    #[test]
    fn rules_serialize_with_legacy_field() {
        let json = serde_json::to_value(CI_REQUIRED).unwrap();
        assert_eq!(json["ci_mode"], "green_required");
        assert_eq!(json["require_ci_green"], true);
        let json = serde_json::to_value(SWARM).unwrap();
        assert_eq!(json["ci_mode"], "off");
        assert_eq!(json["require_ci_green"], false);
    }

    #[test]
    fn rules_deserialize_legacy_and_new() {
        let legacy: MergeGuardRules =
            serde_json::from_str(r#"{"require_ci_green":true,"swarm_veto_blocks":false}"#).unwrap();
        assert_eq!(legacy.ci_mode, CiGuardMode::GreenIfPresent);
        let new: MergeGuardRules =
            serde_json::from_str(r#"{"ci_mode":"green_required","require_ci_green":false}"#).unwrap();
        assert_eq!(new.ci_mode, CiGuardMode::GreenRequired, "ci_mode est prioritaire");
        let empty: MergeGuardRules = serde_json::from_str("{}").unwrap();
        assert_eq!(empty, MergeGuardRules::default());
    }

    #[test]
    fn patch_ci_mode_wins_over_legacy_field() {
        // Piège 1 : un ancien formulaire envoie encore require_ci_green=true.
        let r = MergeGuardRules::default().apply_patch(Some(CiGuardMode::GreenRequired), Some(true), None);
        assert_eq!(r.ci_mode, CiGuardMode::GreenRequired);
        let r = CI_REQUIRED.apply_patch(Some(CiGuardMode::Off), Some(true), None);
        assert_eq!(r.ci_mode, CiGuardMode::Off, "ci_mode=off l'emporte aussi sur legacy=true");
    }

    #[test]
    fn patch_legacy_true_never_downgrades_required() {
        let r = CI_REQUIRED.apply_patch(None, Some(true), None);
        assert_eq!(r.ci_mode, CiGuardMode::GreenRequired);
        let r = SWARM.apply_patch(None, Some(true), None);
        assert_eq!(r.ci_mode, CiGuardMode::GreenIfPresent);
        let r = CI_REQUIRED.apply_patch(None, Some(false), None);
        assert_eq!(r.ci_mode, CiGuardMode::Off);
    }

    #[test]
    fn patch_absent_fields_are_kept() {
        let r = CI_REQUIRED.apply_patch(None, None, Some(true));
        assert_eq!(r, MergeGuardRules { ci_mode: CiGuardMode::GreenRequired, swarm_veto_blocks: true });
    }
}
