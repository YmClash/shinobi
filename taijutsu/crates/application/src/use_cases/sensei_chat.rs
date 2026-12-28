//! Use Case: SenseiChat — Agent conversationnel IA en temps réel.
//!
//! Sensei (先生) est le mentor IA de SHINOBI. Il orchestre la Triade :
//! - **Tensai** (RAG) : récupère les fragments de code pertinents
//! - **Oracle** (Reviews) : consulte les évaluations de qualité
//! - **LLM** (Ollama) : génère une réponse conversationnelle en streaming
//!
//! ## Flux
//! 1. L'utilisateur pose une question dans le SenseiPanel
//! 2. Sensei interroge Tensai (recherche sémantique pgvector)
//! 3. Sensei consulte la dernière review Oracle du commit courant
//! 4. Sensei assemble un Super-Prompt enrichi (fichier + RAG + Oracle + historique)
//! 5. Sensei streame la réponse token par token via SSE
//!
//! ## Architecture
//! Sensei est un agent **synchrone** (REST SSE), contrairement à Oracle et Tensai
//! qui sont des agents **asynchrones** (Kafka consumers). Cela garantit une
//! latence UI < 500ms (premier token).
//!
//! ## Phase 15 — L'Éveil du Mentor
//!
//! ## Phase 42 — Privacy Shield Global 🔒
//! - Le LLM est choisi par `llm_privacy::select_llm` selon `allow_external_llm`
//!   du dépôt (repli local, ou 403 si aucun LLM n'est autorisé).
//! - Le RAG et le contexte Oracle sont **limités au dépôt courant** :
//!   aucun fragment d'un autre dépôt ne peut atteindre le prompt.

use std::sync::Arc;

use tracing::{info, warn};
use uuid::Uuid;

use domain::entities::llm_routing::{LlmRoute, LlmTask};
use domain::errors::DomainError;
use domain::ports::llm_router::LlmRouter;
use domain::ports::llm_service::{LlmService, LlmStreamChunk};
use domain::ports::repository::OperationRepository;
use domain::ports::review_repository::ReviewRepository;

use super::llm_privacy::{resolve_and_select_llm, LlmChoice, PrivacyMode};
use super::search_chunks::SearchChunksUseCase;
use super::text_budget::{budget_file_content, max_file_bytes_for, truncate_utf8};

/// Taille max d'un fragment RAG dans le prompt (octets, coupe UTF-8 sûre).
const MAX_RAG_CHUNK_BYTES: usize = 500;

/// Message renvoyé (HTTP 403) quand aucun LLM n'est autorisé à voir le code.
pub const SENSEI_PRIVACY_DENIED: &str = "🔒 Ce dépôt n'autorise pas l'envoi de code à un LLM externe et aucun LLM local n'est disponible.";

/// Use case: conversation IA contextuelle avec le développeur.
///
/// Sensei utilise un LLM conversationnel dédié (2ème instance Ollama)
/// pour répondre aux questions en s'appuyant sur le contexte du projet.
pub struct SenseiChatUseCase {
    /// RAG : interroge la mémoire sémantique de Tensai.
    search_chunks: Arc<SearchChunksUseCase>,
    /// Héritage Oracle : consulte les reviews et scores.
    review_repo: Arc<dyn ReviewRepository>,
    /// LLM conversationnel routé par le Hub d'Agents (peut être externe).
    llm: Arc<dyn LlmService>,
    /// Phase 42 — LLM local (Ollama #2) de repli confidentialité.
    local_llm: Option<Arc<dyn LlmService>>,
    /// Phase 42-pre V2 — routeur dynamique pour les surcharges `Repository::llm_routes`.
    llm_router: Option<Arc<dyn LlmRouter>>,
    /// Contexte commit : pour résoudre la dernière opération (Phase 17+).
    _operation_repo: Arc<dyn OperationRepository>,
}

/// Message dans l'historique de conversation.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ChatMessage {
    pub role: String, // "user" ou "assistant"
    pub content: String,
}

/// Requête de chat envoyée par le frontend.
#[derive(Debug)]
pub struct SenseiChatRequest {
    /// Question de l'utilisateur.
    pub query: String,
    /// Chemin du fichier ouvert dans l'explorateur.
    pub file_path: String,
    /// Contenu du fichier (plafonné à 64k côté frontend, budget final appliqué ici
    /// selon le provider : voir `text_budget::max_file_bytes_for`).
    pub file_content: Option<String>,
    /// Langage du fichier (ex: "rust", "typescript").
    pub language: Option<String>,
    /// Owner du dépôt (ex: "system").
    pub owner: String,
    /// Nom du dépôt (ex: "hello-world").
    pub repo: String,
    /// Historique de la conversation (multi-tour).
    pub history: Vec<ChatMessage>,
    /// Phase 42 — UUID du dépôt résolu (périmètre du RAG et du contexte Oracle).
    pub repository_id: Uuid,
    /// Phase 42 — opt-in confidentialité du dépôt.
    pub allow_external_llm: bool,
    /// Phase 42-pre V2 — surcharge éventuelle du routage LLM (`repo.llm_routes.for_task(Sensei)`).
    pub llm_route_override: Option<LlmRoute>,
}

