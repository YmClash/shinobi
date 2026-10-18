//! Prompts, contexte et rendu Markdown du Swarm — Phase 43 🐝📜
//!
//! Fonctions **pures** (aucune I/O) utilisées par [`super::swarm_review`] :
//!
//! - [`system_prompt`] : préambule commun (contrat JSON strict) + rôle du juge ;
//! - [`build_context`] : diff numéroté (lignes de la nouvelle version) +
//!   fichiers complets, budgétés selon le provider ;
//! - [`render_review_markdown`] : corps de la `MrReview` signée par le juge
//!   (Tweak 3 — lisibilité maximale dans l'onglet Conversation).

use std::collections::HashSet;

use domain::entities::swarm::{AgentReport, AgentVerdict, Finding, SwarmAgent};
use domain::ports::vcs_engine::{DiffLineKind, DiffStatus, FileDiff};

use super::llm_privacy::LOCAL_PROVIDER;
use super::review_operation::ORACLE_SCOPE_NOTICE;
use super::text_budget::{budget_file_content, max_file_bytes_for, truncate_utf8};

/// Nombre maximal de fichiers transmis aux juges.
pub const MAX_FILES: usize = 25;
/// Budget total du contexte pour un LLM local (~8k tokens de fenêtre).
pub const MAX_CONTEXT_BYTES_LOCAL: usize = 24_000;
/// Budget total du contexte pour un LLM distant.
pub const MAX_CONTEXT_BYTES_EXTERNAL: usize = 200_000;

/// Budget total de contexte pour un provider.
pub fn max_context_bytes_for(provider: &str) -> usize {
    if provider == LOCAL_PROVIDER {
        MAX_CONTEXT_BYTES_LOCAL
    } else {
        MAX_CONTEXT_BYTES_EXTERNAL
    }
}

// ── Prompts système ──────────────────────────────────────────────────

const COMMON_PREAMBLE: &str = r#"Tu es l'un des trois juges du Tribunal de Revue de Shinobi, une forge logicielle.
Tu juges une Merge Request (MR) UNIQUEMENT dans ta spécialité ; les deux autres juges couvrent le reste.

Réponds EXCLUSIVEMENT avec un objet JSON valide, sans texte avant ni après, au format :
{
  "verdict": "approve" | "request_changes" | "comment",
  "score": <nombre entre 0 et 10>,
  "summary": "<une à trois phrases en français>",
  "findings": [
    {
      "severity": "critical" | "warning" | "suggestion",
      "file_path": "<chemin exact d'un fichier du diff>",
      "line": <numéro de ligne dans la NOUVELLE version, ou null>,
      "message": "<constat précis et actionnable, en français>"
    }
  ]
}

Règles :
- "request_changes" uniquement pour un problème réel et bloquant dans ta spécialité ; tout finding "critical" implique "request_changes".
- "approve" si le code est sain dans ta spécialité ; "comment" pour des remarques non bloquantes.
- Les numéros de ligne sont ceux affichés dans la colonne de gauche du diff (nouvelle version).
- Ne commente que le code modifié par la MR ; au plus 10 findings, les plus importants d'abord.
- Pas de flatterie, pas de généralités : chaque finding cite un problème concret.
"#;

