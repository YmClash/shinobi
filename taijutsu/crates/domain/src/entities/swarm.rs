//! Entités du Swarm — Phase 43 (Tribunal de Revue Multi-Agents) 🐝⚖️
//!
//! Deuxième outil natif du CI/CD Shinobi, activé depuis `jutsu.yml` :
//!
//! ```yaml
//! swarm:
//!   agents: [sannin, oracle, ronin]   # défaut : les 3
//!   consensus: strict                 # strict | majority | advisory
//!   auto_trigger: on_mr               # on_mr | after_stages
//! ```
//!
//! Syntaxe courte acceptée : `swarm: true` (valeurs par défaut) / `swarm: false`.
//!
//! ## Map-Reduce
//! - **Map** : chaque juge (Sannin, Oracle, Ronin) rend un [`AgentReport`] JSON.
//! - **Reduce** : [`compute_consensus`] agrège les verdicts selon la [`ConsensusRule`].
//!
//! Le Swarm **juge, il ne répare jamais** : aucun de ses résultats ne déclenche
//! le Kage Bunshin (frontière hermétique — Phase 43, Tweak 2).

use std::fmt;

use chrono::{DateTime, Utc};
use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::actor::{
    ORACLE_BOT_HANDLE, ORACLE_BOT_ID, RONIN_BOT_HANDLE, RONIN_BOT_ID, SANNIN_BOT_HANDLE,
    SANNIN_BOT_ID,
};

/// Nombre maximal de findings conservés par agent (protection BDD / UI).
pub const MAX_FINDINGS_PER_AGENT: usize = 30;

/// Context du commit status publié par le Tribunal.
pub const SWARM_STATUS_CONTEXT: &str = "jutsu/swarm";

// ── Les 3 Juges ──────────────────────────────────────────────────────

/// Juge du Tribunal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwarmAgent {
    /// 📜 Architecture & Clean Code.
    Sannin,
    /// 🔍 Sécurité & Robustesse.
    Oracle,
    /// 😈 Tests, Chaos & Edge-Cases.
    Ronin,
}

impl SwarmAgent {
    /// Les 3 juges, dans l'ordre d'affichage.
    pub const ALL: [SwarmAgent; 3] = [Self::Sannin, Self::Oracle, Self::Ronin];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Sannin => "sannin",
            Self::Oracle => "oracle",
            Self::Ronin => "ronin",
        }
    }

    /// Nom affiché (logs, Markdown).
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Sannin => "Sannin",
            Self::Oracle => "Oracle",
            Self::Ronin => "Ronin",
        }
    }

    pub fn emoji(&self) -> &'static str {
        match self {
            Self::Sannin => "📜",
            Self::Oracle => "🔍",
            Self::Ronin => "😈",
        }
    }

    /// Spécialité du juge (en-tête des reviews).
    pub fn specialty(&self) -> &'static str {
        match self {
            Self::Sannin => "Architecture & Clean Code",
            Self::Oracle => "Sécurité & Robustesse",
            Self::Ronin => "Tests, Chaos & Edge-Cases",
        }
    }

    /// Handle du Service Account (migration 035).
    pub fn handle(&self) -> &'static str {
        match self {
            Self::Sannin => SANNIN_BOT_HANDLE,
            Self::Oracle => ORACLE_BOT_HANDLE,
            Self::Ronin => RONIN_BOT_HANDLE,
        }
    }

    /// UUID déterministe du Service Account (migration 035).
    pub fn actor_id(&self) -> Uuid {
        match self {
            Self::Sannin => SANNIN_BOT_ID,
            Self::Oracle => ORACLE_BOT_ID,
            Self::Ronin => RONIN_BOT_ID,
        }
    }

    /// Juge correspondant à un acteur (UUID de bot), si c'en est un.
    pub fn from_actor_id(id: &Uuid) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.actor_id() == *id)
    }
}

impl fmt::Display for SwarmAgent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// ── Configuration (jutsu.yml) ────────────────────────────────────────

