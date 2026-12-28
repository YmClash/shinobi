//! Tests unitaires pour ReviewOperationUseCase.
//!
//! Utilise des mocks manuels (pattern identique aux tests Tensai).

use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::Mutex;
use uuid::Uuid;

use domain::entities::content_id::ContentId;
use domain::entities::operation::Operation;
use domain::entities::repository::Repository;
use domain::errors::DomainError;
use domain::ports::content_store::ContentStore;
use domain::ports::llm_service::{LlmResponse, LlmService};
use domain::ports::repo_repository::RepoRepository;
use domain::ports::repository::OperationRepository;
use domain::ports::review_repository::{OperationReview, ReviewRepository};
use domain::ports::vcs_engine::VcsEngine;

use super::{ReviewOperationUseCase, ReviewOutcome, PRIVACY_SKIP_REASON};
use crate::use_cases::llm_privacy::test_support::{as_dyn, MockLlmRouter, SpyLlm};
use domain::entities::llm_routing::{LlmRoute, RepoLlmRoutes};

// ── Mocks ─────────────────────────────────────────────────────────────

struct MockOperationRepo {
    operation: Option<Operation>,
}

#[async_trait]
impl OperationRepository for MockOperationRepo {
    async fn save(&self, _op: &Operation) -> Result<(), DomainError> {
        Ok(())
    }
    async fn find_by_id(&self, _id: &Uuid) -> Result<Option<Operation>, DomainError> {
        Ok(self.operation.clone())
    }
    async fn find_by_content_id(&self, _repo_id: &Uuid, _content_id: &str) -> Result<Option<Operation>, DomainError> {
        Ok(None)
    }
    async fn list_recent(&self, _repo_id: &Uuid, _limit: usize) -> Result<Vec<Operation>, DomainError> {
        Ok(vec![])
    }
    async fn find_by_author(&self, _author_id: &Uuid) -> Result<Vec<Operation>, DomainError> {
        Ok(vec![])
    }
    async fn count_by_repo(&self, _repo_id: &Uuid) -> Result<i64, DomainError> {
        Ok(0)
    }
}

struct MockVcsEngine {
    changed_files: Vec<String>,
    /// Phase D5 — blobs lisibles par `read_blob` (fichiers liés) ; absent → erreur.
    blobs: std::collections::HashMap<String, Vec<u8>>,
}

#[async_trait]
impl VcsEngine for MockVcsEngine {
    async fn init_workspace(&self, _owner_id: &Uuid, _repo_id: &Uuid) -> Result<(), DomainError> {
        Ok(())
    }
    async fn create_operation(
        &self,
        _repo_id: &Uuid,
        _desc: &str,
        _parent_ids: &[String],
        _files: &[(String, Vec<u8>)],
    ) -> Result<ContentId, DomainError> {
        Ok(ContentId::new("mock".to_string()))
    }
    async fn resolve_head(&self, _repo_id: &Uuid) -> Result<Option<ContentId>, DomainError> {
        Ok(None)
    }
    async fn diff_since(&self, _repo_id: &Uuid, _cid: &ContentId) -> Result<Vec<String>, DomainError> {
        Ok(self.changed_files.clone())
    }
    async fn list_tree(&self, _repo_id: &Uuid, _revision: &str, _path: &str) -> Result<Vec<domain::ports::vcs_engine::TreeEntry>, DomainError> {
        Ok(vec![])
    }
    async fn read_blob(&self, _repo_id: &Uuid, _revision: &str, path: &str) -> Result<Vec<u8>, DomainError> {
        self.blobs
            .get(path)
            .cloned()
            .ok_or_else(|| DomainError::Internal(format!("blob absent : {path}")))
    }
    async fn list_refs(&self, _repo_id: &Uuid) -> Result<Vec<domain::ports::vcs_engine::RefInfo>, DomainError> {
        Ok(vec![])
    }
    async fn diff_content(&self, _repo_id: &Uuid, _cid: &ContentId) -> Result<Vec<domain::ports::vcs_engine::FileDiff>, DomainError> {
        Ok(vec![])
    }
    async fn can_fast_forward(&self, _repo_id: &Uuid, _source: &str, _target: &str) -> Result<bool, DomainError> {
        Ok(true)
    }
    async fn merge_fast_forward(&self, _repo_id: &Uuid, _source: &str, _target: &str) -> Result<ContentId, DomainError> {
        Ok(ContentId::new("mock-merge-commit"))
    }
    async fn squash_merge(&self, _repo_id: &Uuid, _source: &str, _target: &str, _message: &str) -> Result<ContentId, DomainError> {
        Ok(ContentId::new("mock-squash-commit"))
    }
    async fn diff_merge_base(&self, _repo_id: &Uuid, _source: &str, _target: &str) -> Result<Vec<domain::ports::vcs_engine::FileDiff>, DomainError> {
        Ok(vec![])
    }
    async fn clone_workspace(&self, _source_owner_id: &Uuid, _source_repo_id: &Uuid, _target_owner_id: &Uuid, _target_repo_id: &Uuid) -> Result<(), DomainError> {
        Ok(())
    }
    async fn fetch_fork_refs(&self, _repo_id: &Uuid, _fork_repo_id: &Uuid) -> Result<(), DomainError> {
        Ok(())
    }
    async fn cleanup_fork_remote(&self, _repo_id: &Uuid, _fork_repo_id: &Uuid) -> Result<(), DomainError> {
        Ok(())
    }
}