/// Métadonnées RAG et Oracle collectées avant l'appel LLM.
///
/// Sérialisé et envoyé au frontend comme événement SSE "context"
/// avant le début du streaming de tokens.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SenseiContext {
    /// Fragments RAG trouvés par Tensai.
    pub sources: Vec<SenseiSource>,
    /// Score Oracle du dernier commit (0-100), si disponible.
    pub oracle_score: Option<f32>,
    /// Résumé de la review Oracle, si disponible.
    pub oracle_summary: Option<String>,
    /// Phase 42 — fournisseur du LLM effectivement utilisé (ex: "ollama", "gemini").
    pub llm_provider: String,
    /// Phase 42 — modèle effectivement utilisé.
    pub llm_model: String,
    /// Phase 42 — mode de confidentialité effectif (badge 🔒/🌐 côté UI).
    pub privacy_mode: PrivacyMode,
}

/// Source RAG (fragment de code trouvé par Tensai).
#[derive(Debug, Clone, serde::Serialize)]
pub struct SenseiSource {
    pub file_path: String,
    pub name: Option<String>,
    pub similarity: f32,
    pub language: String,
    pub start_line: usize,
    pub end_line: usize,
}

impl SenseiChatUseCase {
    /// Construit le use case avec ses dépendances injectées.
    pub fn new(
        search_chunks: Arc<SearchChunksUseCase>,
        review_repo: Arc<dyn ReviewRepository>,
        llm: Arc<dyn LlmService>,
        operation_repo: Arc<dyn OperationRepository>,
        local_llm: Option<Arc<dyn LlmService>>,
    ) -> Self {
        Self {
            search_chunks,
            review_repo,
            llm,
            local_llm,
            llm_router: None,
            _operation_repo: operation_repo,
        }
    }

    /// Phase 42-pre V2 — Branche le routeur LLM dynamique (surcharges par dépôt).
    pub fn with_llm_router(mut self, router: Arc<dyn LlmRouter>) -> Self {
        self.llm_router = Some(router);
        self
    }

    /// Nom du modèle LLM actif (pour le badge UI et l'API /models).
    pub fn model_name(&self) -> &str {
        self.llm.model_name()
    }

    /// LLM routé de Sensei (Phase 42-pre — models/warmup via le port).
    pub fn llm(&self) -> &Arc<dyn LlmService> {
        &self.llm
    }

    /// Phase 42-pre V2 — Résout le LLM effectif de Sensei pour un dépôt donné
    /// (surcharge `llm_routes.sensei` > `llm_routes.default` > serveur, puis Privacy Shield).
    pub fn resolve_llm(
        &self,
        allow_external_llm: bool,
        llm_route_override: Option<LlmRoute>,
    ) -> LlmChoice {
        resolve_and_select_llm(
            "Sensei",
            LlmTask::Sensei,
            &self.llm,
            self.llm_router.as_ref(),
            llm_route_override,
            self.local_llm.as_ref(),
            allow_external_llm,
        )
    }

