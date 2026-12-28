//! Tests unitaires SenseiChatUseCase — Phase 42 · Privacy Shield Global 🔒
//!
//! Vérifie :
//! - le choix du LLM (opt-in, repli local, refus 403) ;
//! - l'isolation par dépôt du RAG et du contexte Oracle (aucune requête globale).

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::Utc;
use uuid::Uuid;

use domain::entities::llm_routing::LlmRoute;
use domain::entities::operation::Operation;
use domain::errors::DomainError;
use domain::ports::chunk_repository::{ChunkRepository, SimilarChunk, StoredChunk};
use domain::ports::embedding_service::EmbeddingService;
use domain::ports::llm_service::LlmStreamChunk;
use domain::ports::repository::OperationRepository;
use domain::ports::review_repository::{OperationReview, ReviewRepository, ScorePoint};

use super::{SENSEI_PRIVACY_DENIED, SENSEI_SYSTEM_PROMPT, SenseiChatRequest, SenseiChatUseCase};
use crate::use_cases::llm_privacy::PrivacyMode;
use crate::use_cases::llm_privacy::test_support::{MockLlmRouter, SpyLlm, as_dyn};
use crate::use_cases::search_chunks::SearchChunksUseCase;

// ── Mocks ─────────────────────────────────────────────────────────────

/// ChunkRepository qui enregistre le périmètre demandé.
/// La recherche **globale** est interdite : elle fait échouer le test.
#[derive(Default)]
struct ScopedChunkRepo {
    scoped_calls: Mutex<Vec<Uuid>>,
}

#[async_trait]
impl ChunkRepository for ScopedChunkRepo {
    async fn save_chunks(&self, _: &Uuid, _: &[StoredChunk]) -> Result<usize, DomainError> {
        unimplemented!()
    }
    async fn find_by_operation(&self, _: &Uuid) -> Result<Vec<StoredChunk>, DomainError> {
        unimplemented!()
    }
    async fn find_by_file(&self, _: &Uuid, _: &str) -> Result<Vec<StoredChunk>, DomainError> {
        unimplemented!()
    }
    async fn find_by_name(&self, _: &str) -> Result<Vec<StoredChunk>, DomainError> {
        unimplemented!()
    }
    async fn count_by_operation(&self, _: &Uuid) -> Result<usize, DomainError> {
        unimplemented!()
    }
    async fn search_similar(
        &self,
        _: &[f32],
        _: usize,
        _: f32,
    ) -> Result<Vec<SimilarChunk>, DomainError> {
        panic!("🚨 Fuite inter-dépôts : Sensei ne doit jamais utiliser la recherche globale");
    }
    async fn search_similar_in_repository(
        &self,
        repository_id: &Uuid,
        _: &[f32],
        _: usize,
        _: f32,
    ) -> Result<Vec<SimilarChunk>, DomainError> {
        self.scoped_calls.lock().unwrap().push(*repository_id);
        Ok(vec![SimilarChunk {
            chunk: StoredChunk {
                kind: "function".into(),
                name: Some("add".into()),
                content: "fn add(a: i32, b: i32) -> i32 { a + b }".into(),
                start_line: 1,
                end_line: 1,
                file_path: "src/lib.rs".into(),
                language: "rust".into(),
                embedding: None,
            },
            similarity: 0.9,
        }])
    }
    async fn delete_by_operation(&self, _: &Uuid) -> Result<usize, DomainError> {
        unimplemented!()
    }
}

struct FakeEmbedding;

#[async_trait]
impl EmbeddingService for FakeEmbedding {
    async fn embed(&self, _: &str) -> Result<Vec<f32>, DomainError> {
        Ok(vec![0.1; 4])
    }
    async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, DomainError> {
        Ok(texts.iter().map(|_| vec![0.1; 4]).collect())
    }
    fn dimensions(&self) -> usize {
        4
    }
}

/// ReviewRepository : seul l'accès limité au dépôt est autorisé.
#[derive(Default)]
struct ScopedReviewRepo {
    latest: Option<OperationReview>,
    scoped_calls: Mutex<Vec<Uuid>>,
}