struct MockLlmService {
    response: String,
}

#[async_trait]
impl LlmService for MockLlmService {
    async fn generate(&self, _prompt: &str, _system: &str) -> Result<LlmResponse, DomainError> {
        Ok(LlmResponse {
            content: self.response.clone(),
            model: "mock-model".to_string(),
            duration_ms: 100,
        })
    }
    async fn generate_stream(
        &self,
        _prompt: &str,
        _system: &str,
    ) -> Result<tokio::sync::mpsc::Receiver<domain::ports::llm_service::LlmStreamChunk>, DomainError> {
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let response = self.response.clone();
        tokio::spawn(async move {
            let _ = tx.send(domain::ports::llm_service::LlmStreamChunk::Token {
                content: response,
            }).await;
            let _ = tx.send(domain::ports::llm_service::LlmStreamChunk::Done {
                model: "mock-model".to_string(),
                duration_ms: 100,
            }).await;
        });
        Ok(rx)
    }
    fn model_name(&self) -> &str {
        "mock-model"
    }
    /// Les tests historiques utilisent un LLM local (toujours autorisé).
    fn provider(&self) -> &str {
        "ollama"
    }
}

/// Mock RepoRepository (Phase 42) : seul `find_by_id` est utilisé par l'Oracle.
struct MockRepoRepo {
    repo: Option<Repository>,
}

impl MockRepoRepo {
    /// Dépôt existant avec la politique donnée.
    fn with_policy(allow_external_llm: bool) -> Arc<Self> {
        let mut repo = Repository::new(Uuid::new_v4(), "kunai-calc", "Kunai Calc");
        repo.allow_external_llm = allow_external_llm;
        Arc::new(Self { repo: Some(repo) })
    }

    /// Dépôt introuvable.
    fn missing() -> Arc<Self> {
        Arc::new(Self { repo: None })
    }
}