/// Règle de consensus du Reduce.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConsensusRule {
    /// Un seul `request_changes` suffit à bloquer (veto).
    #[default]
    Strict,
    /// Majorité des juges ayant répondu.
    Majority,
    /// Commentaires seuls : le commit status reste `success`.
    Advisory,
}

impl ConsensusRule {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Majority => "majority",
            Self::Advisory => "advisory",
        }
    }

    pub fn from_sql(s: &str) -> Option<Self> {
        match s {
            "strict" => Some(Self::Strict),
            "majority" => Some(Self::Majority),
            "advisory" => Some(Self::Advisory),
            _ => None,
        }
    }
}

/// Moment de déclenchement automatique.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoTrigger {
    /// Dès l'ouverture de la MR et à chaque push sur sa branche source.
    #[default]
    OnMr,
    /// Seulement après un pipeline Jutsu réussi sur la tête de la MR.
    AfterStages,
}

fn default_true() -> bool {
    true
}

fn default_agents() -> Vec<SwarmAgent> {
    SwarmAgent::ALL.to_vec()
}

/// Bloc `swarm:` détaillé.
///
/// `deny_unknown_fields` : une faute de frappe (`consensu:`) est une erreur
/// explicite plutôt qu'un réglage silencieusement ignoré.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwarmConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_agents")]
    pub agents: Vec<SwarmAgent>,
    #[serde(default)]
    pub consensus: ConsensusRule,
    #[serde(default)]
    pub auto_trigger: AutoTrigger,
}

impl Default for SwarmConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            agents: default_agents(),
            consensus: ConsensusRule::default(),
            auto_trigger: AutoTrigger::default(),
        }
    }
}

impl SwarmConfig {
    /// Le déclencheur est-il accepté par cette configuration ?
    ///
    /// `Manual` est toujours accepté (bouton « 🐝 Invoquer »).
    pub fn accepts(&self, trigger: SwarmTrigger) -> bool {
        match (trigger, self.auto_trigger) {
            (SwarmTrigger::Manual, _) => true,
            (SwarmTrigger::MrOpened | SwarmTrigger::Push, AutoTrigger::OnMr) => true,
            (SwarmTrigger::AfterStages, AutoTrigger::AfterStages) => true,
            _ => false,
        }
    }

    /// Phase D6 — En mode `after_stages`, une ouverture de MR (`MrOpened`)
    /// vérifie si un pipeline `success` existe déjà pour le commit de tête.
    ///
    /// Couvre le workflow naturel « push → CI verte → ouverture de la MR »
    /// (et l'éventuelle course où le pipeline shadow Kage Bunshin finit avant
    /// la création de la MR). `Push` reste exclu : un nouveau push déclenche
    /// son propre pipeline qui émettra `AfterStages` à sa fin.
    pub fn accepts_when_pipeline_already_green(&self, trigger: SwarmTrigger) -> bool {
        self.auto_trigger == AutoTrigger::AfterStages && trigger == SwarmTrigger::MrOpened
    }
}

/// Valeur du champ `swarm:` de `jutsu.yml`.
///
/// Équivalent d'un `#[serde(untagged)]` (`bool` | struct), mais avec un
/// `Visitor` manuel pour **conserver les messages d'erreur précis**
/// (`unknown variant 'oracel'`) que l'untagged remplace par
/// « data did not match any variant ».
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwarmSetting {
    /// `swarm: true` / `swarm: false` (ou `swarm:` vide → désactivé).
    Flag(bool),
    /// `swarm: { … }`.
    Detailed(SwarmConfig),
}

impl Default for SwarmSetting {
    fn default() -> Self {
        Self::Flag(false)
    }
}

impl SwarmSetting {
    /// Configuration effective, `None` si le Swarm est désactivé.
    pub fn resolve(&self) -> Option<SwarmConfig> {
        match self {
            Self::Flag(true) => Some(SwarmConfig::default()),
            Self::Flag(false) => None,
            Self::Detailed(cfg) if cfg.enabled => Some(cfg.clone()),
            Self::Detailed(_) => None,
        }
    }
}

