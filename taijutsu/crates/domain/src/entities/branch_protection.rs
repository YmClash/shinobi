//! Entité BranchProtection — Phase D2 (Protection de branche au push) 🔒
//!
//! Les Merge Guards (Phase 43-D) ne protègent que le **merge** d'une MR : un
//! push direct sur `main` les contournait. Cette politique **pure** décide, à
//! partir des refs poussées (lignes pkt-line `old new ref`), si une poussée
//! est autorisée — **avant** toute écriture dans le store.
//!
//! ## Règles (V1)
//! - Motifs par dépôt : nom exact (`main`) ou préfixe `release/*`.
//! - **Suppression** d'une branche protégée : toujours refusée (owner compris).
//! - **Owner** : autorisé si `owner_can_push` (défaut), contournement **tracé**.
//! - **Agent IA** : jamais de contournement, même si son parent est l'owner —
//!   le code IA passe par une MR (Merge Guards + Swarm).
//! - **Collaborateur** : refusé → ouvrir une MR.
//! - **Atomique** : si une ref est refusée, toute la poussée l'est (le PACK
//!   est commun, pas de demi-push).
//! - Les tags (`refs/tags/*`) et autres refs ne sont pas concernés (V1).
//!
//! Le point d'application (Git HTTP aujourd'hui, SSH / édition web demain)
//! ne fait qu'appeler [`authorize_branch_push`] : la porte reste verrouillée
//! partout.

use serde::{Deserialize, Serialize};

use crate::entities::pipeline::normalize_branch;
use crate::errors::DomainError;

/// SHA « nul » de Git (création / suppression de ref).
pub const ZERO_SHA: &str = "0000000000000000000000000000000000000000";
/// Nombre maximal de motifs de branches protégées par dépôt.
pub const MAX_PROTECTED_PATTERNS: usize = 20;
/// Longueur maximale d'un motif.
pub const MAX_PATTERN_LEN: usize = 100;

// ── Règles ────────────────────────────────────────────────────────────

/// Règles de protection de branche d'un dépôt (colonnes `repositories`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchProtectionRules {
    /// Motifs protégés, normalisés (sans `refs/heads/`) : `main`, `release/*`.
    #[serde(default)]
    pub patterns: Vec<String>,
    /// L'owner peut-il pousser directement (contournement tracé) ?
    #[serde(default = "default_true")]
    pub owner_can_push: bool,
}

fn default_true() -> bool {
    true
}

impl Default for BranchProtectionRules {
    fn default() -> Self {
        Self {
            patterns: Vec::new(),
            owner_can_push: true,
        }
    }
}

impl BranchProtectionRules {
    /// Au moins une branche protégée ?
    pub fn is_active(&self) -> bool {
        !self.patterns.is_empty()
    }

    /// La branche (nom court ou `refs/heads/…`) est-elle protégée ?
    pub fn protects(&self, branch: &str) -> bool {
        let branch = normalize_branch(branch);
        self.patterns.iter().any(|p| pattern_matches(p, branch))
    }
}

/// `main` = exact ; `release/*` = tout ce qui commence par `release/`.
fn pattern_matches(pattern: &str, branch: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => branch.starts_with(prefix) && branch.len() > prefix.len(),
        None => pattern == branch,
    }
}

