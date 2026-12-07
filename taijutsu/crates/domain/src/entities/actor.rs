//! Entité Actor — Représente un acteur du système SHINOBI.
//!
//! Un Actor est l'unité d'identité fondamentale de la Forge Sociale.
//! Il peut être un développeur humain, un agent IA autonome (Tensai, Oracle,
//! OpenHands, Devin...) ou le système lui-même.
//!
//! ## Alignement ActivityPub (Phase 10C)
//! Le concept d'Actor est aligné nativement sur le protocole W3C ActivityPub :
//! - `Human` → ActivityPub `Person`
//! - `AiAgent` → ActivityPub `Service` / `Application`
//! - `System` → ActivityPub `Service` (instance-level)
//!
//! ## Namespace Universel
//! Le `handle` est unique tous types confondus. Un agent IA `@oracle`
//! et un humain ne peuvent pas partager le même handle — protection
//! contre les attaques par usurpation d'identité IA.
//!
//! ## Constantes Fantômes
//! `SYSTEM_ACTOR_ID` et `DEFAULT_REPO_ID` sont des UUIDs déterministes
//! utilisés dans la migration SQL pour rattacher les données MVP existantes.
//! Ils DOIVENT rester synchronisés avec `006_actors_repositories.sql`.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::errors::DomainError;

// ── Noms Réservés (Phase 25 — Bouclier Anti-Usurpation) ──────────────

/// Handles réservés par le système SHINOBI.
/// Aucun bot (ni humain) ne peut créer un compte avec ces noms.
/// Protège contre l'usurpation d'identité des agents système internes.
pub const RESERVED_HANDLES: &[&str] = &[
    "system", "admin", "root", "shinobi",
    "oracle", "sensei", "tensai",
    "bot", "api", "app", "service",
    "github", "gitlab", "bitbucket",
    "help", "support", "info", "contact",
    "null", "undefined", "none", "anonymous",
    "moderator", "mod", "staff",
    // Phase 27-pre — Élargissement du bouclier
    "noreply", "security", "administrator",
    "abuse", "postmaster", "webmaster",
    // Phase 43 — Les juges du Tribunal (Swarm)
    "sannin", "ronin",
];

/// Vérifie si un handle est réservé par le système.
pub fn is_reserved_handle(handle: &str) -> bool {
    RESERVED_HANDLES.contains(&handle.to_lowercase().as_str())
}

// ── Constantes Fantômes (synchronisées avec migration 006) ────────────

/// UUID déterministe de l'acteur système SHINOBI.
/// Propriétaire du dépôt par défaut et rattachement des opérations MVP.
///
/// Valeur : `00000000-0000-0000-0000-000000000001`
///
/// ⚠️ DOIT correspondre à la valeur dans `migrations/006_actors_repositories.sql`.
pub const SYSTEM_ACTOR_ID: Uuid = Uuid::from_bytes([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);

/// Handle déterministe du Service Account Sensei (Phase 41 — Kage Bunshin).
///
/// Utilisé comme auteur des MR automatiques d'auto-healing.
/// Le bot est créé à la demande lors du premier heal réussi
/// (via `find_by_handle` + `create` si absent).
///
/// Vegapunk Tweak #11 : identité du clone.
pub const SENSEI_ACTOR_HANDLE: &str = "shinobi-sensei-bot";

// ── Phase 43 — Les 3 Juges du Swarm (synchronisés avec migration 035) ──

/// 📜 Sannin — Architecture & Clean Code. `00000000-0000-0000-0000-00000000a001`
pub const SANNIN_BOT_ID: Uuid =
    Uuid::from_bytes([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xa0, 0x01]);
/// 🔍 Oracle — Sécurité & Robustesse. `00000000-0000-0000-0000-00000000a002`
pub const ORACLE_BOT_ID: Uuid =
    Uuid::from_bytes([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xa0, 0x02]);
/// 😈 Ronin — Tests, Chaos & Edge-Cases. `00000000-0000-0000-0000-00000000a003`
pub const RONIN_BOT_ID: Uuid =
    Uuid::from_bytes([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xa0, 0x03]);

pub const SANNIN_BOT_HANDLE: &str = "shinobi-sannin-bot";
pub const ORACLE_BOT_HANDLE: &str = "shinobi-oracle-bot";
pub const RONIN_BOT_HANDLE: &str = "shinobi-ronin-bot";

/// UUID déterministe du dépôt par défaut.
/// Les opérations MVP existantes y sont rattachées lors de la migration.
///
/// Valeur : `00000000-0000-0000-0000-000000000002`
///
/// ⚠️ DOIT correspondre à la valeur dans `migrations/006_actors_repositories.sql`.
pub const DEFAULT_REPO_ID: Uuid = Uuid::from_bytes([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2]);

// ── Type d'Acteur ─────────────────────────────────────────────────────

/// Type d'un acteur dans le système SHINOBI.
///
/// Détermine les capacités d'authentification et les workflows disponibles.
/// Un `AiAgent` peut posséder des dépôts, forker, et soumettre des opérations
/// au même titre qu'un `Human` — citoyens de première classe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorType {
    /// Développeur humain — s'authentifie via email/password, OAuth, Passkeys.
    Human,
    /// Agent IA autonome — s'authentifie via API Key, mTLS, JWT signé.
    /// Exemples : Tensai, Oracle, OpenHands, Devin.
    AiAgent,
    /// Acteur système interne — pas d'authentification externe.
    /// Utilisé pour les opérations de migration et le dépôt par défaut.
    System,
}