fn role_prompt(agent: SwarmAgent) -> &'static str {
    match agent {
        SwarmAgent::Sannin => r#"Tu es 📜 SANNIN, juge Architecture & Clean Code.
Ta spécialité : conception, découpage des responsabilités, lisibilité, nommage, duplication,
couplage, cohérence avec le style existant, complexité inutile, API publiques ambiguës.
Ignore la sécurité et les tests (Oracle et Ronin s'en chargent)."#,
        SwarmAgent::Oracle => r#"Tu es 🔍 ORACLE, juge Sécurité & Robustesse.
Ta spécialité : injections, secrets en clair, contrôle d'accès, validation des entrées,
paniques/unwrap sur données externes, débordements, concurrence (races, deadlocks),
gestion d'erreurs, fuites de ressources, comportements non déterministes.
Ignore le style et la couverture de tests (Sannin et Ronin s'en chargent)."#,
        SwarmAgent::Ronin => r#"Tu es 😈 RONIN, juge Tests, Chaos & Edge-Cases.
Ta spécialité : cas limites (vide, zéro, négatif, maximum, Unicode, None), chemins d'erreur
non couverts, tests manquants ou fragiles pour le code modifié, hypothèses implicites,
scénarios de chaos (timeouts, réseau, données corrompues).
Propose des cas de test concrets. Ignore le style et la sécurité (Sannin et Oracle s'en chargent)."#,
    }
}

/// Prompt système complet d'un juge.
pub fn system_prompt(agent: SwarmAgent) -> String {
    format!("{COMMON_PREAMBLE}\n{}\n\n{ORACLE_SCOPE_NOTICE}", role_prompt(agent))
}

// ── Contexte (prompt utilisateur) ────────────────────────────────────

/// Fichier complet (version de la tête de MR) joint au contexte.
#[derive(Debug, Clone)]
pub struct SourceFile {
    pub path: String,
    pub content: String,
}

/// Métadonnées de la MR jointes au contexte.
#[derive(Debug, Clone)]
pub struct MrContextMeta<'a> {
    pub number: i32,
    pub title: &'a str,
    pub description: Option<&'a str>,
    pub source_branch: &'a str,
    pub target_branch: &'a str,
}

/// Fichiers du diff retenus pour les juges (hors suppressions, plafonnés).
pub fn reviewable_files(diffs: &[FileDiff]) -> Vec<&FileDiff> {
    diffs
        .iter()
        .filter(|d| d.status != DiffStatus::Deleted)
        .take(MAX_FILES)
        .collect()
}

/// Chemins présents dans le diff (pour marquer les findings hors périmètre).
pub fn diff_paths(diffs: &[FileDiff]) -> HashSet<String> {
    diffs.iter().map(|d| d.path.clone()).collect()
}

/// Construit le prompt utilisateur, budgété pour `provider`.
///
/// Ordre de priorité : diff numéroté de chaque fichier (indispensable pour
/// citer des lignes), puis fichiers complets tant que le budget le permet.
pub fn build_context(
    meta: &MrContextMeta<'_>,
    diffs: &[FileDiff],
    sources: &[SourceFile],
    provider: &str,
) -> String {
    let total_budget = max_context_bytes_for(provider);
    let file_budget = max_file_bytes_for(provider);
    let mut out = String::with_capacity(8192);

    out.push_str(&format!("# Merge Request !{} — {}\n\n", meta.number, meta.title));
    out.push_str(&format!(
        "Branche `{}` → `{}`\n\n",
        meta.source_branch, meta.target_branch
    ));
    if let Some(desc) = meta.description.filter(|d| !d.trim().is_empty()) {
        let (desc, _) = truncate_utf8(desc.trim(), 2_000);
        out.push_str(&format!("## Description\n\n{desc}\n\n"));
    }

    out.push_str(&format!("## Fichiers modifiés ({})\n\n", diffs.len()));
    for d in diffs {
        out.push_str(&format!(
            "- `{}` ({}, +{} −{})\n",
            d.path,
            status_label(&d.status),
            d.additions,
            d.deletions
        ));
    }
    if diffs.len() > MAX_FILES {
        out.push_str(&format!(
            "- … {} fichiers supplémentaires non transmis\n",
            diffs.len() - MAX_FILES
        ));
    }
    out.push('\n');

    // 1. Diffs numérotés (prioritaires).
    out.push_str("## Diff (colonne de gauche = ligne dans la nouvelle version)\n\n");
    for d in reviewable_files(diffs) {
        if out.len() >= total_budget {
            out.push_str("[budget de contexte atteint — diffs suivants omis]\n\n");
            break;
        }
        let rendered = render_file_diff(d);
        let remaining = total_budget.saturating_sub(out.len());
        out.push_str(&budget_file_content(&rendered, file_budget.min(remaining)));
        out.push('\n');
    }

    // 2. Fichiers complets (au mieux).
    let mut header_written = false;
    for src in sources {
        let remaining = total_budget.saturating_sub(out.len());
        if remaining < 512 {
            break;
        }
        if !header_written {
            out.push_str("## Fichiers complets (version de la MR)\n\n");
            header_written = true;
        }
        let lang = lang_hint(&src.path);
        let body = budget_file_content(&src.content, file_budget.min(remaining));
        out.push_str(&format!("### `{}`\n```{lang}\n{body}\n```\n\n", src.path));
    }

    out.push_str("Rends maintenant ton verdict JSON.\n");
    out
}

fn status_label(s: &DiffStatus) -> &'static str {
    match s {
        DiffStatus::Added => "ajouté",
        DiffStatus::Modified => "modifié",
        DiffStatus::Deleted => "supprimé",
    }
}