    /// Exécute une conversation Sensei en streaming.
    ///
    /// ## Retourne
    /// Un tuple `(SenseiContext, Receiver<LlmStreamChunk>)` :
    /// - `SenseiContext` : métadonnées RAG + Oracle (envoyé comme 1er événement SSE)
    /// - `Receiver` : stream de tokens LLM
    pub async fn execute_stream(
        &self,
        request: SenseiChatRequest,
    ) -> Result<(SenseiContext, tokio::sync::mpsc::Receiver<LlmStreamChunk>), DomainError> {
        info!(
            query = %request.query,
            file_path = %request.file_path,
            owner = %request.owner,
            repo = %request.repo,
            repository_id = %request.repository_id,
            history_len = request.history.len(),
            routed_model = %self.llm.model_name(),
            "🥷 Sensei — Nouvelle question reçue"
        );

        // ── 0. Routage par dépôt + Privacy Shield : AVANT tout accès au code ──
        let (llm, privacy_mode) = match self.resolve_llm(
            request.allow_external_llm,
            request.llm_route_override,
        ) {
            LlmChoice::Use { llm, mode } => (llm, mode),
            LlmChoice::Denied => {
                warn!(
                    repository_id = %request.repository_id,
                    "🔒 Sensei — Refus : LLM externe non autorisé et aucun LLM local disponible"
                );
                return Err(DomainError::Forbidden(SENSEI_PRIVACY_DENIED.to_string()));
            }
        };

        // ── 1. RAG : Interroger Tensai (limité au dépôt courant) ───────
        let rag_chunks = match self
            .search_chunks
            .execute_semantic_in_repository(&request.repository_id, &request.query, 5, 0.3)
            .await
        {
            Ok(result) => {
                info!(
                    count = result.count,
                    "🥷 Sensei — {} fragments RAG trouvés via Tensai", result.count
                );
                result.chunks
            }
            Err(e) => {
                warn!(
                    error = %e,
                    "⚠️ Sensei — Recherche RAG échouée (graceful degradation)"
                );
                Vec::new()
            }
        };

        // Construire les sources pour le frontend.
        let sources: Vec<SenseiSource> = rag_chunks
            .iter()
            .map(|c| SenseiSource {
                file_path: c.chunk.file_path.clone(),
                name: c.chunk.name.clone(),
                similarity: c.similarity,
                language: c.chunk.language.clone(),
                start_line: c.chunk.start_line,
                end_line: c.chunk.end_line,
            })
            .collect();

        // ── 2. Oracle : dernière review du dépôt courant ──────────────
        let (oracle_score, oracle_summary) =
            self.fetch_oracle_context(&request.repository_id).await;

        // Construire le contexte à envoyer au frontend.
        let context = SenseiContext {
            sources: sources.clone(),
            oracle_score,
            oracle_summary: oracle_summary.clone(),
            llm_provider: llm.provider().to_string(),
            llm_model: llm.model_name().to_string(),
            privacy_mode,
        };

        // ── 3. Assembler le Super-Prompt ──────────────────────────────
        let prompt = build_sensei_prompt(
            &format!("{}/{}", request.owner, request.repo),
            &request.query,
            &request.file_path,
            request.file_content.as_deref(),
            request.language.as_deref(),
            &rag_chunks,
            oracle_score,
            oracle_summary.as_deref(),
            &request.history,
            max_file_bytes_for(llm.provider()),
        );

        info!(
            prompt_len = prompt.len(),
            sources = sources.len(),
            oracle_score = ?oracle_score,
            provider = %llm.provider(),
            model = %llm.model_name(),
            privacy_mode = ?privacy_mode,
            "🥷 Sensei — Super-Prompt assemblé"
        );

        // ── 4. Streaming LLM ─────────────────────────────────────────
        let rx = llm.generate_stream(&prompt, SENSEI_SYSTEM_PROMPT).await?;

        Ok((context, rx))
    }

    /// Récupère le contexte Oracle (dernière review notée **du dépôt**).
    ///
    /// Aucune review → `(None, None)` : la section Oracle est simplement
    /// omise du prompt (graceful degradation).
    async fn fetch_oracle_context(&self, repository_id: &Uuid) -> (Option<f32>, Option<String>) {
        match self
            .review_repo
            .find_latest_scored_for_repository(repository_id)
            .await
        {
            Ok(Some(review)) => (
                review.score.map(|s| s * 100.0), // Convertir 0.0-1.0 → 0-100
                Some(review.summary),
            ),
            Ok(None) => {
                info!("🥷 Sensei — Aucune review Oracle disponible pour ce dépôt");
                (None, None)
            }
            Err(e) => {
                warn!(
                    error = %e,
                    "⚠️ Sensei — Récupération Oracle échouée (graceful degradation)"
                );
                (None, None)
            }
        }
    }
}

// ── System Prompt Sensei ──────────────────────────────────────────────

/// Prompt système du mentor Sensei (先生).
///
/// Définit la personnalité, les règles, et le format de sortie.
/// Contrairement à l'Oracle (strict, scoring), Sensei est pédagogue
/// et conversationnel.
const SENSEI_SYSTEM_PROMPT: &str = r#"Tu es Sensei , le mentor IA intégré à la forge SHINOBI.
Tu guides les développeurs avec pédagogie, expertise et bienveillance.

SHINOBI est la PLATEFORME qui héberge le code, pas le projet étudié. Le projet sur
lequel tu travailles est le dépôt indiqué dans la section « Dépôt analysé » du message :
désigne-le par son nom et ne le présente jamais comme « le projet SHINOBI ».

Tu as accès à trois sources de contexte :
1. **Le fichier source** ouvert par le développeur dans l'explorateur de code
2. **Les fragments RAG** : extraits de code similaires trouvés par Tensai (recherche sémantique vectorielle)
3. **L'évaluation Oracle** : le score qualité (0-100) et la critique technique du dernier commit