impl ActorType {
    /// Représentation SQL compatible avec le type ENUM PostgreSQL.
    pub fn as_sql_str(&self) -> &'static str {
        match self {
            ActorType::Human => "human",
            ActorType::AiAgent => "ai_agent",
            ActorType::System => "system",
        }
    }

    /// Parse depuis une chaîne SQL.
    pub fn from_sql_str(s: &str) -> Option<Self> {
        match s {
            "human" => Some(ActorType::Human),
            "ai_agent" => Some(ActorType::AiAgent),
            "system" => Some(ActorType::System),
            _ => None,
        }
    }
}

impl std::fmt::Display for ActorType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_sql_str())
    }
}

// ── Entité Actor ──────────────────────────────────────────────────────

/// Acteur du système — humain, agent IA, ou système.
///
/// Remplace l'ancienne entité `User` avec un modèle Actor-first
/// aligné sur le protocole W3C ActivityPub.
///
/// ## Citoyens de Première Classe
/// Un `AiAgent` possède les mêmes droits qu'un `Human` :
/// - Créer et posséder des dépôts
/// - Soumettre des opérations (commits)
/// - Forker des dépôts d'autres acteurs
/// - Recevoir des opérations (Pull Requests)
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Actor {
    /// Identifiant unique.
    pub id: Uuid,

    /// Handle unique universel (ex: "@tensai", "@oracle", "@dev-alice").
    /// Namespace partagé entre tous les types d'acteurs — empêche
    /// l'usurpation d'identité cross-type.
    pub handle: String,

    /// Nom d'affichage lisible.
    pub display_name: String,

    /// Type d'acteur (Human, AiAgent, System).
    pub actor_type: ActorType,

    /// URL de l'avatar (optionnel).
    pub avatar_url: Option<String>,

    /// Adresse email (optionnel — humains uniquement, login Phase 19A).
    pub email: Option<String>,

    /// Biographie / description (optionnel).
    pub bio: Option<String>,

    /// Identifiant GitHub (OAuth Phase 20). Immuable, unique.
    pub github_id: Option<i64>,

    /// Token OAuth GitHub en clair (Phase 20B — Le Clonage Massif).
    /// Mis à jour à chaque login OAuth. Permet les appels API GitHub
    /// authentifiés (lister les repos de l'utilisateur, etc.).
    pub github_token: Option<String>,

    /// Identifiant du créateur humain (Phase 25 — Service Accounts).
    /// Non-null uniquement pour les `AiAgent`. Établit la lignée
    /// bot → humain pour l'héritage RBAC dynamique et la facturation.
    pub parent_id: Option<Uuid>,

    /// Date de création du compte.
    pub created_at: DateTime<Utc>,
}