impl<'de> Deserialize<'de> for SwarmSetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SettingVisitor;

        impl<'de> Visitor<'de> for SettingVisitor {
            type Value = SwarmSetting;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("un booléen ou un bloc { agents, consensus, auto_trigger }")
            }

            fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
                Ok(SwarmSetting::Flag(v))
            }

            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(SwarmSetting::Flag(false))
            }

            fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(SwarmSetting::Flag(false))
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                SwarmConfig::deserialize(de::value::MapAccessDeserializer::new(map))
                    .map(SwarmSetting::Detailed)
            }
        }

        deserializer.deserialize_any(SettingVisitor)
    }
}

// ── Déclencheurs & requête Kafka ─────────────────────────────────────

/// Origine d'une demande de jugement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwarmTrigger {
    /// Ouverture d'une MR (humaine, cross-repo ou auto-fix Kage Bunshin).
    MrOpened,
    /// Push sur la branche source d'une MR ouverte.
    Push,
    /// Pipeline Jutsu réussi sur un commit.
    AfterStages,
    /// Bouton « 🐝 Invoquer le Swarm » / API.
    Manual,
}

impl SwarmTrigger {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::MrOpened => "mr_opened",
            Self::Push => "push",
            Self::AfterStages => "after_stages",
            Self::Manual => "manual",
        }
    }

    pub fn from_sql(s: &str) -> Option<Self> {
        match s {
            "mr_opened" => Some(Self::MrOpened),
            "push" => Some(Self::Push),
            "after_stages" => Some(Self::AfterStages),
            "manual" => Some(Self::Manual),
            _ => None,
        }
    }
}

/// Message publié sur le topic `shinobi.jutsu.swarm`.
///
/// - `mr_id` renseigné → MR précise (ouverture, manuel).
/// - sinon `source_branch` → MR ouvertes de cette branche (push).
/// - sinon `commit_sha` seul → MR ouvertes dont la tête == ce commit (after_stages).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwarmRequest {
    pub repository_id: Uuid,
    #[serde(default)]
    pub mr_id: Option<Uuid>,
    #[serde(default)]
    pub commit_sha: Option<String>,
    #[serde(default)]
    pub source_branch: Option<String>,
    pub trigger: SwarmTrigger,
    /// Relance forcée : réinitialise un run terminé sur le même commit.
    #[serde(default)]
    pub force: bool,
}

impl SwarmRequest {
    /// Demande ciblant une MR précise.
    pub fn for_mr(repository_id: Uuid, mr_id: Uuid, trigger: SwarmTrigger) -> Self {
        Self {
            repository_id,
            mr_id: Some(mr_id),
            commit_sha: None,
            source_branch: None,
            trigger,
            force: trigger == SwarmTrigger::Manual,
        }
    }
}

// ── Contrat JSON des agents (Map output) ─────────────────────────────

/// Verdict rendu par un juge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentVerdict {
    Approve,
    #[serde(alias = "changes_requested", alias = "request-changes")]
    RequestChanges,
    Comment,
}

impl AgentVerdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Approve => "approve",
            Self::RequestChanges => "request_changes",
            Self::Comment => "comment",
        }
    }
}

/// Sévérité d'un constat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    #[serde(alias = "high", alias = "error", alias = "blocker")]
    Critical,
    #[serde(alias = "medium")]
    Warning,
    #[serde(alias = "low", alias = "info", alias = "nit")]
    Suggestion,
}

impl Severity {
    pub fn icon(&self) -> &'static str {
        match self {
            Self::Critical => "🔴",
            Self::Warning => "🟠",
            Self::Suggestion => "🔵",
        }
    }
}

/// Constat d'un juge sur une ligne de code.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub severity: Severity,
    #[serde(default)]
    pub file_path: String,
    #[serde(default)]
    pub line: Option<u32>,
    pub message: String,
    /// `true` si `file_path` ne fait pas partie du diff de la MR.
    #[serde(default)]
    pub out_of_scope: bool,
}