/// Normalise et valide des motifs saisis par l'owner.
///
/// - retire `refs/heads/` et les espaces, dédoublonne, conserve l'ordre ;
/// - `*` uniquement en suffixe (`release/*`), jamais seul ;
/// - pas d'espace ni de `..`, longueur et nombre bornés.
pub fn sanitize_patterns(raw: &[String]) -> Result<Vec<String>, DomainError> {
    let mut out: Vec<String> = Vec::new();
    for p in raw {
        let p = normalize_branch(p.trim()).trim().to_string();
        if p.is_empty() {
            continue;
        }
        let invalid = |why: &str| {
            DomainError::BusinessRule(format!("Motif de branche invalide `{p}` : {why}"))
        };
        if p.len() > MAX_PATTERN_LEN {
            return Err(invalid("trop long"));
        }
        if p == "*" {
            return Err(invalid("`*` seul protégerait toutes les branches"));
        }
        if p.chars().any(char::is_whitespace) || p.contains("..") {
            return Err(invalid("espaces et `..` interdits"));
        }
        if p.trim_end_matches('*').contains('*') || p.ends_with("**") {
            return Err(invalid(
                "`*` n'est autorisé qu'en suffixe (ex. `release/*`)",
            ));
        }
        if !out.contains(&p) {
            out.push(p);
        }
    }
    if out.len() > MAX_PROTECTED_PATTERNS {
        return Err(DomainError::BusinessRule(format!(
            "Au plus {MAX_PROTECTED_PATTERNS} motifs de branches protégées"
        )));
    }
    Ok(out)
}

// ── Refs poussées ─────────────────────────────────────────────────────

/// Nature d'une mise à jour de ref.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefUpdateKind {
    Create,
    Update,
    Delete,
}

/// Mise à jour de ref annoncée par le client (`old new ref`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefUpdate {
    pub ref_name: String,
    pub old_sha: String,
    pub new_sha: String,
}

impl RefUpdate {
    pub fn new(
        ref_name: impl Into<String>,
        old_sha: impl Into<String>,
        new_sha: impl Into<String>,
    ) -> Self {
        Self {
            ref_name: ref_name.into(),
            old_sha: old_sha.into(),
            new_sha: new_sha.into(),
        }
    }

    pub fn kind(&self) -> RefUpdateKind {
        if is_zero(&self.new_sha) {
            RefUpdateKind::Delete
        } else if is_zero(&self.old_sha) {
            RefUpdateKind::Create
        } else {
            RefUpdateKind::Update
        }
    }

    /// Nom court de la branche (`None` pour les tags et autres refs).
    pub fn branch(&self) -> Option<&str> {
        self.ref_name.strip_prefix("refs/heads/")
    }
}

fn is_zero(sha: &str) -> bool {
    !sha.is_empty() && sha.chars().all(|c| c == '0')
}

// ── Décision ──────────────────────────────────────────────────────────

/// Qui pousse ?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PusherKind {
    /// Propriétaire humain du dépôt.
    Owner,
    /// Collaborateur humain.
    Collaborator,
    /// Agent IA (PAT d'agent) — jamais de contournement.
    AiAgent,
}

/// Ref refusée et motif lisible (renvoyé au client Git).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefRejection {
    pub ref_name: String,
    pub reason: String,
}

/// Décision sur une poussée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushDecision {
    /// Aucune branche protégée touchée.
    Allowed,
    /// L'owner pousse sur une branche protégée : autorisé, à tracer.
    AllowedWithBypass { bypassed: Vec<RefUpdate> },
    /// Poussée refusée en bloc (`rejections` : refs protégées en cause).
    Rejected { rejections: Vec<RefRejection> },
}

impl PushDecision {
    pub fn is_rejected(&self) -> bool {
        matches!(self, Self::Rejected { .. })
    }
}