#[async_trait]
impl RepoRepository for MockRepoRepo {
    async fn save(&self, _: &Repository) -> Result<(), DomainError> { unimplemented!() }
    async fn find_by_id(&self, _: &Uuid) -> Result<Option<Repository>, DomainError> {
        Ok(self.repo.clone())
    }
    async fn find_by_owner_and_name(&self, _: &Uuid, _: &str) -> Result<Option<Repository>, DomainError> { unimplemented!() }
    async fn list_by_owner(&self, _: &Uuid) -> Result<Vec<Repository>, DomainError> { unimplemented!() }
    async fn list_public(&self, _: usize) -> Result<Vec<Repository>, DomainError> { unimplemented!() }
    async fn add_collaborator(&self, _: &Uuid, _: &Uuid, _: &str) -> Result<(), DomainError> { unimplemented!() }
    async fn is_collaborator(&self, _: &Uuid, _: &Uuid) -> Result<bool, DomainError> { unimplemented!() }
    async fn get_role(&self, _: &Uuid, _: &Uuid) -> Result<Option<String>, DomainError> { unimplemented!() }
    async fn update_mirror_synced_at(&self, _: &Uuid) -> Result<(), DomainError> { unimplemented!() }
    async fn soft_delete(&self, _: &Uuid) -> Result<bool, DomainError> { unimplemented!() }
    async fn restore(&self, _: &Uuid) -> Result<bool, DomainError> { unimplemented!() }
    async fn hard_delete(&self, _: &Uuid) -> Result<bool, DomainError> { unimplemented!() }
    async fn list_deleted_by_owner(&self, _: &Uuid) -> Result<Vec<Repository>, DomainError> { unimplemented!() }
    async fn list_expired_trash(&self, _: i64) -> Result<Vec<Repository>, DomainError> { unimplemented!() }
    async fn count_forks(&self, _: &Uuid) -> Result<u64, DomainError> { unimplemented!() }
    async fn find_fork_by_owner(&self, _: &Uuid, _: &Uuid) -> Result<Option<Repository>, DomainError> { unimplemented!() }
}

struct MockReviewRepo {
    saved: Mutex<Vec<OperationReview>>,
    deleted_count: u64,
}

#[async_trait]
impl ReviewRepository for MockReviewRepo {
    async fn save_review(&self, review: &OperationReview) -> Result<(), DomainError> {
        self.saved.lock().await.push(review.clone());
        Ok(())
    }
    async fn find_by_operation(
        &self,
        _operation_id: &Uuid,
    ) -> Result<Vec<OperationReview>, DomainError> {
        Ok(self.saved.lock().await.clone())
    }
    async fn delete_by_operation(&self, _operation_id: &Uuid) -> Result<u64, DomainError> {
        Ok(self.deleted_count)
    }
    async fn find_recent_scores(&self, _limit: usize) -> Result<Vec<domain::ports::review_repository::ScorePoint>, DomainError> {
        Ok(vec![])
    }
}

struct MockContentStore {
    blob: Option<Vec<u8>>,
}

#[async_trait]
impl ContentStore for MockContentStore {
    async fn store(&self, _data: &[u8]) -> Result<ContentId, DomainError> {
        Ok(ContentId::new("mock-cid".to_string()))
    }
    async fn retrieve(&self, _cid: &ContentId) -> Result<Vec<u8>, DomainError> {
        match &self.blob {
            Some(b) => Ok(b.clone()),
            None => Err(DomainError::StorageError("not found".to_string())),
        }
    }
    async fn exists(&self, _cid: &ContentId) -> Result<bool, DomainError> {
        Ok(self.blob.is_some())
    }
    async fn pin(&self, _cid: &ContentId) -> Result<(), DomainError> {
        Ok(())
    }
    async fn store_dag(
        &self,
        _description: &str,
        _files: &[(String, Vec<u8>)],
    ) -> Result<(ContentId, domain::ports::content_store::DagManifest), DomainError> {
        Ok((
            ContentId::new("mock-dag-cid"),
            domain::ports::content_store::DagManifest {
                version: 1,
                description: String::new(),
                files: vec![],
            },
        ))
    }
}

// ── Helpers ───────────────────────────────────────────────────────────

fn make_operation(with_ipfs: bool, with_parent: bool) -> Operation {
    let ipfs_cid = if with_ipfs {
        Some(ContentId::new("QmTestCid".to_string()))
    } else {
        None
    };
    let parent_ids = if with_parent {
        vec![Uuid::new_v4()]
    } else {
        vec![]
    };
    Operation::new(
        Uuid::new_v4(),
        Uuid::new_v4(),
        ContentId::new("test-cid".to_string()),
        ipfs_cid,
        "Test commit".to_string(),
        parent_ids,
    )
}

fn make_ipfs_blob() -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!([
        {
            "path": "src/main.rs",
            "content_b64": "Zm4gbWFpbigpIHt9", // "fn main() {}" en base64
            "size": 13
        }
    ]))
    .unwrap()
}

// ── Tests ─────────────────────────────────────────────────────────────