#[async_trait]
impl ReviewRepository for ScopedReviewRepo {
    async fn save_review(&self, _: &OperationReview) -> Result<(), DomainError> {
        unimplemented!()
    }
    async fn find_by_operation(&self, _: &Uuid) -> Result<Vec<OperationReview>, DomainError> {
        unimplemented!()
    }
    async fn delete_by_operation(&self, _: &Uuid) -> Result<u64, DomainError> {
        unimplemented!()
    }
    async fn find_recent_scores(&self, _: usize) -> Result<Vec<ScorePoint>, DomainError> {
        panic!("🚨 Fuite inter-dépôts : Sensei ne doit jamais lire les scores globaux");
    }
    async fn find_latest_scored_for_repository(
        &self,
        repository_id: &Uuid,
    ) -> Result<Option<OperationReview>, DomainError> {
        self.scoped_calls.lock().unwrap().push(*repository_id);
        Ok(self.latest.clone())
    }
}

struct NoopOperationRepo;

#[async_trait]
impl OperationRepository for NoopOperationRepo {
    async fn save(&self, _: &Operation) -> Result<(), DomainError> {
        Ok(())
    }
    async fn find_by_id(&self, _: &Uuid) -> Result<Option<Operation>, DomainError> {
        Ok(None)
    }
    async fn find_by_content_id(
        &self,
        _: &Uuid,
        _: &str,
    ) -> Result<Option<Operation>, DomainError> {
        Ok(None)
    }
    async fn list_recent(&self, _: &Uuid, _: usize) -> Result<Vec<Operation>, DomainError> {
        Ok(vec![])
    }
    async fn find_by_author(&self, _: &Uuid) -> Result<Vec<Operation>, DomainError> {
        Ok(vec![])
    }
    async fn count_by_repo(&self, _: &Uuid) -> Result<i64, DomainError> {
        Ok(0)
    }
}

// ── Helpers ───────────────────────────────────────────────────────────

struct Harness {
    uc: SenseiChatUseCase,
    chunks: Arc<ScopedChunkRepo>,
    reviews: Arc<ScopedReviewRepo>,
}

fn harness(
    routed: &Arc<SpyLlm>,
    local: Option<&Arc<SpyLlm>>,
    latest_review: Option<OperationReview>,
) -> Harness {
    let chunks = Arc::new(ScopedChunkRepo::default());
    let reviews = Arc::new(ScopedReviewRepo {
        latest: latest_review,
        ..Default::default()
    });
    let search = Arc::new(SearchChunksUseCase::new(
        chunks.clone(),
        Some(Arc::new(FakeEmbedding)),
    ));
    let uc = SenseiChatUseCase::new(
        search,
        reviews.clone(),
        as_dyn(routed),
        Arc::new(NoopOperationRepo),
        local.map(as_dyn),
    );
    Harness {
        uc,
        chunks,
        reviews,
    }
}

fn request(repository_id: Uuid, allow_external_llm: bool) -> SenseiChatRequest {
    SenseiChatRequest {
        query: "Que fait add ?".into(),
        file_path: "src/lib.rs".into(),
        file_content: Some("fn add(a: i32, b: i32) -> i32 { a + b }".into()),
        language: Some("rust".into()),
        owner: "naruto".into(),
        repo: "kunai-calc".into(),
        history: vec![],
        repository_id,
        allow_external_llm,
        llm_route_override: None,
    }
}

fn review(summary: &str, score: f32) -> OperationReview {
    OperationReview {
        id: Uuid::new_v4(),
        operation_id: Uuid::new_v4(),
        reviewer: "oracle".into(),
        model: "granite3-dense:2b".into(),
        summary: summary.into(),
        content: summary.into(),
        score: Some(score),
        duration_ms: 1,
        created_at: Utc::now(),
    }
}

async fn drain(mut rx: tokio::sync::mpsc::Receiver<LlmStreamChunk>) -> usize {
    let mut n = 0;
    while rx.recv().await.is_some() {
        n += 1;
    }
    n
}

// ── Tests ─────────────────────────────────────────────────────────────