/// Réponse JSON d'un juge (contrat strict de la Phase 43).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentReport {
    pub verdict: AgentVerdict,
    /// Note sur 10 (bornée par [`AgentReport::normalized`]).
    pub score: f64,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub findings: Vec<Finding>,
}

impl AgentReport {
    /// Borne le score à [0, 10], trie les findings par sévérité et les plafonne.
    pub fn normalized(mut self) -> Self {
        self.score = if self.score.is_finite() { self.score.clamp(0.0, 10.0) } else { 0.0 };
        self.findings.sort_by_key(|f| f.severity);
        self.findings.truncate(MAX_FINDINGS_PER_AGENT);
        self.summary = self.summary.trim().to_string();
        self
    }

    /// Score entier /10.
    pub fn score_10(&self) -> i16 {
        self.score.round() as i16
    }

    pub fn has_critical(&self) -> bool {
        self.findings.iter().any(|f| f.severity == Severity::Critical)
    }

    /// Verdict effectif : `approve` accompagné d'un finding `critical`
    /// est incohérent → traité comme `request_changes`.
    pub fn effective_verdict(&self) -> AgentVerdict {
        if self.verdict == AgentVerdict::Approve && self.has_critical() {
            AgentVerdict::RequestChanges
        } else {
            self.verdict
        }
    }
}

// ── Résultat par agent (JSONB `agent_results`) ───────────────────────

/// Statut d'exécution d'un juge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    /// Le juge a répondu un JSON valide.
    Responded,
    /// Erreur LLM, timeout ou JSON invalide (isolée : n'affecte pas les autres).
    Failed,
    /// Ignoré : refusé par le Privacy Shield (aucun LLM autorisé).
    Skipped,
}

/// Résultat d'un juge, persisté dans `swarm_runs.agent_results`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentResult {
    pub agent: SwarmAgent,
    pub status: AgentStatus,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    /// `local` | `external_allowed` | `local_fallback`.
    #[serde(default)]
    pub privacy_mode: Option<String>,
    #[serde(default)]
    pub duration_ms: u64,
    /// Verdict après normalisation (`approve` + critical → `request_changes`).
    #[serde(default)]
    pub verdict: Option<AgentVerdict>,
    #[serde(default)]
    pub report: Option<AgentReport>,
    #[serde(default)]
    pub error: Option<String>,
}

impl AgentResult {
    /// Juge ayant répondu.
    pub fn responded(agent: SwarmAgent, report: AgentReport) -> Self {
        let report = report.normalized();
        Self {
            agent,
            status: AgentStatus::Responded,
            model: None,
            provider: None,
            privacy_mode: None,
            duration_ms: 0,
            verdict: Some(report.effective_verdict()),
            report: Some(report),
            error: None,
        }
    }

    /// Juge en échec (erreur isolée).
    pub fn failed(agent: SwarmAgent, error: impl Into<String>) -> Self {
        Self {
            agent,
            status: AgentStatus::Failed,
            model: None,
            provider: None,
            privacy_mode: None,
            duration_ms: 0,
            verdict: None,
            report: None,
            error: Some(error.into()),
        }
    }

    /// Juge ignoré (Privacy Shield).
    pub fn skipped(agent: SwarmAgent, reason: impl Into<String>) -> Self {
        Self { status: AgentStatus::Skipped, ..Self::failed(agent, reason) }
    }
}

// ── Run du Tribunal ──────────────────────────────────────────────────

/// Statut d'un run du Swarm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwarmRunStatus {
    Queued,
    Running,
    Completed,
    Failed,
    Skipped,
}

impl SwarmRunStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Skipped => "skipped",
        }
    }

    pub fn from_sql(s: &str) -> Option<Self> {
        match s {
            "queued" => Some(Self::Queued),
            "running" => Some(Self::Running),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "skipped" => Some(Self::Skipped),
            _ => None,
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Skipped)
    }
}

/// Verdict final du Tribunal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FinalVerdict {
    Approved,
    ChangesRequested,
    Commented,
}