/// Phase D2 — Décide si une poussée est autorisée (fonction **pure**).
pub fn authorize_branch_push(
    rules: &BranchProtectionRules,
    pusher: PusherKind,
    updates: &[RefUpdate],
) -> PushDecision {
    if !rules.is_active() {
        return PushDecision::Allowed;
    }

    let mut bypassed = Vec::new();
    let mut rejections = Vec::new();

    for u in updates {
        let Some(branch) = u.branch() else { continue };
        if !rules.protects(branch) {
            continue;
        }
        let refusal = match (u.kind(), pusher) {
            (RefUpdateKind::Delete, _) => Some(format!(
                "`{branch}` est protégée : sa suppression est interdite"
            )),
            (_, PusherKind::Owner) if rules.owner_can_push => None,
            (_, PusherKind::Owner) => Some(format!(
                "`{branch}` est protégée et le push direct est désactivé : poussez une branche et ouvrez une MR"
            )),
            (_, PusherKind::AiAgent) => Some(format!(
                "`{branch}` est protégée : un agent IA doit passer par une Merge Request"
            )),
            (_, PusherKind::Collaborator) => Some(format!(
                "`{branch}` est protégée : poussez une branche et ouvrez une Merge Request"
            )),
        };
        match refusal {
            Some(reason) => rejections.push(RefRejection {
                ref_name: u.ref_name.clone(),
                reason,
            }),
            None => bypassed.push(u.clone()),
        }
    }

    if !rejections.is_empty() {
        PushDecision::Rejected { rejections }
    } else if !bypassed.is_empty() {
        PushDecision::AllowedWithBypass { bypassed }
    } else {
        PushDecision::Allowed
    }
}

// ── Traçabilité ───────────────────────────────────────────────────────

/// Contournement effectif d'une protection par l'owner (journal
/// `repo_audit_events`, type `branch_protection_bypass`, migration 038).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchProtectionBypass {
    pub id: uuid::Uuid,
    pub repository_id: uuid::Uuid,
    pub actor_id: uuid::Uuid,
    pub ref_name: String,
    pub old_sha: String,
    pub new_sha: String,
    pub kind: RefUpdateKind,
    /// `Some(true)` = non fast-forward (force-push) détecté après réception ;
    /// `None` = indéterminable (création, erreur de lecture).
    pub forced: Option<bool>,
    pub created_at: chrono::DateTime<chrono::Utc>,
}

impl RefUpdateKind {
    pub fn as_sql_str(&self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Update => "update",
            Self::Delete => "delete",
        }
    }
}