/// Rend un fichier du diff avec les numéros de ligne de la nouvelle version.
pub fn render_file_diff(d: &FileDiff) -> String {
    let mut out = format!("### `{}`\n```diff\n", d.path);
    if d.too_large {
        out.push_str("[diff trop volumineux — voir le fichier complet]\n");
    }
    for hunk in &d.hunks {
        out.push_str(&hunk.header);
        out.push('\n');
        for line in &hunk.lines {
            let content = line.content.trim_end_matches(['\n', '\r']);
            match line.kind {
                DiffLineKind::Add => {
                    let n = line.new_line.map(|n| n.to_string()).unwrap_or_default();
                    out.push_str(&format!("{n:>5} + {content}\n"));
                }
                DiffLineKind::Remove => out.push_str(&format!("      - {content}\n")),
                DiffLineKind::Context => {
                    let n = line.new_line.map(|n| n.to_string()).unwrap_or_default();
                    out.push_str(&format!("{n:>5}   {content}\n"));
                }
            }
        }
    }
    out.push_str("```\n");
    out
}

fn lang_hint(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "rs" => "rust",
        "ts" | "tsx" => "typescript",
        "js" | "jsx" => "javascript",
        "py" => "python",
        "go" => "go",
        "java" => "java",
        "sql" => "sql",
        "yml" | "yaml" => "yaml",
        "toml" => "toml",
        "json" => "json",
        "md" => "markdown",
        "css" => "css",
        "html" => "html",
        "sh" => "bash",
        _ => "text",
    }
}

/// Marque les findings dont le fichier n'appartient pas au diff.
pub fn mark_out_of_scope(report: &mut AgentReport, paths: &HashSet<String>) {
    for f in &mut report.findings {
        let p = f.file_path.trim().trim_start_matches("./");
        f.out_of_scope = !p.is_empty() && !paths.contains(p);
    }
}

// ── Rendu Markdown (Tweak 3) ─────────────────────────────────────────

/// Libellé d'un verdict de juge.
pub fn verdict_label(v: AgentVerdict) -> &'static str {
    match v {
        AgentVerdict::Approve => "✅ Approuvé",
        AgentVerdict::RequestChanges => "❌ Modifications demandées",
        AgentVerdict::Comment => "💬 Commentaires",
    }
}

/// Contexte d'affichage du pied de review.
#[derive(Debug, Clone, Default)]
pub struct ReviewFooter<'a> {
    pub run_id: &'a str,
    pub model: Option<&'a str>,
    pub privacy_mode: Option<&'a str>,
    pub advisory: bool,
}

/// Corps Markdown de la review signée par un juge.
pub fn render_review_markdown(
    agent: SwarmAgent,
    verdict: AgentVerdict,
    report: &AgentReport,
    footer: &ReviewFooter<'_>,
) -> String {
    let mut md = String::with_capacity(1024);
    md.push_str(&format!(
        "### {} {} — {}\n\n",
        agent.emoji(),
        agent.display_name(),
        agent.specialty()
    ));
    md.push_str(&format!(
        "**{}** · Score **{}/10**{}\n\n",
        verdict_label(verdict),
        report.score_10(),
        if footer.advisory { " · _consultatif_" } else { "" }
    ));

    let summary = report.summary.trim();
    if !summary.is_empty() {
        for line in summary.lines() {
            md.push_str(&format!("> {}\n", line.trim()));
        }
        md.push('\n');
    }

    if report.findings.is_empty() {
        md.push_str("_Aucun constat dans ma spécialité._\n\n");
    } else {
        md.push_str("| | Emplacement | Constat |\n|:-:|---|---|\n");
        for f in &report.findings {
            md.push_str(&format!(
                "| {} | {} | {}{} |\n",
                f.severity.icon(),
                location(f),
                table_cell(&f.message),
                if f.out_of_scope { " _(hors périmètre de la MR)_" } else { "" }
            ));
        }
        md.push('\n');
    }

    let short_run: String = footer.run_id.chars().take(8).collect();
    let privacy = match footer.privacy_mode {
        Some("local") => " · 🔒 local",
        Some("local_fallback") => " · 🔒 repli local",
        Some("external_allowed") => " · 🌐 LLM externe autorisé",
        _ => "",
    };
    // Markdown pur (pas de `<sub>`) : Makimono ne rend volontairement pas
    // le HTML brut issu du LLM (anti-XSS) — l'italique suffit à discrétiser.
    md.push_str(&format!(
        "*🐝 Swarm · run `{short_run}`{}{privacy}*\n",
        footer.model.map(|m| format!(" · `{m}`")).unwrap_or_default()
    ));
    md
}

fn location(f: &Finding) -> String {
    let path = f.file_path.trim();
    match (path.is_empty(), f.line) {
        (true, _) => "—".to_string(),
        (false, Some(l)) => format!("`{}:{l}`", table_cell(path)),
        (false, None) => format!("`{}`", table_cell(path)),
    }
}

