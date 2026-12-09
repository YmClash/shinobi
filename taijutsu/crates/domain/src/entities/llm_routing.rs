//! Routage LLM par dépôt — Phase 42-pre V2 🧠🔌
//!
//! Entités pures du routage LLM (remis au niveau domaine pour être partagés
//! entre `Repository`, les use cases, `LlmRegistry` et l'API REST).
//!
//! ## Règles métier
//! - **Hiérarchie de résolution** : surcharge par tâche (`oracle`, `sensei`,
//!   `kage_bunshin`, `sannin`, `ronin`) > surcharge globale du dépôt (`default`)
//!   > route globale du serveur (`LLM_ROUTE_*`).
//! - **Inviolabilité du Privacy Shield** : ce routage ne choisit que le
//!   fournisseur *candidat*. `llm_privacy::select_llm` s'applique toujours
//!   ensuite : un dépôt avec `allow_external_llm = false` ne peut **jamais**
//!   envoyer de code vers un fournisseur externe (dont `vllm`), même si une
//!   surcharge de route le demande.
//! - **Entrée stricte / lecture BDD tolérante** : [`RepoLlmRoutesInput`] rejette
//!   les champs inconnus (`deny_unknown_fields` → 422), tandis que
//!   [`RepoLlmRoutes`] tolère d'éventuelles clés héritées lors de la lecture
//!   JSONB depuis PostgreSQL et omet les champs `None` à l'écriture (`{}`).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::errors::DomainError;

/// Tâche consommatrice d'un LLM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LlmTask {
    /// Code review asynchrone des commits (Phase 9).
    Oracle,
    /// Chat conversationnel streaming (Phase 15).
    Sensei,
    /// Auto-healing CI/CD (Phase 41).
    KageBunshin,
    /// Juge Architecture & Clean Code du Swarm (Phase 43).
    Sannin,
    /// Juge Tests, Chaos & Edge-Cases du Swarm (Phase 43).
    Ronin,
}

impl LlmTask {
    pub const ALL: [LlmTask; 5] = [
        Self::Oracle,
        Self::Sensei,
        Self::KageBunshin,
        Self::Sannin,
        Self::Ronin,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Oracle => "oracle",
            Self::Sensei => "sensei",
            Self::KageBunshin => "kage_bunshin",
            Self::Sannin => "sannin",
            Self::Ronin => "ronin",
        }
    }
}

impl fmt::Display for LlmTask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Route LLM demandée (identifiant logique, jamais d'URL ni de secret).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LlmRoute {
    #[serde(rename = "ollama")]
    Ollama,
    #[serde(rename = "gemini")]
    Gemini,
    #[serde(rename = "openai")]
    OpenAi,
    #[serde(rename = "deepseek")]
    DeepSeek,
    #[serde(rename = "vllm")]
    Vllm,
    #[serde(rename = "auto")]
    Auto,
}

impl LlmRoute {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Ollama => "ollama",
            Self::Gemini => "gemini",
            Self::OpenAi => "openai",
            Self::DeepSeek => "deepseek",
            Self::Vllm => "vllm",
            Self::Auto => "auto",
        }
    }

    /// `true` pour un fournisseur distant explicite (requiert `allow_external_llm`
    /// côté Privacy Shield — `vllm` est classé externe car son URL peut être distante).
    pub fn is_specific_remote(&self) -> bool {
        matches!(self, Self::Gemini | Self::OpenAi | Self::DeepSeek | Self::Vllm)
    }
}

impl FromStr for LlmRoute {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ollama" | "local" => Ok(Self::Ollama),
            "gemini" => Ok(Self::Gemini),
            "openai" => Ok(Self::OpenAi),
            "deepseek" => Ok(Self::DeepSeek),
            "vllm" | "lmstudio" | "lm-studio" => Ok(Self::Vllm),
            "auto" => Ok(Self::Auto),
            other => Err(format!(
                "route LLM inconnue '{other}' (attendu: ollama|gemini|openai|deepseek|vllm|auto)"
            )),
        }
    }
}