#[tokio::test]
async fn test_review_nominal() {
    let op = make_operation(true, true);
    let op_id = op.id;

    let review_repo = Arc::new(MockReviewRepo {
        saved: Mutex::new(vec![]),
        deleted_count: 0,
    });

    let uc = ReviewOperationUseCase::new(
        Arc::new(MockOperationRepo {
            operation: Some(op),
        }),
        Arc::new(MockVcsEngine {
            changed_files: vec!["src/main.rs".to_string()],
            blobs: Default::default(),
        }),
        Arc::new(MockLlmService {
            response: "Code de bonne qualité.\n\n## ✅ Points forts\nBien structuré.\n\n<score>0.85</score>".to_string(),
        }),
        review_repo.clone(),
        Arc::new(MockContentStore {
            blob: Some(make_ipfs_blob()),
        }),
        MockRepoRepo::with_policy(false),
        None,
    );

    let result = uc.execute(op_id).await.unwrap();
    match result {
        ReviewOutcome::Reviewed { operation_id, .. } => {
            assert_eq!(operation_id, op_id);
        }
        ReviewOutcome::Skipped { reason, .. } => {
            panic!("Expected Reviewed, got Skipped: {reason}");
        }
    }

    // Vérifier que le score a été extrait et le contenu nettoyé.
    let saved = review_repo.saved.lock().await;
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].score, Some(0.85));
    assert!(!saved[0].content.contains("<score>"));
    assert!(!saved[0].content.contains("</score>"));
    assert!(saved[0].content.contains("Bien structuré"));
}

#[tokio::test]
async fn test_review_root_operation_proceeds() {
    let op = make_operation(true, false); // pas de parent = racine, mais avec IPFS
    let op_id = op.id;

    let uc = ReviewOperationUseCase::new(
        Arc::new(MockOperationRepo {
            operation: Some(op),
        }),
        Arc::new(MockVcsEngine {
            changed_files: vec![], // diff vide — normal pour une racine
            blobs: Default::default(),
        }),
        Arc::new(MockLlmService {
            response: "Code initial bien structuré.".to_string(),
        }),
        Arc::new(MockReviewRepo {
            saved: Mutex::new(vec![]),
            deleted_count: 0,
        }),
        Arc::new(MockContentStore {
            blob: Some(make_ipfs_blob()),
        }),
        MockRepoRepo::with_policy(false),
        None,
    );

    let result = uc.execute(op_id).await.unwrap();
    // Root operations SHOULD be reviewed (not skipped).
    assert!(matches!(result, ReviewOutcome::Reviewed { .. }));
}

#[tokio::test]
async fn test_review_skip_not_found() {
    let uc = ReviewOperationUseCase::new(
        Arc::new(MockOperationRepo { operation: None }),
        Arc::new(MockVcsEngine {
            changed_files: vec![],
            blobs: Default::default(),
        }),
        Arc::new(MockLlmService {
            response: "nope".to_string(),
        }),
        Arc::new(MockReviewRepo {
            saved: Mutex::new(vec![]),
            deleted_count: 0,
        }),
        Arc::new(MockContentStore { blob: None }),
        MockRepoRepo::missing(),
        None,
    );

    let result = uc.execute(Uuid::new_v4()).await.unwrap();
    assert!(matches!(result, ReviewOutcome::Skipped { .. }));
}

#[tokio::test]
async fn test_review_idempotent_deletes_previous() {
    let op = make_operation(true, true);
    let op_id = op.id;

    let review_repo = Arc::new(MockReviewRepo {
        saved: Mutex::new(vec![]),
        deleted_count: 2, // Simule 2 reviews précédentes supprimées
    });

    let uc = ReviewOperationUseCase::new(
        Arc::new(MockOperationRepo {
            operation: Some(op),
        }),
        Arc::new(MockVcsEngine {
            changed_files: vec!["src/lib.rs".to_string()],
            blobs: Default::default(),
        }),
        Arc::new(MockLlmService {
            response: "Review idempotente.".to_string(),
        }),
        review_repo.clone(),
        Arc::new(MockContentStore {
            blob: Some(make_ipfs_blob()),
        }),
        MockRepoRepo::with_policy(false),
        None,
    );

    let result = uc.execute(op_id).await.unwrap();
    assert!(matches!(result, ReviewOutcome::Reviewed { .. }));

    // Vérifier qu'une nouvelle review a été sauvegardée.
    let saved = review_repo.saved.lock().await;
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].operation_id, op_id);
}