// ── Tests ─────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "1111111111111111111111111111111111111111";
    const B: &str = "2222222222222222222222222222222222222222";

    fn rules(patterns: &[&str], owner_can_push: bool) -> BranchProtectionRules {
        BranchProtectionRules {
            patterns: patterns.iter().map(|s| s.to_string()).collect(),
            owner_can_push,
        }
    }
    fn update(r: &str) -> RefUpdate {
        RefUpdate::new(r, A, B)
    }

    #[test]
    fn no_rule_allows_everything() {
        let d = authorize_branch_push(
            &BranchProtectionRules::default(),
            PusherKind::AiAgent,
            &[update("refs/heads/main")],
        );
        assert_eq!(d, PushDecision::Allowed);
    }

    #[test]
    fn ref_kinds() {
        assert_eq!(
            RefUpdate::new("refs/heads/x", ZERO_SHA, B).kind(),
            RefUpdateKind::Create
        );
        assert_eq!(
            RefUpdate::new("refs/heads/x", A, ZERO_SHA).kind(),
            RefUpdateKind::Delete
        );
        assert_eq!(update("refs/heads/x").kind(), RefUpdateKind::Update);
    }

    #[test]
    fn collaborator_and_ai_agent_are_rejected_on_protected_branch() {
        let r = rules(&["main"], true);
        for pusher in [PusherKind::Collaborator, PusherKind::AiAgent] {
            let d = authorize_branch_push(&r, pusher, &[update("refs/heads/main")]);
            assert!(d.is_rejected(), "{pusher:?}");
        }
        let PushDecision::Rejected { rejections } =
            authorize_branch_push(&r, PusherKind::AiAgent, &[update("refs/heads/main")])
        else {
            unreachable!()
        };
        assert!(rejections[0].reason.contains("agent IA"));
    }

    #[test]
    fn owner_bypass_is_reported_or_refused_when_disabled() {
        let d = authorize_branch_push(
            &rules(&["main"], true),
            PusherKind::Owner,
            &[update("refs/heads/main")],
        );
        assert_eq!(
            d,
            PushDecision::AllowedWithBypass {
                bypassed: vec![update("refs/heads/main")]
            }
        );
        let d = authorize_branch_push(
            &rules(&["main"], false),
            PusherKind::Owner,
            &[update("refs/heads/main")],
        );
        assert!(d.is_rejected());
    }

    #[test]
    fn deleting_a_protected_branch_is_refused_even_for_owner() {
        let del = RefUpdate::new("refs/heads/main", A, ZERO_SHA);
        let d = authorize_branch_push(&rules(&["main"], true), PusherKind::Owner, &[del]);
        let PushDecision::Rejected { rejections } = d else {
            panic!("attendu Rejected")
        };
        assert!(rejections[0].reason.contains("suppression"));
    }

    #[test]
    fn creating_a_protected_branch_counts_as_push() {
        let create = RefUpdate::new("refs/heads/release/1.0", ZERO_SHA, B);
        assert!(
            authorize_branch_push(
                &rules(&["release/*"], true),
                PusherKind::Collaborator,
                &[create]
            )
            .is_rejected()
        );
    }

    #[test]
    fn unprotected_branches_and_tags_pass() {
        let r = rules(&["main", "release/*"], false);
        let d = authorize_branch_push(
            &r,
            PusherKind::AiAgent,
            &[
                update("refs/heads/feature/x"),
                update("refs/tags/v1.0"),
                update("refs/heads/release"),
            ],
        );
        assert_eq!(d, PushDecision::Allowed);
    }

    #[test]
    fn push_is_atomic_when_one_ref_is_refused() {
        let d = authorize_branch_push(
            &rules(&["main"], true),
            PusherKind::Collaborator,
            &[update("refs/heads/feature/x"), update("refs/heads/main")],
        );
        let PushDecision::Rejected { rejections } = d else {
            panic!("attendu Rejected")
        };
        assert_eq!(rejections.len(), 1);
        assert_eq!(rejections[0].ref_name, "refs/heads/main");
    }

    #[test]
    fn non_branch_refs_never_collide_with_patterns() {
        // Piège : `refs/tags/main` ou `refs/notes/*` ne doivent jamais matcher `main`.
        let r = rules(&["main", "release/*"], false);
        for other in [
            "refs/tags/main",
            "refs/notes/main",
            "refs/remotes/origin/main",
            "main",
            "refs/tags/release/1.0",
        ] {
            let d = authorize_branch_push(&r, PusherKind::AiAgent, &[update(other)]);
            assert_eq!(d, PushDecision::Allowed, "{other}");
        }
        assert_eq!(update("refs/tags/main").branch(), None);
    }

    #[test]
    fn wildcard_matches_prefix_only() {
        let r = rules(&["release/*"], true);
        assert!(r.protects("release/1.0"));
        assert!(r.protects("refs/heads/release/2.x/rc"));
        assert!(!r.protects("release"));
        assert!(!r.protects("release/"));
        assert!(!r.protects("prerelease/1.0"));
    }

    #[test]
    fn sanitize_normalizes_and_validates() {
        let ok = sanitize_patterns(&[
            " refs/heads/main ".into(),
            "main".into(),
            "release/*".into(),
            "".into(),
        ])
        .unwrap();
        assert_eq!(ok, vec!["main".to_string(), "release/*".to_string()]);
        for bad in ["*", "a b", "x/../y", "re*lease", "release/**"] {
            assert!(sanitize_patterns(&[bad.to_string()]).is_err(), "{bad}");
        }
        let many: Vec<String> = (0..=MAX_PROTECTED_PATTERNS)
            .map(|i| format!("b{i}"))
            .collect();
        assert!(sanitize_patterns(&many).is_err());
    }

    #[test]
    fn rules_serde_defaults() {
        let r: BranchProtectionRules = serde_json::from_str("{}").unwrap();
        assert_eq!(r, BranchProtectionRules::default());
        assert!(r.owner_can_push);
    }
}