impl fmt::Display for LlmRoute {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Routes globales par défaut du serveur (identifiants logiques uniquement).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerDefaultRoutes {
    pub oracle: LlmRoute,
    pub sensei: LlmRoute,
    pub kage_bunshin: LlmRoute,
    pub sannin: LlmRoute,
    pub ronin: LlmRoute,
}

impl Default for ServerDefaultRoutes {
    fn default() -> Self {
        Self {
            oracle: LlmRoute::Ollama,
            sensei: LlmRoute::Ollama,
            kage_bunshin: LlmRoute::Auto,
            sannin: LlmRoute::Ollama,
            ronin: LlmRoute::Ollama,
        }
    }
}

impl ServerDefaultRoutes {
    pub fn for_task(&self, task: LlmTask) -> LlmRoute {
        match task {
            LlmTask::Oracle => self.oracle,
            LlmTask::Sensei => self.sensei,
            LlmTask::KageBunshin => self.kage_bunshin,
            LlmTask::Sannin => self.sannin,
            LlmTask::Ronin => self.ronin,
        }
    }
}

/// Surcharges de routage LLM stockées par dépôt (`repositories.llm_routes` JSONB).
///
/// Désérialisation **tolérante** (pas de `deny_unknown_fields`) pour ne jamais
/// casser le chargement d'un dépôt si une ancienne clé subsiste en base.
/// À la sérialisation, les champs `None` sont omis (`{}` si aucune surcharge).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoLlmRoutes {
    /// Route par défaut du dépôt (appliquée à toute tâche sans surcharge propre).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<LlmRoute>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oracle: Option<LlmRoute>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sensei: Option<LlmRoute>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kage_bunshin: Option<LlmRoute>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sannin: Option<LlmRoute>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ronin: Option<LlmRoute>,
}

impl RepoLlmRoutes {
    /// `true` si aucune surcharge n'est définie (hérite intégralement du serveur).
    pub fn is_empty(&self) -> bool {
        self.default.is_none()
            && self.oracle.is_none()
            && self.sensei.is_none()
            && self.kage_bunshin.is_none()
            && self.sannin.is_none()
            && self.ronin.is_none()
    }

    /// Surcharge effective pour une tâche : surcharge spécifique > `default` > `None`.
    pub fn for_task(&self, task: LlmTask) -> Option<LlmRoute> {
        let specific = match task {
            LlmTask::Oracle => self.oracle,
            LlmTask::Sensei => self.sensei,
            LlmTask::KageBunshin => self.kage_bunshin,
            LlmTask::Sannin => self.sannin,
            LlmTask::Ronin => self.ronin,
        };
        specific.or(self.default)
    }

    /// Toutes les routes renseignées (pour validation).
    fn configured_entries(&self) -> [(&'static str, Option<LlmRoute>); 6] {
        [
            ("default", self.default),
            ("oracle", self.oracle),
            ("sensei", self.sensei),
            ("kage_bunshin", self.kage_bunshin),
            ("sannin", self.sannin),
            ("ronin", self.ronin),
        ]
    }

    /// Valide que chaque fournisseur distant explicite demandé est bien configuré
    /// sur le serveur (`ollama` et `auto` sont toujours acceptés).
    ///
    /// Retourne `DomainError::BusinessRule` (HTTP 422) dès qu'un fournisseur
    /// distant est absent de `available_remotes`.
    pub fn validate_against(&self, available_remotes: &[LlmRoute]) -> Result<(), DomainError> {
        for (slot, maybe_route) in self.configured_entries() {
            let Some(route) = maybe_route else { continue };
            if route.is_specific_remote() && !available_remotes.contains(&route) {
                let avail = if available_remotes.is_empty() {
                    "aucun fournisseur distant (ollama / auto uniquement)".to_string()
                } else {
                    available_remotes
                        .iter()
                        .map(LlmRoute::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                return Err(DomainError::BusinessRule(format!(
                    "Fournisseur LLM '{route}' (champ '{slot}') non configuré sur ce serveur — disponibles : {avail}"
                )));
            }
        }
        Ok(())
    }
}

/// DTO d'entrée **strict** pour `PATCH /api/v1/repos/{owner}/{repo}/settings`.
///
/// `#[serde(deny_unknown_fields)]` rejette en 422 toute faute de frappe
/// (ex. `"sannin_agent": "gemini"`) au lieu de l'ignorer silencieusement.
/// Remplace l'objet `llm_routes` entier ; les clés `null` sont nettoyées à
/// l'écriture par `skip_serializing_if = "Option::is_none"` sur [`RepoLlmRoutes`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepoLlmRoutesInput {
    #[serde(default)]
    pub default: Option<LlmRoute>,
    #[serde(default)]
    pub oracle: Option<LlmRoute>,
    #[serde(default)]
    pub sensei: Option<LlmRoute>,
    #[serde(default)]
    pub kage_bunshin: Option<LlmRoute>,
    #[serde(default)]
    pub sannin: Option<LlmRoute>,
    #[serde(default)]
    pub ronin: Option<LlmRoute>,
}

impl From<RepoLlmRoutesInput> for RepoLlmRoutes {
    fn from(input: RepoLlmRoutesInput) -> Self {
        Self {
            default: input.default,
            oracle: input.oracle,
            sensei: input.sensei,
            kage_bunshin: input.kage_bunshin,
            sannin: input.sannin,
            ronin: input.ronin,
        }
    }
}

// ── Tests ────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_serde_and_from_str_roundtrip() {
        for (raw, expected) in [
            ("ollama", LlmRoute::Ollama),
            ("gemini", LlmRoute::Gemini),
            ("openai", LlmRoute::OpenAi),
            ("deepseek", LlmRoute::DeepSeek),
            ("vllm", LlmRoute::Vllm),
            ("auto", LlmRoute::Auto),
        ] {
            assert_eq!(raw.parse::<LlmRoute>().unwrap(), expected);
            assert_eq!(serde_json::to_string(&expected).unwrap(), format!("\"{raw}\""));
            assert_eq!(
                serde_json::from_str::<LlmRoute>(&format!("\"{raw}\"")).unwrap(),
                expected
            );
        }
        assert_eq!("local".parse::<LlmRoute>().unwrap(), LlmRoute::Ollama);
        assert_eq!("lm-studio".parse::<LlmRoute>().unwrap(), LlmRoute::Vllm);
        assert!("claude".parse::<LlmRoute>().is_err());
    }