// ── Phase 42 — Privacy Shield ─────────────────────────────────────────────────

/// Construit un Oracle avec un LLM routé + local optionnel et une politique de dépôt.
fn privacy_uc(
    op: Operation,
    routed: &Arc<SpyLlm>,
    local: Option<&Arc<SpyLlm>>,
    repo_repo: Arc<MockRepoRepo>,
    review_repo: Arc<MockReviewRepo>,
) -> ReviewOperationUseCase {
    ReviewOperationUseCase::new(
        Arc::new(MockOperationRepo { operation: Some(op) }),
        Arc::new(MockVcsEngine { changed_files: vec!["src/main.rs".to_string()], blobs: Default::default() }),
        as_dyn(routed),
        review_repo,
        Arc::new(MockContentStore { blob: Some(make_ipfs_blob()) }),
        repo_repo,
        local.map(as_dyn),
    )
}

fn empty_review_repo() -> Arc<MockReviewRepo> {
    Arc::new(MockReviewRepo { saved: Mutex::new(vec![]), deleted_count: 0 })
}

#[tokio::test]
async fn privacy_external_denied_falls_back_to_local() {
    let op = make_operation(true, true);
    let op_id = op.id;
    let gemini = SpyLlm::arc("gemini", "gemini-flash");
    let ollama = SpyLlm::arc("ollama", "granite3-dense:2b");
    let reviews = empty_review_repo();

    let uc = privacy_uc(op, &gemini, Some(&ollama), MockRepoRepo::with_policy(false), reviews.clone());
    let result = uc.execute(op_id).await.unwrap();

    assert!(matches!(result, ReviewOutcome::Reviewed { .. }));
    assert_eq!(gemini.calls(), 0, "le code ne doit jamais atteindre le LLM externe");
    assert_eq!(ollama.calls(), 1);
    // Phase D7-fix : Oracle commits attend du Markdown libre (jamais `generate_json`).
    assert_eq!(ollama.json_calls(), 0);
    assert_eq!(reviews.saved.lock().await[0].model, "granite3-dense:2b");
}

#[tokio::test]
async fn privacy_external_allowed_uses_routed_llm() {
    let op = make_operation(true, true);
    let op_id = op.id;
    let gemini = SpyLlm::arc("gemini", "gemini-flash");
    let ollama = SpyLlm::arc("ollama", "granite3-dense:2b");

    let uc = privacy_uc(op, &gemini, Some(&ollama), MockRepoRepo::with_policy(true), empty_review_repo());
    let result = uc.execute(op_id).await.unwrap();

    assert!(matches!(result, ReviewOutcome::Reviewed { .. }));
    assert_eq!(gemini.calls(), 1);
    assert_eq!(ollama.calls(), 0);
}

#[tokio::test]
async fn privacy_denied_without_local_skips_without_leak() {
    let op = make_operation(true, true);
    let op_id = op.id;
    let gemini = SpyLlm::arc("gemini", "gemini-flash");
    let reviews = empty_review_repo();

    let uc = privacy_uc(op, &gemini, None, MockRepoRepo::with_policy(false), reviews.clone());
    let result = uc.execute(op_id).await.unwrap();

    match result {
        ReviewOutcome::Skipped { reason, .. } => assert_eq!(reason, PRIVACY_SKIP_REASON),
        other => panic!("Expected privacy Skipped, got {other:?}"),
    }
    assert_eq!(gemini.calls(), 0);
    assert!(reviews.saved.lock().await.is_empty());
}

#[tokio::test]
async fn privacy_missing_repository_is_fail_closed() {
    let op = make_operation(true, true);
    let op_id = op.id;
    let gemini = SpyLlm::arc("gemini", "gemini-flash");
    let ollama = SpyLlm::arc("ollama", "granite3-dense:2b");

    let uc = privacy_uc(op, &gemini, Some(&ollama), MockRepoRepo::missing(), empty_review_repo());
    uc.execute(op_id).await.unwrap();

    // Dépôt inconnu ⇒ traité comme « Top Secret » : repli local.
    assert_eq!(gemini.calls(), 0);
    assert_eq!(ollama.calls(), 1);
}