impl FinalVerdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Approved => "approved",
            Self::ChangesRequested => "changes_requested",
            Self::Commented => "commented",
        }
    }

    pub fn from_sql(s: &str) -> Option<Self> {
        match s {
            "approved" => Some(Self::Approved),
            "changes_requested" => Some(Self::ChangesRequested),
            "commented" => Some(Self::Commented),
            _ => None,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Approved => "Approuvé",
            Self::ChangesRequested => "Modifications requises",
            Self::Commented => "Commentaires",
        }
    }
}

/// Run du Tribunal sur un commit d'une MR (`swarm_runs`).
#[derive(Debug, Clone)]
pub struct SwarmRun {
    pub id: Uuid,
    pub repository_id: Uuid,
    pub mr_id: Uuid,
    pub commit_sha: String,
    pub trigger_event: SwarmTrigger,
    pub status: SwarmRunStatus,
    pub consensus_rule: ConsensusRule,
    pub final_verdict: Option<FinalVerdict>,
    pub combined_score: Option<i16>,
    pub agent_results: Vec<AgentResult>,
    pub error: Option<String>,
    pub started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl SwarmRun {
    /// Nouveau run `queued`.
    pub fn new(
        repository_id: Uuid,
        mr_id: Uuid,
        commit_sha: String,
        trigger_event: SwarmTrigger,
        consensus_rule: ConsensusRule,
    ) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            repository_id,
            mr_id,
            commit_sha,
            trigger_event,
            status: SwarmRunStatus::Queued,
            consensus_rule,
            final_verdict: None,
            combined_score: None,
            agent_results: Vec::new(),
            error: None,
            started_at: None,
            completed_at: None,
            created_at: now,
            updated_at: now,
        }
    }
}

// ── Reduce : consensus ───────────────────────────────────────────────

/// État de commit status produit par le consensus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwarmCommitState {
    Success,
    Failure,
    Error,
}

impl SwarmCommitState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Error => "error",
        }
    }
}

/// Résultat du Reduce.
#[derive(Debug, Clone, PartialEq)]
pub struct ConsensusOutcome {
    /// `None` si aucun juge n'a répondu (run en échec).
    pub verdict: Option<FinalVerdict>,
    /// Moyenne arrondie (/10) des juges ayant répondu.
    pub combined_score: Option<i16>,
    pub commit_state: SwarmCommitState,
    /// Juges ayant demandé des modifications.
    pub dissenters: Vec<SwarmAgent>,
    /// Description courte (commit status, bandeau UI).
    pub description: String,
}