impl Actor {
    /// Construit un nouvel acteur.
    pub fn new(
        handle: impl Into<String>,
        display_name: impl Into<String>,
        actor_type: ActorType,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            handle: handle.into(),
            display_name: display_name.into(),
            actor_type,
            avatar_url: None,
            email: None,
            bio: None,
            github_id: None,
            github_token: None,
            parent_id: None,
            created_at: Utc::now(),
        }
    }

    /// Construit un nouvel acteur de type Service Account (AI Agent).
    ///
    /// Phase 25 — Le bot hérite des droits de son parent humain.
    /// Le `parent_id` est obligatoire et doit pointer vers un acteur Human.
    pub fn new_service_account(
        handle: impl Into<String>,
        display_name: impl Into<String>,
        parent_id: Uuid,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            handle: handle.into(),
            display_name: display_name.into(),
            actor_type: ActorType::AiAgent,
            avatar_url: None,
            email: None,
            bio: None,
            github_id: None,
            github_token: None,
            parent_id: Some(parent_id),
            created_at: Utc::now(),
        }
    }

    /// Vérifie si cet acteur est le système SHINOBI.
    pub fn is_system(&self) -> bool {
        self.id == SYSTEM_ACTOR_ID
    }

    /// Vérifie si cet acteur est un agent IA.
    pub fn is_ai(&self) -> bool {
        self.actor_type == ActorType::AiAgent
    }

    /// Vérifie si cet acteur est un humain.
    pub fn is_human(&self) -> bool {
        self.actor_type == ActorType::Human
    }
}

/// Longueur maximale d'un handle de Service Account préfixé (`{parent}-{nom}`, Phase D9-fix).
pub const MAX_BOT_HANDLE_LEN: usize = 64;

/// Valide un nom court de bot (1..=39 car., `[a-z0-9-_]`, sans tiret en bordure).
pub fn validate_bot_name(name: &str) -> Result<(), DomainError> {
    if name.is_empty() || name.len() > 39 {
        return Err(DomainError::BusinessRule(
            "Le nom du bot doit contenir entre 1 et 39 caractères".to_string(),
        ));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    {
        return Err(DomainError::BusinessRule(
            "Le nom du bot ne peut contenir que des lettres minuscules, chiffres, tirets et underscores"
                .to_string(),
        ));
    }
    if name.starts_with('-') || name.ends_with('-') {
        return Err(DomainError::BusinessRule(
            "Le nom du bot ne peut pas commencer ou finir par un tiret".to_string(),
        ));
    }
    Ok(())
}

/// Phase D9-fix — Construit le handle global unique d'un Service Account scopé
/// par son créateur humain : `{parent_handle}-{nom}`.
///
/// - Deux comptes distincts peuvent créer chacun un bot `ci-bot` sans collision
///   (`@naruto-ci-bot` vs `@ymclash-ci-bot`) ;
/// - Un tiers ne peut plus squatter le préfixe d'un autre humain (`@ymclash`
///   saisissant `naruto-ci-bot` obtient `@ymclash-naruto-ci-bot`) ;
/// - Compatibilité API : si le créateur passe déjà `{parent}-{nom}`, le préfixe
///   n'est pas doublé (`naruto-ci-bot` reste `naruto-ci-bot`).
pub fn scope_service_account_handle(
    parent_handle: &str,
    raw_name: &str,
) -> Result<String, DomainError> {
    validate_bot_name(raw_name)?;

    let prefix = format!("{}-", parent_handle.to_ascii_lowercase());
    let short_name = match raw_name.strip_prefix(&prefix) {
        Some(rest) if !rest.is_empty() && !rest.starts_with('-') => rest,
        _ => raw_name,
    };

    let scoped = format!("{prefix}{short_name}");
    if scoped.len() > MAX_BOT_HANDLE_LEN {
        return Err(DomainError::BusinessRule(format!(
            "Le handle complet '{scoped}' dépasse la limite de {MAX_BOT_HANDLE_LEN} caractères"
        )));
    }
    if is_reserved_handle(&scoped) {
        return Err(DomainError::BusinessRule(format!(
            "Le handle '{scoped}' est réservé par le système SHINOBI et ne peut pas être utilisé"
        )));
    }
    Ok(scoped)
}

// ── Phase D9 — Héritage RBAC plafonné des Service Accounts ────────────

/// Calcule le rôle effectif d'un acteur sur un dépôt (Phase D9).
///
/// Règles pures :
/// 1. Un rôle **direct** (table `collaborators` ou `owner_id`) prime toujours —
///    y compris un rôle `viewer` explicitement attribué à un bot (session Fellow),
///    qui **restreint** alors ses droits plutôt que d'hériter du parent.
/// 2. Sans rôle direct, un Service Account (`is_ai_agent == true`) hérite du rôle
///    de son parent humain, **plafonné à `contributor`** : un agent IA n'hérite
///    jamais du rôle `owner` (ni `maintainer`) pour préserver l'inviolabilité des
///    Merge Guards, Settings et protections de branche (Phase D2).
/// 3. Un parent `viewer` transmet `viewer` (lecture seule sur dépôt privé).
pub fn effective_repo_role<'a>(
    direct_role: Option<&'a str>,
    is_ai_agent: bool,
    parent_role: Option<&str>,
) -> Option<&'a str> {
    if direct_role.is_some() {
        return direct_role;
    }
    if !is_ai_agent {
        return None;
    }
    match parent_role {
        Some("owner" | "maintainer" | "contributor") => Some("contributor"),
        Some("viewer") => Some("viewer"),
        _ => None,
    }
}