#[tokio::test]
async fn privacy_local_route_always_allowed() {
    let op = make_operation(true, true);
    let op_id = op.id;
    let routed_local = SpyLlm::arc("ollama", "granite3-dense:2b");

    let uc = privacy_uc(op, &routed_local, None, MockRepoRepo::with_policy(false), empty_review_repo());
    let result = uc.execute(op_id).await.unwrap();

    assert!(matches!(result, ReviewOutcome::Reviewed { .. }));
    assert_eq!(routed_local.calls(), 1);
}

#[tokio::test]
async fn test_extract_summary() {
    let content = "Code bien structuré et lisible.\n\n## ✅ Points forts\n- Architecture hexagonale respectée";
    let summary = super::extract_summary(content);
    assert_eq!(summary, "Code bien structuré et lisible.");
}

#[tokio::test]
async fn test_build_prompt_includes_files() {
    let prompt = super::build_prompt(
        "Test commit",
        &["src/main.rs".to_string()],
        &[],
        &[],
        crate::use_cases::text_budget::MAX_FILE_BYTES_LOCAL,
    );
    assert!(prompt.contains("Test commit"));
    assert!(prompt.contains("src/main.rs"));
    assert!(prompt.contains("code review"));
    // Phase 42 — rappel de périmètre (évite « absence de tests » sur fichiers non fournis).
    assert!(prompt.contains(super::ORACLE_SCOPE_NOTICE));
}

/// Phase 42 — calc.rs (~18 Ko, tests en bas de fichier) passe en entier côté distant.
#[tokio::test]
async fn test_build_prompt_remote_budget_keeps_tests_module() {
    use crate::use_cases::text_budget::max_file_bytes_for;
    let content = format!("{}\n#[cfg(test)]\nmod tests {{}}\n", "// code\n".repeat(2_250));
    assert!(content.len() > 18_000);
    let files = [super::ResolvedSourceFile { path: "src/calc.rs".into(), content }];

    let remote = super::build_prompt("c", &[], &files, &[], max_file_bytes_for("gemini"));
    assert!(remote.contains("#[cfg(test)]"));
    assert!(!remote.contains("[tronqué"));

    let local = super::build_prompt("c", &[], &files, &[], max_file_bytes_for("ollama"));
    assert!(!local.contains("#[cfg(test)]"));
    assert!(local.contains("[tronqué"));
}

/// Phase 42 — régression : un emoji à cheval sur la limite ne fait plus paniquer Oracle.
#[tokio::test]
async fn test_build_prompt_does_not_panic_on_utf8_boundary() {
    let content = format!("{}🥷{}", "a".repeat(11_998), "b".repeat(100));
    let files = [super::ResolvedSourceFile { path: "src/lib.rs".into(), content }];
    let prompt = super::build_prompt("c", &[], &files, &[], 12_000);
    assert!(prompt.contains("[tronqué"));
}

#[tokio::test]
async fn test_extract_score_valid() {
    // Score standard en fin de réponse.
    assert_eq!(super::extract_score("Bonne review\n\n<score>0.85</score>"), Some(0.85));
    // Score avec espaces internes.
    assert_eq!(super::extract_score("Review\n<score> 0.72 </score>"), Some(0.72));
    // Score à la limite haute (clampé à 1.0).
    assert_eq!(super::extract_score("Code parfait\n<score>1.50</score>"), Some(1.0));
    // Score à la limite basse (clampé à 0.0).
    assert_eq!(super::extract_score("Danger\n<score>-0.5</score>"), Some(0.0));
}

#[tokio::test]
async fn test_extract_score_missing() {
    // Pas de balise score.
    assert_eq!(super::extract_score("Review sans score"), None);
    // Balise ouvrante sans fermante.
    assert_eq!(super::extract_score("Review <score>0.5"), None);
    // Contenu non-numérique.
    assert_eq!(super::extract_score("<score>excellent</score>"), None);
}