    #[test]
    fn specific_task_overrides_repo_default() {
        let routes = RepoLlmRoutes {
            default: Some(LlmRoute::Ollama),
            sannin: Some(LlmRoute::Gemini),
            ..Default::default()
        };
        assert_eq!(routes.for_task(LlmTask::Sannin), Some(LlmRoute::Gemini));
        assert_eq!(routes.for_task(LlmTask::Oracle), Some(LlmRoute::Ollama));
        assert_eq!(routes.for_task(LlmTask::Sensei), Some(LlmRoute::Ollama));
        assert_eq!(RepoLlmRoutes::default().for_task(LlmTask::Oracle), None);
    }

    #[test]
    fn serialization_omits_null_keys_for_clean_jsonb() {
        assert_eq!(serde_json::to_string(&RepoLlmRoutes::default()).unwrap(), "{}");

        let input: RepoLlmRoutesInput =
            serde_json::from_str(r#"{"default": null, "sensei": "ollama", "sannin": null}"#)
                .unwrap();
        let clean: RepoLlmRoutes = input.into();
        assert_eq!(serde_json::to_string(&clean).unwrap(), r#"{"sensei":"ollama"}"#);
    }

    #[test]
    fn strict_input_rejects_unknown_fields_while_db_read_is_tolerant() {
        let typo = r#"{"sannin_agent": "gemini", "oracle": "ollama"}"#;
        // Entrée REST stricte → erreur (422 côté Axum).
        assert!(serde_json::from_str::<RepoLlmRoutesInput>(typo).is_err());
        // Lecture BDD tolérante → ignore les clés legacy sans casser le dépôt.
        let loaded: RepoLlmRoutes = serde_json::from_str(typo).unwrap();
        assert_eq!(loaded.oracle, Some(LlmRoute::Ollama));
        assert_eq!(loaded.sannin, None);
    }

    #[test]
    fn validate_against_configured_remotes() {
        let remotes = [LlmRoute::Gemini];

        // `ollama`, `auto` et `gemini` configuré → OK.
        let ok_routes = RepoLlmRoutes {
            default: Some(LlmRoute::Auto),
            sensei: Some(LlmRoute::Ollama),
            sannin: Some(LlmRoute::Gemini),
            ..Default::default()
        };
        assert!(ok_routes.validate_against(&remotes).is_ok());

        // `deepseek` non configuré → BusinessRule (422).
        let bad_routes = RepoLlmRoutes {
            ronin: Some(LlmRoute::DeepSeek),
            ..Default::default()
        };
        let err = bad_routes.validate_against(&remotes).unwrap_err();
        assert!(matches!(err, DomainError::BusinessRule(msg) if msg.contains("deepseek") && msg.contains("ronin")));

        // `vllm` classé distant explicite : rejeté si non configuré.
        let vllm_routes = RepoLlmRoutes {
            default: Some(LlmRoute::Vllm),
            ..Default::default()
        };
        assert!(matches!(
            vllm_routes.validate_against(&remotes),
            Err(DomainError::BusinessRule(_))
        ));
    }
}