/// Agrège les verdicts des juges selon la règle de consensus.
///
/// Seuls les juges `Responded` votent ; `Failed` et `Skipped` sont exclus.
///
/// | Règle | `changes_requested` | `approved` | sinon |
/// |---|---|---|---|
/// | strict | ≥ 1 `request_changes` (veto) | tous `approve` | `commented` |
/// | majority | `request_changes` > n/2 | `approve` > n/2 | `commented` |
/// | advisory | — | — | toujours `commented` (status `success`) |
pub fn compute_consensus(rule: ConsensusRule, results: &[AgentResult]) -> ConsensusOutcome {
    let voters: Vec<(SwarmAgent, AgentVerdict, i16)> = results
        .iter()
        .filter(|r| r.status == AgentStatus::Responded)
        .filter_map(|r| {
            let verdict = r.verdict?;
            let score = r.report.as_ref().map(|rep| rep.score_10()).unwrap_or(0);
            Some((r.agent, verdict, score))
        })
        .collect();

    if voters.is_empty() {
        return ConsensusOutcome {
            verdict: None,
            combined_score: None,
            commit_state: SwarmCommitState::Error,
            dissenters: Vec::new(),
            description: "⚠️ Aucun juge n'a pu délibérer".to_string(),
        };
    }

    let n = voters.len();
    let total: i32 = voters.iter().map(|(_, _, s)| i32::from(*s)).sum();
    let combined = ((f64::from(total) / n as f64).round() as i16).clamp(0, 10);
    let approvals = voters.iter().filter(|(_, v, _)| *v == AgentVerdict::Approve).count();
    let dissenters: Vec<SwarmAgent> = voters
        .iter()
        .filter(|(_, v, _)| *v == AgentVerdict::RequestChanges)
        .map(|(a, _, _)| *a)
        .collect();
    let changes = dissenters.len();

    let verdict = match rule {
        ConsensusRule::Strict if changes >= 1 => FinalVerdict::ChangesRequested,
        ConsensusRule::Strict if approvals == n => FinalVerdict::Approved,
        ConsensusRule::Majority if changes * 2 > n => FinalVerdict::ChangesRequested,
        ConsensusRule::Majority if approvals * 2 > n => FinalVerdict::Approved,
        _ => FinalVerdict::Commented,
    };

    let commit_state = if verdict == FinalVerdict::ChangesRequested {
        SwarmCommitState::Failure
    } else {
        SwarmCommitState::Success
    };

    let mut description = format!("⚖️ {} · {}/10", verdict.label(), combined);
    if rule == ConsensusRule::Advisory {
        if !dissenters.is_empty() {
            description.push_str(&format!(" · réserves : {}", names(&dissenters)));
        }
        description.push_str(" (consultatif)");
    } else if verdict == FinalVerdict::ChangesRequested {
        let label = if rule == ConsensusRule::Strict { "veto" } else { "majorité" };
        description.push_str(&format!(" · {label} : {}", names(&dissenters)));
    }

    ConsensusOutcome {
        verdict: Some(verdict),
        combined_score: Some(combined),
        commit_state,
        dissenters,
        description,
    }
}

fn names(agents: &[SwarmAgent]) -> String {
    agents.iter().map(|a| a.display_name()).collect::<Vec<_>>().join(", ")
}

