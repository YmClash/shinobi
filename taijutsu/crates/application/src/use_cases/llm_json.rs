//! Extraction robuste de JSON depuis une réponse LLM (Phase 43) 🧩
//!
//! Généralise le parseur du Kage Bunshin (Vegapunk Tweak #3) : les petits
//! LLM entourent souvent le JSON de texte (« Voici le JSON demandé : ») ou
//! d'un bloc Markdown ```` ```json ````. Stratégie, dans l'ordre :
//!
//! 1. JSON direct ;
//! 2. contenu du premier bloc ```` ``` ```` / ```` ```json ```` ;
//! 3. plus large tranche `{ … }` (du premier `{` au dernier `}`).

use serde::de::DeserializeOwned;

use domain::errors::DomainError;

/// Désérialise `T` depuis une réponse LLM brute.
///
/// `agent` sert uniquement au message d'erreur (ex : `"Sensei"`, `"Sannin"`).
pub fn parse_llm_json<T: DeserializeOwned>(raw: &str, agent: &str) -> Result<T, DomainError> {
    let trimmed = raw.trim().trim_start_matches('\u{feff}');

    // 1. JSON direct.
    let mut last_err = match serde_json::from_str::<T>(trimmed) {
        Ok(v) => return Ok(v),
        Err(e) => e.to_string(),
    };

    // 2. Bloc Markdown ```json … ```.
    if let Some(block) = fenced_block(trimmed) {
        match serde_json::from_str::<T>(block.trim()) {
            Ok(v) => return Ok(v),
            Err(e) => last_err = e.to_string(),
        }
    }

    // 3. Tranche { … } la plus large.
    if let (Some(start), Some(end)) = (trimmed.find('{'), trimmed.rfind('}')) {
        if start < end {
            match serde_json::from_str::<T>(&trimmed[start..=end]) {
                Ok(v) => return Ok(v),
                Err(e) => last_err = e.to_string(),
            }
        }
    }

    Err(DomainError::Internal(format!(
        "{agent}: réponse JSON invalide (raw length: {} bytes) — {last_err}",
        raw.len()
    )))
}

/// Contenu du premier bloc de code Markdown (```` ```lang\n … ``` ````).
fn fenced_block(s: &str) -> Option<&str> {
    let open = s.find("```")?;
    let after_ticks = &s[open + 3..];
    // Saute l'éventuel identifiant de langage jusqu'à la fin de ligne.
    let body_start = after_ticks.find('\n').map(|i| i + 1).unwrap_or(0);
    let body = &after_ticks[body_start..];
    let close = body.find("```")?;
    Some(&body[..close])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Deserialize, PartialEq)]
    struct Probe {
        verdict: String,
        score: f64,
    }

    #[test]
    fn direct_json() {
        let p: Probe = parse_llm_json(r#"{"verdict":"approve","score":8}"#, "t").unwrap();
        assert_eq!(p, Probe { verdict: "approve".into(), score: 8.0 });
    }

    #[test]
    fn fenced_json_block() {
        let raw = "Voici mon verdict :\n```json\n{\"verdict\":\"comment\",\"score\":6.5}\n```\nMerci.";
        let p: Probe = parse_llm_json(raw, "t").unwrap();
        assert_eq!(p.verdict, "comment");
    }

    #[test]
    fn fenced_block_without_language() {
        let raw = "```\n{\"verdict\":\"approve\",\"score\":9}\n```";
        let p: Probe = parse_llm_json(raw, "t").unwrap();
        assert_eq!(p.score, 9.0);
    }

    #[test]
    fn surrounding_prose() {
        let raw = "Bien sûr ! {\"verdict\":\"request_changes\",\"score\":3} J'espère que ça aide.";
        let p: Probe = parse_llm_json(raw, "t").unwrap();
        assert_eq!(p.verdict, "request_changes");
    }

    #[test]
    fn nested_braces_in_strings() {
        let raw = "Résultat: {\"verdict\":\"approve\",\"score\":7,\"extra\":{\"a\":\"}\"}} fin";
        let p: Probe = parse_llm_json(raw, "t").unwrap();
        assert_eq!(p.score, 7.0);
    }

    #[test]
    fn garbage_is_error_with_agent_name() {
        let err = parse_llm_json::<Probe>("pas du json", "Ronin").unwrap_err();
        assert!(err.to_string().contains("Ronin"));
    }
}