/// Neutralise les caractères qui casseraient une cellule de tableau Markdown.
fn table_cell(s: &str) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let (cut, truncated) = truncate_utf8(&flat, 600);
    let mut out = cut.replace('|', "\\|");
    if truncated {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use domain::entities::swarm::Severity;
    use domain::ports::vcs_engine::{DiffHunk, DiffLine};

    fn finding(sev: Severity, path: &str, line: Option<u32>, msg: &str) -> Finding {
        Finding {
            severity: sev,
            file_path: path.into(),
            line,
            message: msg.into(),
            out_of_scope: false,
        }
    }

    fn diff() -> FileDiff {
        FileDiff {
            path: "src/calc.rs".into(),
            status: DiffStatus::Modified,
            hunks: vec![DiffHunk {
                header: "@@ -1,2 +1,3 @@".into(),
                lines: vec![
                    DiffLine { kind: DiffLineKind::Context, content: "fn a() {}".into(), old_line: Some(1), new_line: Some(1) },
                    DiffLine { kind: DiffLineKind::Remove, content: "fn b() {}".into(), old_line: Some(2), new_line: None },
                    DiffLine { kind: DiffLineKind::Add, content: "fn div(a: i32, b: i32) -> i32 { a / b }".into(), old_line: None, new_line: Some(2) },
                ],
            }],
            additions: 1,
            deletions: 1,
            too_large: false,
        }
    }

    #[test]
    fn diff_is_numbered_with_new_lines() {
        let out = render_file_diff(&diff());
        assert!(out.contains("    1   fn a() {}"));
        assert!(out.contains("      - fn b() {}"));
        assert!(out.contains("    2 + fn div"));
    }

    #[test]
    fn system_prompt_contains_contract_and_role() {
        let p = system_prompt(SwarmAgent::Ronin);
        assert!(p.contains("\"verdict\""));
        assert!(p.contains("RONIN"));
        assert!(p.contains("Seuls les fichiers modifiés"));
    }

    #[test]
    fn context_respects_local_budget() {
        let big = SourceFile { path: "src/big.rs".into(), content: "x".repeat(100_000) };
        let meta = MrContextMeta { number: 3, title: "Ajout div", description: None, source_branch: "feat", target_branch: "main" };
        let local = build_context(&meta, &[diff()], &[big.clone()], "ollama");
        let remote = build_context(&meta, &[diff()], &[big], "gemini");
        assert!(local.len() < MAX_CONTEXT_BYTES_LOCAL + 1_000);
        assert!(remote.len() > local.len());
        assert!(local.contains("src/calc.rs"));
    }

    #[test]
    fn deleted_files_are_not_reviewed() {
        let mut d = diff();
        d.status = DiffStatus::Deleted;
        assert!(reviewable_files(&[d]).is_empty());
    }

    #[test]
    fn out_of_scope_marking() {
        let mut r = AgentReport {
            verdict: AgentVerdict::Comment,
            score: 7.0,
            summary: String::new(),
            findings: vec![
                finding(Severity::Warning, "./src/calc.rs", Some(2), "ok"),
                finding(Severity::Suggestion, "src/other.rs", None, "hors diff"),
                finding(Severity::Suggestion, "", None, "global"),
            ],
        };
        mark_out_of_scope(&mut r, &diff_paths(&[diff()]));
        assert!(!r.findings[0].out_of_scope);
        assert!(r.findings[1].out_of_scope);
        assert!(!r.findings[2].out_of_scope);
    }

    #[test]
    fn markdown_is_readable() {
        let r = AgentReport {
            verdict: AgentVerdict::RequestChanges,
            score: 4.4,
            summary: "Division par zéro possible.".into(),
            findings: vec![finding(Severity::Critical, "src/calc.rs", Some(2), "b peut | valoir 0\nici")],
        };
        let md = render_review_markdown(
            SwarmAgent::Oracle,
            AgentVerdict::RequestChanges,
            &r,
            &ReviewFooter { run_id: "1234567890", model: Some("gemini-x"), privacy_mode: Some("external_allowed"), advisory: false },
        );
        assert!(md.starts_with("### 🔍 Oracle — Sécurité & Robustesse"));
        assert!(md.contains("**❌ Modifications demandées** · Score **4/10**"));
        assert!(md.contains("> Division par zéro possible."));
        assert!(md.contains("| 🔴 | `src/calc.rs:2` | b peut \\| valoir 0 ici |"));
        assert!(md.contains("run `12345678`"));
        assert!(md.contains("🌐"));
    }

    #[test]
    fn markdown_without_findings() {
        let r = AgentReport { verdict: AgentVerdict::Approve, score: 9.0, summary: "RAS".into(), findings: vec![] };
        let md = render_review_markdown(SwarmAgent::Sannin, AgentVerdict::Approve, &r, &ReviewFooter { run_id: "abc", advisory: true, ..Default::default() });
        assert!(md.contains("Aucun constat"));
        assert!(md.contains("_consultatif_"));
    }
}