#[tokio::test]
async fn test_clean_score_tags() {
    let content = "Code bien structuré.\n\n## Points forts\n- OK\n\n<score>0.85</score>";
    let cleaned = super::clean_score_tags(content);
    assert!(!cleaned.contains("<score>"));
    assert!(!cleaned.contains("</score>"));
    assert!(cleaned.contains("Points forts"));
    assert!(cleaned.ends_with("- OK"));

    // Contenu sans score — retourne l'original.
    let no_score = "Review sans score";
    assert_eq!(super::clean_score_tags(no_score), no_score);
}

// ── Phase D5 — Contexte enrichi (fichiers liés) ──────────────────────

/// LLM qui capture le prompt reçu.
struct CapturingLlm {
    prompt: std::sync::Mutex<String>,
}

#[async_trait]
impl LlmService for CapturingLlm {
    async fn generate(&self, prompt: &str, _system: &str) -> Result<LlmResponse, DomainError> {
        *self.prompt.lock().unwrap() = prompt.to_string();
        Ok(LlmResponse { content: "OK\n<score>0.9</score>".into(), model: "mock-model".into(), duration_ms: 1 })
    }
    async fn generate_stream(
        &self,
        _prompt: &str,
        _system: &str,
    ) -> Result<tokio::sync::mpsc::Receiver<domain::ports::llm_service::LlmStreamChunk>, DomainError> {
        let (_tx, rx) = tokio::sync::mpsc::channel(1);
        Ok(rx)
    }
    fn model_name(&self) -> &str {
        "mock-model"
    }
    fn provider(&self) -> &str {
        "ollama"
    }
}

fn ipfs_blob_main_with_mod_calc() -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!([{
        "path": "src/main.rs",
        "content_b64": "bW9kIGNhbGM7CmZuIG1haW4oKSB7fQo=", // "mod calc;\nfn main() {}\n"
        "size": 24
    }]))
    .unwrap()
}

/// Cas réel de la MR #9 : seul `src/main.rs` est modifié (`mod calc;`), les
/// tests vivent dans `src/calc.rs` → l'Oracle doit recevoir `calc.rs` en
/// fichier lié et la règle « jamais d'absence non vérifiée ».
#[tokio::test]
async fn test_oracle_receives_related_files_mr9_case() {
    let op = make_operation(true, true);
    let op_id = op.id;
    let llm = Arc::new(CapturingLlm { prompt: std::sync::Mutex::new(String::new()) });

    let mut blobs = std::collections::HashMap::new();
    blobs.insert(
        "src/calc.rs".to_string(),
        b"pub fn add(a: i32, b: i32) -> i32 { a + b }\n#[cfg(test)]\nmod tests { #[test] fn t() {} }\n".to_vec(),
    );

    let uc = ReviewOperationUseCase::new(
        Arc::new(MockOperationRepo { operation: Some(op) }),
        Arc::new(MockVcsEngine { changed_files: vec!["src/main.rs".to_string()], blobs }),
        llm.clone(),
        Arc::new(MockReviewRepo { saved: Mutex::new(vec![]), deleted_count: 0 }),
        Arc::new(MockContentStore { blob: Some(ipfs_blob_main_with_mod_calc()) }),
        MockRepoRepo::with_policy(false),
        None,
    );

    let result = uc.execute(op_id).await.unwrap();
    assert!(matches!(result, ReviewOutcome::Reviewed { .. }), "{result:?}");

    let prompt = llm.prompt.lock().unwrap().clone();
    assert!(prompt.contains("## Fichiers liés"), "section des fichiers liés absente");
    assert!(prompt.contains("### `src/calc.rs`"));
    assert!(prompt.contains("#[cfg(test)]"), "les tests de calc.rs sont visibles");
    assert!(prompt.contains(super::ORACLE_SCOPE_NOTICE));
    assert!(super::ORACLE_SCOPE_NOTICE.contains("N'affirme jamais l'absence"));
}