// ── Tests ────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn report(verdict: AgentVerdict, score: f64, critical: bool) -> AgentReport {
        let findings = if critical {
            vec![Finding {
                severity: Severity::Critical,
                file_path: "src/calc.rs".into(),
                line: Some(42),
                message: "Division par zéro".into(),
                out_of_scope: false,
            }]
        } else {
            vec![]
        };
        AgentReport { verdict, score, summary: "ok".into(), findings }
    }

    fn voted(agent: SwarmAgent, verdict: AgentVerdict, score: f64) -> AgentResult {
        AgentResult::responded(agent, report(verdict, score, false))
    }

    use AgentVerdict::{Approve, Comment, RequestChanges};
    use SwarmAgent::{Oracle, Ronin, Sannin};

    // ── Consensus ──

    #[test]
    fn strict_single_veto_blocks() {
        let r = [voted(Sannin, Approve, 9.0), voted(Oracle, RequestChanges, 4.0), voted(Ronin, Approve, 8.0)];
        let o = compute_consensus(ConsensusRule::Strict, &r);
        assert_eq!(o.verdict, Some(FinalVerdict::ChangesRequested));
        assert_eq!(o.commit_state, SwarmCommitState::Failure);
        assert_eq!(o.dissenters, vec![Oracle]);
        assert_eq!(o.combined_score, Some(7));
        assert!(o.description.contains("veto : Oracle"));
    }

    #[test]
    fn strict_all_approve_is_approved() {
        let r = [voted(Sannin, Approve, 9.0), voted(Oracle, Approve, 8.0), voted(Ronin, Approve, 10.0)];
        let o = compute_consensus(ConsensusRule::Strict, &r);
        assert_eq!(o.verdict, Some(FinalVerdict::Approved));
        assert_eq!(o.commit_state, SwarmCommitState::Success);
    }

    #[test]
    fn strict_with_comment_is_commented() {
        let r = [voted(Sannin, Approve, 9.0), voted(Oracle, Comment, 7.0)];
        let o = compute_consensus(ConsensusRule::Strict, &r);
        assert_eq!(o.verdict, Some(FinalVerdict::Commented));
        assert_eq!(o.commit_state, SwarmCommitState::Success);
    }

    #[test]
    fn majority_two_thirds_blocks() {
        let r = [voted(Sannin, RequestChanges, 4.0), voted(Oracle, RequestChanges, 3.0), voted(Ronin, Approve, 9.0)];
        let o = compute_consensus(ConsensusRule::Majority, &r);
        assert_eq!(o.verdict, Some(FinalVerdict::ChangesRequested));
        assert!(o.description.contains("majorité"));
    }

    #[test]
    fn majority_single_dissent_passes() {
        let r = [voted(Sannin, RequestChanges, 4.0), voted(Oracle, Approve, 8.0), voted(Ronin, Approve, 9.0)];
        let o = compute_consensus(ConsensusRule::Majority, &r);
        assert_eq!(o.verdict, Some(FinalVerdict::Approved));
        assert_eq!(o.commit_state, SwarmCommitState::Success);
    }

    #[test]
    fn majority_tie_with_two_voters_is_commented() {
        let r = [voted(Sannin, RequestChanges, 4.0), voted(Oracle, Approve, 8.0)];
        let o = compute_consensus(ConsensusRule::Majority, &r);
        assert_eq!(o.verdict, Some(FinalVerdict::Commented));
    }

    #[test]
    fn advisory_never_fails() {
        let r = [voted(Sannin, RequestChanges, 2.0), voted(Oracle, RequestChanges, 1.0), voted(Ronin, RequestChanges, 3.0)];
        let o = compute_consensus(ConsensusRule::Advisory, &r);
        assert_eq!(o.verdict, Some(FinalVerdict::Commented));
        assert_eq!(o.commit_state, SwarmCommitState::Success);
        assert!(o.description.contains("consultatif"));
    }

    #[test]
    fn failed_and_skipped_agents_do_not_vote() {
        let r = [
            voted(Sannin, Approve, 8.0),
            AgentResult::failed(Oracle, "timeout"),
            AgentResult::skipped(Ronin, "🔒"),
        ];
        let o = compute_consensus(ConsensusRule::Strict, &r);
        assert_eq!(o.verdict, Some(FinalVerdict::Approved));
        assert_eq!(o.combined_score, Some(8));
    }

    #[test]
    fn no_voter_is_error() {
        let r = [AgentResult::failed(Sannin, "boom"), AgentResult::skipped(Oracle, "🔒")];
        let o = compute_consensus(ConsensusRule::Strict, &r);
        assert_eq!(o.verdict, None);
        assert_eq!(o.commit_state, SwarmCommitState::Error);
        assert_eq!(o.combined_score, None);
    }

    #[test]
    fn approve_with_critical_counts_as_veto() {
        let r = [AgentResult::responded(Oracle, report(Approve, 9.0, true))];
        assert_eq!(r[0].verdict, Some(RequestChanges));
        let o = compute_consensus(ConsensusRule::Strict, &r);
        assert_eq!(o.verdict, Some(FinalVerdict::ChangesRequested));
    }

    // ── Normalisation ──

    #[test]
    fn report_normalization_clamps_and_sorts() {
        let mut rep = report(Comment, 14.7, false);
        rep.findings = vec![
            Finding { severity: Severity::Suggestion, file_path: "a".into(), line: None, message: "s".into(), out_of_scope: false },
            Finding { severity: Severity::Critical, file_path: "b".into(), line: Some(1), message: "c".into(), out_of_scope: false },
        ];
        let n = rep.normalized();
        assert_eq!(n.score, 10.0);
        assert_eq!(n.findings[0].severity, Severity::Critical);
        assert_eq!(report(Comment, f64::NAN, false).normalized().score, 0.0);
    }

    #[test]
    fn findings_are_capped() {
        let mut rep = report(Comment, 5.0, false);
        rep.findings = (0..50)
            .map(|i| Finding { severity: Severity::Warning, file_path: "x".into(), line: Some(i), message: "m".into(), out_of_scope: false })
            .collect();
        assert_eq!(rep.normalized().findings.len(), MAX_FINDINGS_PER_AGENT);
    }

    #[test]
    fn agent_report_parses_contract_with_aliases() {
        let json = r#"{"verdict":"changes_requested","score":7,"summary":"s",
            "findings":[{"severity":"high","file_path":"src/a.rs","line":3,"message":"m"},
                        {"severity":"nit","message":"m2","line":null}]}"#;
        let rep: AgentReport = serde_json::from_str(json).unwrap();
        assert_eq!(rep.verdict, RequestChanges);
        assert_eq!(rep.findings[0].severity, Severity::Critical);
        assert_eq!(rep.findings[1].severity, Severity::Suggestion);
        assert_eq!(rep.findings[1].line, None);
    }

    // ── Configuration ──

    #[test]
    fn setting_resolution() {
        assert_eq!(SwarmSetting::Flag(true).resolve(), Some(SwarmConfig::default()));
        assert_eq!(SwarmSetting::Flag(false).resolve(), None);
        let disabled = SwarmConfig { enabled: false, ..SwarmConfig::default() };
        assert_eq!(SwarmSetting::Detailed(disabled).resolve(), None);
    }

    #[test]
    fn trigger_acceptance() {
        let on_mr = SwarmConfig::default();
        assert!(on_mr.accepts(SwarmTrigger::MrOpened));
        assert!(on_mr.accepts(SwarmTrigger::Push));
        assert!(on_mr.accepts(SwarmTrigger::Manual));
        assert!(!on_mr.accepts(SwarmTrigger::AfterStages));

        let after = SwarmConfig { auto_trigger: AutoTrigger::AfterStages, ..SwarmConfig::default() };
        assert!(after.accepts(SwarmTrigger::AfterStages));
        assert!(after.accepts(SwarmTrigger::Manual));
        assert!(!after.accepts(SwarmTrigger::MrOpened));
        assert!(!after.accepts(SwarmTrigger::Push));

        // Phase D6 — rattrapage `after_stages` uniquement sur `MrOpened`.
        assert!(after.accepts_when_pipeline_already_green(SwarmTrigger::MrOpened));
        assert!(!after.accepts_when_pipeline_already_green(SwarmTrigger::Push));
        assert!(!after.accepts_when_pipeline_already_green(SwarmTrigger::AfterStages));
        assert!(!after.accepts_when_pipeline_already_green(SwarmTrigger::Manual));
        assert!(!on_mr.accepts_when_pipeline_already_green(SwarmTrigger::MrOpened));
    }

    #[test]
    fn bot_identities_roundtrip() {
        for agent in SwarmAgent::ALL {
            assert_eq!(SwarmAgent::from_actor_id(&agent.actor_id()), Some(agent));
            assert!(agent.handle().starts_with("shinobi-"));
        }
        assert_eq!(SwarmAgent::from_actor_id(&Uuid::nil()), None);
    }

    #[test]
    fn swarm_request_roundtrip() {
        let req = SwarmRequest::for_mr(Uuid::new_v4(), Uuid::new_v4(), SwarmTrigger::Manual);
        assert!(req.force);
        let json = serde_json::to_string(&req).unwrap();
        assert!(json.contains("\"trigger\":\"manual\""));
        let back: SwarmRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back, req);
        assert!(!SwarmRequest::for_mr(Uuid::nil(), Uuid::nil(), SwarmTrigger::MrOpened).force);
    }

    #[test]
    fn enums_sql_roundtrip() {
        for s in ["queued", "running", "completed", "failed", "skipped"] {
            assert_eq!(SwarmRunStatus::from_sql(s).unwrap().as_str(), s);
        }
        for s in ["approved", "changes_requested", "commented"] {
            assert_eq!(FinalVerdict::from_sql(s).unwrap().as_str(), s);
        }
        for s in ["strict", "majority", "advisory"] {
            assert_eq!(ConsensusRule::from_sql(s).unwrap().as_str(), s);
        }
        for s in ["mr_opened", "push", "after_stages", "manual"] {
            assert_eq!(SwarmTrigger::from_sql(s).unwrap().as_str(), s);
        }
    }
}