/// Phase D9 — Garde de lecture sur un dépôt (public, ou acteur avec un rôle effectif).
pub fn check_repo_read_access(
    is_public: bool,
    effective_role: Option<&str>,
) -> Result<(), DomainError> {
    if is_public || effective_role.is_some() {
        Ok(())
    } else {
        Err(DomainError::Forbidden(
            "Accès refusé : ce dépôt est privé".to_string(),
        ))
    }
}

// ── Tests unitaires ───────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_actor_new_generates_unique_id() {
        let a1 = Actor::new("alice", "Alice", ActorType::Human);
        let a2 = Actor::new("bob", "Bob", ActorType::Human);
        assert_ne!(a1.id, a2.id);
    }

    #[test]
    fn test_actor_type_human() {
        let actor = Actor::new("alice", "Alice Dev", ActorType::Human);
        assert!(actor.is_human());
        assert!(!actor.is_ai());
        assert!(!actor.is_system());
    }

    #[test]
    fn test_actor_type_ai_agent() {
        let actor = Actor::new("tensai", "Tensai Agent", ActorType::AiAgent);
        assert!(actor.is_ai());
        assert!(!actor.is_human());
        assert!(!actor.is_system());
    }

    #[test]
    fn test_actor_type_system() {
        let mut actor = Actor::new("system", "SHINOBI System", ActorType::System);
        actor.id = SYSTEM_ACTOR_ID;
        assert!(actor.is_system());
        assert!(!actor.is_human());
        assert!(!actor.is_ai());
    }

    #[test]
    fn test_system_actor_id_constant() {
        assert_eq!(
            SYSTEM_ACTOR_ID.to_string(),
            "00000000-0000-0000-0000-000000000001"
        );
    }

    #[test]
    fn test_default_repo_id_constant() {
        assert_eq!(
            DEFAULT_REPO_ID.to_string(),
            "00000000-0000-0000-0000-000000000002"
        );
    }

    #[test]
    fn test_actor_type_sql_roundtrip() {
        for actor_type in [ActorType::Human, ActorType::AiAgent, ActorType::System] {
            let sql = actor_type.as_sql_str();
            let parsed = ActorType::from_sql_str(sql).unwrap();
            assert_eq!(actor_type, parsed);
        }
    }

    #[test]
    fn test_actor_serde_roundtrip() {
        let actor = Actor::new("oracle-test", "Oracle Reviewer", ActorType::AiAgent);
        let json = serde_json::to_string(&actor).unwrap();
        let deserialized: Actor = serde_json::from_str(&json).unwrap();
        assert_eq!(actor, deserialized);
    }

    #[test]
    fn test_actor_type_serde_snake_case() {
        let json = serde_json::to_string(&ActorType::AiAgent).unwrap();
        assert_eq!(json, "\"ai_agent\"");
    }

    // ── Phase 25 — Service Accounts ──────────────────────

    #[test]
    fn test_new_service_account() {
        let parent_id = Uuid::new_v4();
        let bot = Actor::new_service_account("ymclash-oracle-bot", "Oracle Bot", parent_id);
        assert!(bot.is_ai());
        assert!(!bot.is_human());
        assert_eq!(bot.parent_id, Some(parent_id));
        assert_eq!(bot.handle, "ymclash-oracle-bot");
    }

    #[test]
    fn test_regular_actor_has_no_parent() {
        let actor = Actor::new("alice", "Alice", ActorType::Human);
        assert_eq!(actor.parent_id, None);
    }

    #[test]
    fn test_reserved_handles() {
        assert!(is_reserved_handle("system"));
        assert!(is_reserved_handle("ORACLE"));
        assert!(is_reserved_handle("Sensei"));
        assert!(is_reserved_handle("admin"));
        assert!(!is_reserved_handle("alice"));
        assert!(!is_reserved_handle("ymclash-oracle-bot"));
    }

    // ── Phase D9 — Héritage RBAC plafonné & lecture privée ──

    #[test]
    fn effective_role_direct_always_wins() {
        assert_eq!(effective_repo_role(Some("owner"), false, None), Some("owner"));
        // Bot explicitement restreint en viewer (Fellow) : ne doit PAS hériter de son parent owner
        assert_eq!(
            effective_repo_role(Some("viewer"), true, Some("owner")),
            Some("viewer")
        );
        // Bot explicitement collaborateur sur le dépôt d'un tiers
        assert_eq!(
            effective_repo_role(Some("contributor"), true, None),
            Some("contributor")
        );
    }

    #[test]
    fn effective_role_service_account_inherits_capped_to_contributor() {
        assert_eq!(
            effective_repo_role(None, true, Some("owner")),
            Some("contributor")
        );
        assert_eq!(
            effective_repo_role(None, true, Some("maintainer")),
            Some("contributor")
        );
        assert_eq!(
            effective_repo_role(None, true, Some("contributor")),
            Some("contributor")
        );
        assert_eq!(
            effective_repo_role(None, true, Some("viewer")),
            Some("viewer")
        );
        assert_eq!(effective_repo_role(None, true, None), None);
        assert_eq!(effective_repo_role(None, true, Some("unknown")), None);
    }

    #[test]
    fn effective_role_human_never_inherits() {
        assert_eq!(effective_repo_role(None, false, Some("owner")), None);
    }

    #[test]
    fn read_access_allows_public_and_any_role_denies_stranger_on_private() {
        assert!(check_repo_read_access(true, None).is_ok());
        assert!(check_repo_read_access(false, Some("viewer")).is_ok());
        assert!(check_repo_read_access(false, Some("contributor")).is_ok());
        assert!(matches!(
            check_repo_read_access(false, None),
            Err(DomainError::Forbidden(_))
        ));
    }

    // ── Phase D9-fix — Handles de Service Accounts scopés par parent ──

    #[test]
    fn scope_service_account_isolates_accounts_and_prevents_squatting() {
        assert_eq!(
            scope_service_account_handle("naruto", "ci-bot").unwrap(),
            "naruto-ci-bot"
        );
        assert_eq!(
            scope_service_account_handle("ymclash", "ci-bot").unwrap(),
            "ymclash-ci-bot"
        );
        // Un autre compte qui tente "naruto-ci-bot" reste confiné à son propre préfixe
        assert_eq!(
            scope_service_account_handle("ymclash", "naruto-ci-bot").unwrap(),
            "ymclash-naruto-ci-bot"
        );
        // Compatibilité API : le créateur qui passe déjà son préfixe ne le double pas
        assert_eq!(
            scope_service_account_handle("naruto", "naruto-ci-bot").unwrap(),
            "naruto-ci-bot"
        );
        // Nom court identique au parent → naruto-naruto (valide, sans strip abusif)
        assert_eq!(
            scope_service_account_handle("naruto", "naruto").unwrap(),
            "naruto-naruto"
        );
    }

    #[test]
    fn scope_service_account_rejects_invalid_names_and_overflow() {
        for bad in ["", "-bad", "bad-", "BAD", "has space", "a.b"] {
            assert!(scope_service_account_handle("naruto", bad).is_err());
        }
        let long_parent = "a".repeat(35);
        let long_bot = "b".repeat(35);
        assert!(scope_service_account_handle(&long_parent, &long_bot).is_err());
    }
}