Règles :
- Réponds en français, en Markdown structuré
- N'utilise pas de LaTeX (`$...$`) : écris les symboles en Unicode (→, ≤, ×) ou en `code`
- Sois pédagogue : explique le "pourquoi" autant que le "comment"
- Cite les fragments de code pertinents avec le nom du fichier source
- Si l'Oracle a détecté des problèmes, mentionne-les en les contextualisant
- Utilise des emojis pour structurer (✅ ⚠️ 💡 🐛 📝)
- Sois concis mais complet
- Si tu ne sais pas, dis-le honnêtement
- N'invente pas de code : base-toi uniquement sur le contexte fourni"#;

// ── Construction du Super-Prompt ──────────────────────────────────────

/// Construit le prompt utilisateur enrichi avec tout le contexte Sensei.
///
/// Assemblage : dépôt + fichier ouvert + fragments RAG + review Oracle + historique + question.
#[allow(clippy::too_many_arguments)]
fn build_sensei_prompt(
    repo_slug: &str,
    query: &str,
    file_path: &str,
    file_content: Option<&str>,
    language: Option<&str>,
    rag_chunks: &[domain::ports::chunk_repository::SimilarChunk],
    oracle_score: Option<f32>,
    oracle_summary: Option<&str>,
    history: &[ChatMessage],
    max_file_bytes: usize,
) -> String {
    let mut prompt = String::with_capacity(8192);

    // ── Section dépôt (Phase D8-fix : Sensei confondait le dépôt et la plateforme) ──
    prompt.push_str(&format!(
        "## Dépôt analysé : `{repo_slug}`\n\nToutes tes réponses portent sur le projet `{repo_slug}` \
         (hébergé sur la forge SHINOBI, qui n'est PAS le projet étudié).\n\n"
    ));

    // ── Section fichier ouvert ───────────────
    let lang = language.unwrap_or("text");
    prompt.push_str(&format!("## Fichier ouvert : `{file_path}` ({lang})\n\n"));

    if let Some(content) = file_content {
        // Tronquer selon le budget du provider (coupe UTF-8 sûre).
        let truncated = budget_file_content(content, max_file_bytes);
        prompt.push_str(&format!("```{lang}\n{truncated}\n```\n\n"));
    }

    // ── Section RAG (fragments Tensai) ───────
    if !rag_chunks.is_empty() {
        prompt.push_str("## Fragments de code pertinents (trouvés par Tensai)\n\n");
        for (i, similar) in rag_chunks.iter().enumerate() {
            let chunk = &similar.chunk;
            let name = chunk.name.as_deref().unwrap_or("(anonyme)");
            let similarity_pct = (similar.similarity * 100.0) as u32;
            prompt.push_str(&format!(
                "### {}. `{}` — {} (L{}-{}, similarité: {}%)\n",
                i + 1,
                chunk.file_path,
                name,
                chunk.start_line,
                chunk.end_line,
                similarity_pct,
            ));
            // Limiter chaque chunk pour ne pas exploser le contexte (coupe UTF-8 sûre).
            let chunk_content = match truncate_utf8(&chunk.content, MAX_RAG_CHUNK_BYTES) {
                (slice, true) => format!("{slice}..."),
                (slice, false) => slice.to_string(),
            };
            prompt.push_str(&format!(
                "```{}\n{}\n```\n\n",
                chunk.language, chunk_content
            ));
        }
    }

    // ── Section Oracle (review + score) ──────
    if oracle_score.is_some() || oracle_summary.is_some() {
        prompt.push_str("## Évaluation de l'Oracle\n\n");
        if let Some(score) = oracle_score {
            prompt.push_str(&format!("**Score qualité** : {:.0}/100\n", score));
        }
        if let Some(summary) = oracle_summary {
            prompt.push_str(&format!("**Résumé** : {summary}\n"));
        }
        prompt.push('\n');
    }

    // ── Historique de conversation ────────────
    if !history.is_empty() {
        prompt.push_str("## Historique de la conversation\n\n");
        for msg in history {
            let role_label = if msg.role == "user" {
                "Développeur"
            } else {
                "Sensei"
            };
            prompt.push_str(&format!("**{role_label}** : {}\n\n", msg.content));
        }
    }

    // ── Question de l'utilisateur ─────────────
    prompt.push_str("## Question du développeur\n\n");
    prompt.push_str(query);
    prompt.push('\n');

    prompt
}

// ── Tests ─────────────────────────────────────────────────────────────

#[cfg(test)]
#[path = "sensei_chat_test.rs"]
mod tests;
