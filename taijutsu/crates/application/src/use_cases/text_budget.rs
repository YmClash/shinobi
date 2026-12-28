//! Budget de texte envoyé aux LLM (Phase 42 — clôture).
//!
//! - [`truncate_utf8`] : troncature **sans panic** sur une frontière de caractère.
//!   `&s[..n]` panique si `n` tombe au milieu d'un caractère multi-octets
//!   (`é` = 2 octets, `—` = 3, `🥷` = 4).
//! - [`max_file_bytes_for`] : limite par fichier selon le provider. Un LLM local
//!   (Ollama, ~8k tokens de contexte) reçoit moins qu'un LLM distant (Gemini…).

use super::llm_privacy::LOCAL_PROVIDER;

/// Limite par fichier pour un LLM local (~3k tokens, tient dans 8k de contexte).
pub const MAX_FILE_BYTES_LOCAL: usize = 12_000;

/// Limite par fichier pour un LLM distant (~16k tokens).
pub const MAX_FILE_BYTES_EXTERNAL: usize = 64_000;

/// Limite d'octets par fichier pour le provider donné.
///
/// ⚠️ Avec `FallbackLlmService`, `provider()` est celui du **primaire** : en cas
/// de bascule sur Ollama, le prompt reste calibré pour le distant (Ollama
/// tronque alors silencieusement à sa fenêtre de contexte).
pub fn max_file_bytes_for(provider: &str) -> usize {
    if provider == LOCAL_PROVIDER {
        MAX_FILE_BYTES_LOCAL
    } else {
        MAX_FILE_BYTES_EXTERNAL
    }
}

/// Tronque `s` à `max_bytes` octets au plus, sans couper un caractère UTF-8.
///
/// Retourne la tranche et `true` si une troncature a eu lieu. 0 allocation.
pub fn truncate_utf8(s: &str, max_bytes: usize) -> (&str, bool) {
    if s.len() <= max_bytes {
        return (s, false);
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    (&s[..end], true)
}

/// Formate un fichier tronqué pour un prompt : contenu + marqueur explicite.
pub fn budget_file_content(content: &str, max_bytes: usize) -> String {
    match truncate_utf8(content, max_bytes) {
        (slice, false) => slice.to_string(),
        (slice, true) => format!(
            "{slice}...\n[tronqué — {} octets au total]",
            content.len()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_string_is_untouched() {
        assert_eq!(truncate_utf8("abc", 10), ("abc", false));
        assert_eq!(truncate_utf8("abc", 3), ("abc", false));
    }

    #[test]
    fn ascii_is_cut_exactly() {
        assert_eq!(truncate_utf8("abcdef", 4), ("abcd", true));
    }

    #[test]
    fn never_splits_two_byte_char() {
        // "aé" = 'a'(1) + 'é'(2) → couper à 2 tombe au milieu de 'é'.
        assert_eq!(truncate_utf8("aéz", 2), ("a", true));
    }

    #[test]
    fn never_splits_three_byte_char() {
        // '—' = 3 octets.
        let s = "x—y";
        for max in 1..=3 {
            let (out, cut) = truncate_utf8(s, max);
            assert!(cut);
            assert_eq!(out, "x");
        }
        assert_eq!(truncate_utf8(s, 4), ("x—", true));
    }

    #[test]
    fn never_splits_emoji() {
        // '🥷' = 4 octets ; aucune limite intermédiaire ne doit paniquer.
        let s = "🥷🥷";
        for max in 0..s.len() {
            let (out, cut) = truncate_utf8(s, max);
            assert!(cut);
            assert!(s.starts_with(out));
            assert_eq!(out.len() % 4, 0);
        }
    }

    #[test]
    fn regression_byte_3000_inside_emoji() {
        // Ancien code : `&content[..3000]` → panic « not a char boundary ».
        let content = format!("{}🥷{}", "a".repeat(2998), "b".repeat(5000));
        let (out, cut) = truncate_utf8(&content, 3000);
        assert!(cut);
        assert_eq!(out.len(), 2998);
    }

    #[test]
    fn budget_adds_marker_only_when_cut() {
        assert_eq!(budget_file_content("abc", 10), "abc");
        let out = budget_file_content("abcdef", 3);
        assert!(out.starts_with("abc..."));
        assert!(out.contains("[tronqué — 6 octets au total]"));
    }

    #[test]
    fn budget_depends_on_provider() {
        assert_eq!(max_file_bytes_for("ollama"), MAX_FILE_BYTES_LOCAL);
        assert_eq!(max_file_bytes_for("gemini"), MAX_FILE_BYTES_EXTERNAL);
        assert_eq!(max_file_bytes_for("deepseek"), MAX_FILE_BYTES_EXTERNAL);
    }

    #[test]
    fn calc_rs_fits_entirely_for_remote_provider() {
        // calc.rs de kunai-calc ≈ 18 Ko : doit passer en entier côté Gemini.
        let calc = "x".repeat(18_000);
        assert_eq!(truncate_utf8(&calc, max_file_bytes_for("gemini")).1, false);
        assert!(truncate_utf8(&calc, max_file_bytes_for("ollama")).1);
    }
}