#[tokio::test]
async fn test_oracle_without_related_files_has_no_related_section() {
    let files = [super::ResolvedSourceFile { path: "src/main.rs".into(), content: "fn main() {}".into() }];
    let prompt = super::build_prompt("c", &["src/main.rs".to_string()], &files, &[], 12_000);
    assert!(!prompt.contains("## Fichiers liés"));

    let related = [super::ResolvedSourceFile { path: "src/calc.rs".into(), content: "pub fn f() {}".into() }];
    let prompt = super::build_prompt("c", &["src/main.rs".to_string()], &files, &related, 12_000);
    let rel = prompt.find("## Fichiers liés").expect("section liée");
    assert!(prompt.find("### `src/main.rs`").unwrap() < rel, "les fichiers modifiés passent avant");
}

/// Phase 42-pre V2 — Surcharge `oracle: "ollama"` sur un serveur Gemini par défaut
/// + contrôle Privacy Shield quand `oracle: "gemini"` et `allow_external_llm = false`.
#[tokio::test]
async fn test_oracle_respects_repo_llm_routes_and_privacy_shield() {
    let op = make_operation(true, true);
    let op_id = op.id;

    let gemini = SpyLlm::arc("gemini", "gemini-flash");
    let ollama = SpyLlm::arc("ollama", "granite3-dense:2b");
    let router = MockLlmRouter::new(
        [
            (LlmRoute::Gemini, as_dyn(&gemini)),
            (LlmRoute::Ollama, as_dyn(&ollama)),
        ],
        Some(as_dyn(&ollama)),
    );

    // 1. Dépôt autorise l'externe mais force `oracle = ollama` → Ollama appelé, pas Gemini.
    let mut repo = Repository::new(Uuid::new_v4(), "kunai-calc", "Kunai Calc");
    repo.allow_external_llm = true;
    repo.llm_routes = RepoLlmRoutes {
        oracle: Some(LlmRoute::Ollama),
        ..Default::default()
    };

    let uc = ReviewOperationUseCase::new(
        Arc::new(MockOperationRepo { operation: Some(op.clone()) }),
        Arc::new(MockVcsEngine { changed_files: vec!["src/main.rs".to_string()], blobs: Default::default() }),
        as_dyn(&gemini),
        Arc::new(MockReviewRepo { saved: Mutex::new(vec![]), deleted_count: 0 }),
        Arc::new(MockContentStore { blob: Some(ipfs_blob_main_with_mod_calc()) }),
        Arc::new(MockRepoRepo { repo: Some(repo) }),
        Some(as_dyn(&ollama)),
    )
    .with_llm_router(router.clone());

    let res = uc.execute(op_id).await.unwrap();
    assert!(matches!(res, ReviewOutcome::Reviewed { .. }));
    assert_eq!(gemini.calls(), 0);
    assert_eq!(ollama.calls(), 1);

    // 2. Dépôt interdit l'externe mais demande `oracle = gemini` → repli local Ollama.
    let mut blocked_repo = Repository::new(Uuid::new_v4(), "kunai-calc", "Kunai Calc");
    blocked_repo.allow_external_llm = false;
    blocked_repo.llm_routes = RepoLlmRoutes {
        oracle: Some(LlmRoute::Gemini),
        ..Default::default()
    };

    let uc_blocked = ReviewOperationUseCase::new(
        Arc::new(MockOperationRepo { operation: Some(op) }),
        Arc::new(MockVcsEngine { changed_files: vec!["src/main.rs".to_string()], blobs: Default::default() }),
        as_dyn(&ollama),
        Arc::new(MockReviewRepo { saved: Mutex::new(vec![]), deleted_count: 0 }),
        Arc::new(MockContentStore { blob: Some(ipfs_blob_main_with_mod_calc()) }),
        Arc::new(MockRepoRepo { repo: Some(blocked_repo) }),
        Some(as_dyn(&ollama)),
    )
    .with_llm_router(router);

    let res2 = uc_blocked.execute(op_id).await.unwrap();
    assert!(matches!(res2, ReviewOutcome::Reviewed { .. }));
    assert_eq!(gemini.calls(), 0, "le Privacy Shield doit bloquer la surcharge Gemini");
    assert_eq!(ollama.calls(), 2);
}