#[tokio::test]
async fn denied_without_local_returns_forbidden_and_never_calls_llm() {
    let gemini = SpyLlm::arc("gemini", "gemini-flash");
    let h = harness(&gemini, None, None);

    let err =
        h.uc.execute_stream(request(Uuid::new_v4(), false))
            .await
            .unwrap_err();

    match err {
        DomainError::Forbidden(msg) => assert_eq!(msg, SENSEI_PRIVACY_DENIED),
        other => panic!("Expected Forbidden, got {other:?}"),
    }
    assert_eq!(gemini.calls(), 0);
    // Refus AVANT tout accès au code : ni RAG ni Oracle consultés.
    assert!(h.chunks.scoped_calls.lock().unwrap().is_empty());
    assert!(h.reviews.scoped_calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn denied_with_local_falls_back_and_reports_privacy_mode() {
    let gemini = SpyLlm::arc("gemini", "gemini-flash");
    let ollama = SpyLlm::arc("ollama", "smollm2:1.7b");
    let h = harness(&gemini, Some(&ollama), None);

    let (ctx, rx) =
        h.uc.execute_stream(request(Uuid::new_v4(), false))
            .await
            .unwrap();
    assert!(drain(rx).await > 0);

    assert_eq!(
        gemini.calls(),
        0,
        "le code ne doit jamais atteindre le LLM externe"
    );
    assert_eq!(ollama.calls(), 1);
    assert_eq!(ctx.privacy_mode, PrivacyMode::LocalFallback);
    assert_eq!(ctx.llm_provider, "ollama");
    assert_eq!(ctx.llm_model, "smollm2:1.7b");
}

#[tokio::test]
async fn external_allowed_uses_routed_llm() {
    let gemini = SpyLlm::arc("gemini", "gemini-flash");
    let ollama = SpyLlm::arc("ollama", "smollm2:1.7b");
    let h = harness(&gemini, Some(&ollama), None);

    let (ctx, rx) =
        h.uc.execute_stream(request(Uuid::new_v4(), true))
            .await
            .unwrap();
    drain(rx).await;

    assert_eq!(gemini.calls(), 1);
    assert_eq!(ollama.calls(), 0);
    assert_eq!(ctx.privacy_mode, PrivacyMode::ExternalAllowed);
    assert_eq!(ctx.llm_provider, "gemini");
}

#[tokio::test]
async fn rag_and_oracle_are_scoped_to_current_repository() {
    let routed = SpyLlm::arc("ollama", "smollm2:1.7b");
    let h = harness(&routed, None, Some(review("Code propre.", 0.82)));
    let repo_id = Uuid::new_v4();

    let (ctx, rx) = h.uc.execute_stream(request(repo_id, false)).await.unwrap();
    drain(rx).await;

    assert_eq!(*h.chunks.scoped_calls.lock().unwrap(), vec![repo_id]);
    assert_eq!(*h.reviews.scoped_calls.lock().unwrap(), vec![repo_id]);
    assert_eq!(ctx.sources.len(), 1);
    assert_eq!(ctx.privacy_mode, PrivacyMode::Local);
    let score = ctx.oracle_score.expect("score Oracle attendu");
    assert!((score - 82.0).abs() < 0.01);
    assert_eq!(ctx.oracle_summary.as_deref(), Some("Code propre."));
}

#[tokio::test]
async fn missing_oracle_review_degrades_gracefully() {
    let routed = SpyLlm::arc("ollama", "smollm2:1.7b");
    let h = harness(&routed, None, None);

    let (ctx, rx) =
        h.uc.execute_stream(request(Uuid::new_v4(), false))
            .await
            .unwrap();
    drain(rx).await;

    // Aucune review pour ce dépôt : pas de contexte Oracle, mais la réponse est servie.
    assert!(ctx.oracle_score.is_none());
    assert!(ctx.oracle_summary.is_none());
    assert_eq!(routed.calls(), 1);
}

#[test]
fn prompt_omits_oracle_section_when_no_review() {
    let prompt = super::build_sensei_prompt(
        "naruto/kunai-calc",
        "Q ?",
        "src/lib.rs",
        None,
        Some("rust"),
        &[],
        None,
        None,
        &[],
        12_000,
    );
    assert!(!prompt.contains("Évaluation de l'Oracle"));
    assert!(prompt.contains("Question du développeur"));
}

/// Phase 42 — régression : emoji à cheval sur la limite (fichier ouvert) → pas de panic.
#[test]
fn prompt_truncates_file_on_char_boundary() {
    let content = format!("{}🥷{}", "a".repeat(11_998), "b".repeat(100));
    let prompt = super::build_sensei_prompt(
        "naruto/kunai-calc",
        "Q ?",
        "src/lib.rs",
        Some(&content),
        Some("rust"),
        &[],
        None,
        None,
        &[],
        12_000,
    );
    assert!(prompt.contains("[tronqué"));
}

/// Phase 42 — régression : fragment RAG coupé à 500 octets au milieu d'un `é` → pas de panic.
#[test]
fn prompt_truncates_rag_chunk_on_char_boundary() {
    let similar = SimilarChunk {
        chunk: StoredChunk {
            kind: "function".into(),
            name: Some("long".into()),
            content: format!("{}é{}", "a".repeat(499), "z".repeat(50)),
            start_line: 1,
            end_line: 2,
            file_path: "src/lib.rs".into(),
            language: "rust".into(),
            embedding: None,
        },
        similarity: 0.8,
    };
    let prompt = super::build_sensei_prompt(
        "naruto/kunai-calc",
        "Q ?",
        "src/lib.rs",
        None,
        Some("rust"),
        &[similar],
        None,
        None,
        &[],
        12_000,
    );
    assert!(prompt.contains(&format!("{}...", "a".repeat(499))));
}

/// Phase D8-fix — Sensei présentait le dépôt comme « le projet SHINOBI » :
/// le prompt nomme désormais le dépôt analysé.
#[test]
fn prompt_names_the_current_repository() {
    let prompt = super::build_sensei_prompt(
        "naruto/kunai-calc",
        "Q ?",
        "README.md",
        None,
        Some("markdown"),
        &[],
        None,
        None,
        &[],
        12_000,
    );
    assert!(prompt.starts_with("## Dépôt analysé : `naruto/kunai-calc`"));
    assert!(prompt.contains("n'est PAS le projet étudié"));
}

/// Phase D8-fix — le prompt système distingue la plateforme du projet étudié
/// et proscrit le LaTeX (non rendu par Makimono).
#[test]
fn system_prompt_distinguishes_platform_from_repository() {
    assert!(!SENSEI_SYSTEM_PROMPT.contains("mentor IA du projet SHINOBI"));
    assert!(SENSEI_SYSTEM_PROMPT.contains("Dépôt analysé"));
    assert!(SENSEI_SYSTEM_PROMPT.contains("LaTeX"));
}

// ── Phase 42-pre V2 — Surcharge de routage par dépôt ──────────────────

#[tokio::test]
async fn v2_repo_route_override_routes_to_selected_provider_and_respects_privacy_shield() {
    let server_ollama = SpyLlm::arc("ollama", "smollm2:1.7b");
    let gemini = SpyLlm::arc("gemini", "gemini-flash");
    let router = MockLlmRouter::new(
        [
            (LlmRoute::Ollama, as_dyn(&server_ollama)),
            (LlmRoute::Gemini, as_dyn(&gemini)),
        ],
        Some(as_dyn(&server_ollama)),
    );

    let mut h = harness(&server_ollama, Some(&server_ollama), None);
    h.uc = h.uc.with_llm_router(router);

    // 1. Surcharge `gemini` avec `allow_external_llm = false` → bloquée par Privacy Shield → repli local.
    let mut blocked = request(Uuid::new_v4(), false);
    blocked.llm_route_override = Some(LlmRoute::Gemini);
    let (ctx, rx) = h.uc.execute_stream(blocked).await.unwrap();
    drain(rx).await;
    assert_eq!(
        gemini.calls(),
        0,
        "le Privacy Shield doit primer sur llm_routes"
    );
    assert_eq!(server_ollama.calls(), 1);
    assert_eq!(ctx.privacy_mode, PrivacyMode::LocalFallback);
    assert_eq!(ctx.llm_provider, "ollama");

    // 2. Surcharge `gemini` avec `allow_external_llm = true` → utilise Gemini.
    let mut allowed = request(Uuid::new_v4(), true);
    allowed.llm_route_override = Some(LlmRoute::Gemini);
    let (ctx, rx) = h.uc.execute_stream(allowed).await.unwrap();
    drain(rx).await;
    assert_eq!(gemini.calls(), 1);
    assert_eq!(ctx.privacy_mode, PrivacyMode::ExternalAllowed);
    assert_eq!(ctx.llm_provider, "gemini");
}
