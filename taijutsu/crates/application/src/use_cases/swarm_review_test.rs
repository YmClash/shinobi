//! Tests du Tribunal (Phase 43) — SwarmReviewUseCase 🐝⚖️
//!
//! Mocks manuels en mémoire : MR, dépôt, VCS (refs + blobs par révision +
//! diff), SwarmRepository (claim CAS fidèle) et reporter de commit status.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use domain::entities::content_id::ContentId;
use domain::entities::llm_routing::{LlmRoute, RepoLlmRoutes};
use domain::entities::merge_request::{
    MergeRequest, MrEvent, MrEventType, MrReview, MrStatus, MrVerdict,
};
use domain::entities::repository::Repository;
use domain::entities::swarm::{
    AgentResult, AgentStatus, FinalVerdict, SwarmAgent, SwarmRequest, SwarmRun, SwarmRunStatus,
    SwarmTrigger,
};
use domain::errors::DomainError;
use domain::ports::llm_service::LlmService;
use domain::ports::mr_repository::MrRepository;
use domain::ports::repo_repository::RepoRepository;
use domain::ports::swarm_repository::{ClaimOutcome, SwarmRepository};
use domain::ports::vcs_engine::{
    DiffHunk, DiffLine, DiffLineKind, DiffStatus, FileDiff, RefInfo, RefKind, TreeEntry, VcsEngine,
};

use super::{SwarmJudge, SwarmOutcome, SwarmReviewUseCase};
use crate::use_cases::llm_privacy::test_support::{as_dyn, MockLlmRouter, SpyLlm};
use crate::use_cases::pipeline_test_support::{InMemoryPipelineRepo, RecordingReporter};
use domain::entities::pipeline::{Pipeline, PipelineStatus, TriggerEvent};
use domain::ports::pipeline_repository::PipelineRepository;

const HEAD: &str = "1111111111111111111111111111111111111111";

const APPROVE: &str = r#"{"verdict":"approve","score":8,"summary":"Propre.","findings":[]}"#;
const VETO: &str = r#"Voici mon verdict :
```json
{"verdict":"request_changes","score":3,"summary":"Division par zéro.",
 "findings":[{"severity":"critical","file_path":"src/calc.rs","line":2,"message":"b peut valoir 0"}]}
```"#;
const COMMENT: &str = r#"{"verdict":"comment","score":7,"summary":"Ajouter un test.","findings":[{"severity":"suggestion","file_path":"tests/other.rs","line":null,"message":"tester b = 0"}]}"#;

const YAML_STRICT: &str = "name: CI\nswarm:\n  consensus: strict\nstages:\n  test:\n    image: rust:1\n    jutsus: [\"cargo test\"]\n";
const YAML_ADVISORY: &str = "name: CI\nswarm:\n  consensus: advisory\nstages:\n  test:\n    image: rust:1\n    jutsus: [\"cargo test\"]\n";
const YAML_OFF: &str = "name: CI\nswarm: false\nstages:\n  test:\n    image: rust:1\n    jutsus: [\"cargo test\"]\n";
const YAML_AFTER_STAGES: &str = "name: CI\nswarm:\n  auto_trigger: after_stages\nstages:\n  test:\n    image: rust:1\n    jutsus: [\"cargo test\"]\n";

// ── Mocks ─────────────────────────────────────────────────────────────

struct MockMrRepo {
    mr: MergeRequest,
    reviews: Mutex<Vec<MrReview>>,
    events: Mutex<Vec<MrEvent>>,
    purged: Mutex<Vec<Uuid>>,
}

#[async_trait]
impl MrRepository for MockMrRepo {
    async fn save(&self, _: &MergeRequest) -> Result<(), DomainError> { Ok(()) }
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<MergeRequest>, DomainError> {
        Ok((self.mr.id == *id).then(|| self.mr.clone()))
    }
    async fn find_by_repo_and_number(&self, _: &Uuid, _: i32) -> Result<Option<MergeRequest>, DomainError> {
        Ok(Some(self.mr.clone()))
    }
    async fn list_by_repo(&self, _: &Uuid, _: Option<MrStatus>, _: usize, _: usize) -> Result<Vec<MergeRequest>, DomainError> {
        Ok(vec![])
    }
    async fn update_status(&self, _: &Uuid, _: MrStatus, _: Option<Uuid>, _: Option<DateTime<Utc>>, _: Option<DateTime<Utc>>) -> Result<bool, DomainError> {
        Ok(true)
    }
    async fn next_number(&self, _: &Uuid) -> Result<i32, DomainError> { Ok(1) }
    async fn find_open_by_branches(&self, _: &Uuid, _: &str, _: &str) -> Result<Option<MergeRequest>, DomainError> {
        Ok(None)
    }
    async fn count_by_repo(&self, _: &Uuid, _: Option<MrStatus>) -> Result<i64, DomainError> { Ok(0) }
    async fn list_open_by_source(&self, repo_id: &Uuid, branch: &str) -> Result<Vec<MergeRequest>, DomainError> {
        let m = &self.mr;
        let same_source = (m.repository_id == *repo_id && m.source_repository_id.is_none())
            || m.source_repository_id == Some(*repo_id);
        let hit = m.is_open() && m.source_branch == branch && same_source;
        Ok(if hit { vec![m.clone()] } else { vec![] })
    }
    async fn list_open_cross_repo_by_target(&self, target_repo_id: &Uuid) -> Result<Vec<MergeRequest>, DomainError> {
        let m = &self.mr;
        let hit = m.is_open() && m.repository_id == *target_repo_id && m.source_repository_id.is_some();
        Ok(if hit { vec![m.clone()] } else { vec![] })
    }
    async fn list_open_shadow_mrs_by_target(&self, _: &Uuid, _: &str) -> Result<Vec<MergeRequest>, DomainError> {
        Ok(vec![])
    }
    async fn save_review(&self, review: &MrReview) -> Result<(), DomainError> {
        self.reviews.lock().unwrap().push(review.clone());
        Ok(())
    }
    async fn list_reviews(&self, _: &Uuid) -> Result<Vec<MrReview>, DomainError> {
        Ok(self.reviews.lock().unwrap().clone())
    }
    async fn delete_reviews_by_swarm_run(&self, run_id: &Uuid) -> Result<u64, DomainError> {
        self.purged.lock().unwrap().push(*run_id);
        let mut reviews = self.reviews.lock().unwrap();
        let before = reviews.len();
        reviews.retain(|r| r.swarm_run_id != Some(*run_id));
        Ok((before - reviews.len()) as u64)
    }
    async fn save_event(&self, event: &MrEvent) -> Result<(), DomainError> {
        self.events.lock().unwrap().push(event.clone());
        Ok(())
    }
    async fn list_events(&self, _: &Uuid) -> Result<Vec<MrEvent>, DomainError> {
        Ok(self.events.lock().unwrap().clone())
    }
}

struct MockRepoRepo {
    repos: HashMap<Uuid, Repository>,
}

impl MockRepoRepo {
    fn single(repo: Repository) -> Self {
        let mut repos = HashMap::new();
        repos.insert(repo.id, repo);
        Self { repos }
    }
}

#[async_trait]
impl RepoRepository for MockRepoRepo {
    async fn save(&self, _: &Repository) -> Result<(), DomainError> { unimplemented!() }
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<Repository>, DomainError> {
        Ok(self.repos.get(id).cloned())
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

struct MockVcs {
    /// Refs par dépôt (si `None`, repli sur `default_refs`).
    refs_by_repo: HashMap<Uuid, Vec<RefInfo>>,
    default_refs: Vec<RefInfo>,
    /// (repo_id optionnel, révision, chemin) → contenu.
    blobs_by_repo: HashMap<(Uuid, String, String), Vec<u8>>,
    blobs: HashMap<(String, String), Vec<u8>>,
    diffs: Vec<FileDiff>,
    /// Phase D6 — si `true`, toute opération VCS échoue tant que `init_workspace`
    /// n'a pas été appelé pour ce dépôt (fidèle à `JujutsuEngine::get_handle`).
    require_init: bool,
    initialized: Mutex<HashSet<Uuid>>,
    fetched_forks: Mutex<Vec<(Uuid, Uuid)>>,
}

impl MockVcs {
    fn simple(head: &str, blobs: HashMap<(String, String), Vec<u8>>, diffs: Vec<FileDiff>) -> Self {
        Self {
            refs_by_repo: HashMap::new(),
            default_refs: vec![
                RefInfo { name: "main".into(), target: "0".repeat(40), kind: RefKind::Branch },
                RefInfo { name: "feat/div".into(), target: head.into(), kind: RefKind::Branch },
            ],
            blobs_by_repo: HashMap::new(),
            blobs,
            diffs,
            require_init: false,
            initialized: Mutex::new(HashSet::new()),
            fetched_forks: Mutex::new(Vec::new()),
        }
    }

    fn check_init(&self, repo_id: &Uuid) -> Result<(), DomainError> {
        if self.require_init && !self.initialized.lock().unwrap().contains(repo_id) {
            return Err(DomainError::VcsError(format!(
                "workspace not initialized for repo {repo_id}"
            )));
        }
        Ok(())
    }
}

#[async_trait]
impl VcsEngine for MockVcs {
    async fn init_workspace(&self, _: &Uuid, repo_id: &Uuid) -> Result<(), DomainError> {
        self.initialized.lock().unwrap().insert(*repo_id);
        Ok(())
    }
    async fn create_operation(&self, _: &Uuid, _: &str, _: &[String], _: &[(String, Vec<u8>)]) -> Result<ContentId, DomainError> {
        Ok(ContentId::new("x"))
    }
    async fn resolve_head(&self, _: &Uuid) -> Result<Option<ContentId>, DomainError> { Ok(None) }
    async fn diff_since(&self, _: &Uuid, _: &ContentId) -> Result<Vec<String>, DomainError> { Ok(vec![]) }
    async fn list_tree(&self, _: &Uuid, _: &str, _: &str) -> Result<Vec<TreeEntry>, DomainError> { Ok(vec![]) }
    async fn read_blob(&self, repo_id: &Uuid, revision: &str, path: &str) -> Result<Vec<u8>, DomainError> {
        self.check_init(repo_id)?;
        if let Some(b) = self.blobs_by_repo.get(&(*repo_id, revision.to_string(), path.to_string())) {
            return Ok(b.clone());
        }
        self.blobs
            .get(&(revision.to_string(), path.to_string()))
            .cloned()
            .ok_or_else(|| DomainError::VcsError(format!("{revision}:{path} absent")))
    }
    async fn list_refs(&self, repo_id: &Uuid) -> Result<Vec<RefInfo>, DomainError> {
        self.check_init(repo_id)?;
        Ok(self.refs_by_repo.get(repo_id).cloned().unwrap_or_else(|| self.default_refs.clone()))
    }
    async fn diff_content(&self, _: &Uuid, _: &ContentId) -> Result<Vec<FileDiff>, DomainError> { Ok(vec![]) }
    async fn can_fast_forward(&self, _: &Uuid, _: &str, _: &str) -> Result<bool, DomainError> { Ok(true) }
    async fn merge_fast_forward(&self, _: &Uuid, _: &str, _: &str) -> Result<ContentId, DomainError> { Ok(ContentId::new("x")) }
    async fn squash_merge(&self, _: &Uuid, _: &str, _: &str, _: &str) -> Result<ContentId, DomainError> { Ok(ContentId::new("x")) }
    async fn clone_workspace(&self, _: &Uuid, _: &Uuid, _: &Uuid, _: &Uuid) -> Result<(), DomainError> { Ok(()) }
    async fn diff_merge_base(&self, repo_id: &Uuid, _: &str, _: &str) -> Result<Vec<FileDiff>, DomainError> {
        self.check_init(repo_id)?;
        Ok(self.diffs.clone())
    }
    async fn fetch_fork_refs(&self, parent_id: &Uuid, fork_id: &Uuid) -> Result<(), DomainError> {
        self.check_init(parent_id)?;
        self.check_init(fork_id)?;
        self.fetched_forks.lock().unwrap().push((*parent_id, *fork_id));
        Ok(())
    }
    async fn cleanup_fork_remote(&self, _: &Uuid, _: &Uuid) -> Result<(), DomainError> { Ok(()) }
}

/// SwarmRepository en mémoire, fidèle au claim CAS de Postgres.
#[derive(Default)]
struct MemSwarmRepo {
    runs: Mutex<HashMap<(Uuid, String), SwarmRun>>,
    touches: Mutex<Vec<Uuid>>,
    fail_touch: Mutex<bool>,
}

impl MemSwarmRepo {
    fn only(&self) -> SwarmRun {
        let runs = self.runs.lock().unwrap();
        assert_eq!(runs.len(), 1, "un seul run attendu");
        runs.values().next().unwrap().clone()
    }

    fn touch_count(&self, id: &Uuid) -> usize {
        self.touches.lock().unwrap().iter().filter(|t| *t == id).count()
    }

    fn update(&self, id: &Uuid, from: &[SwarmRunStatus], f: impl FnOnce(&mut SwarmRun)) -> bool {
        let mut runs = self.runs.lock().unwrap();
        match runs.values_mut().find(|r| r.id == *id && from.contains(&r.status)) {
            Some(r) => {
                f(r);
                true
            }
            None => false,
        }
    }
}

#[async_trait]
impl SwarmRepository for MemSwarmRepo {
    async fn claim(&self, run: &SwarmRun, force: bool) -> Result<ClaimOutcome, DomainError> {
        let mut runs = self.runs.lock().unwrap();
        let key = (run.mr_id, run.commit_sha.clone());
        match runs.get_mut(&key) {
            None => {
                runs.insert(key, run.clone());
                Ok(ClaimOutcome::Claimed { run: run.clone(), reset: false })
            }
            Some(existing) if force && existing.status.is_terminal() => {
                let id = existing.id;
                *existing = SwarmRun { id, ..run.clone() };
                Ok(ClaimOutcome::Claimed { run: existing.clone(), reset: true })
            }
            Some(existing) if existing.status.is_terminal() => Ok(ClaimOutcome::AlreadyDone(existing.clone())),
            Some(existing) => Ok(ClaimOutcome::AlreadyActive(existing.clone())),
        }
    }
    async fn mark_running(&self, id: &Uuid) -> Result<bool, DomainError> {
        Ok(self.update(id, &[SwarmRunStatus::Queued], |r| r.status = SwarmRunStatus::Running))
    }
    async fn touch_running(&self, id: &Uuid) -> Result<bool, DomainError> {
        if *self.fail_touch.lock().unwrap() {
            return Err(DomainError::Persistence("touch_running simulé en erreur".into()));
        }
        let ok = self.update(id, &[SwarmRunStatus::Running], |r| r.updated_at = Utc::now());
        if ok {
            self.touches.lock().unwrap().push(*id);
        }
        Ok(ok)
    }
    async fn complete(&self, id: &Uuid, verdict: Option<FinalVerdict>, score: Option<i16>, results: &[AgentResult]) -> Result<bool, DomainError> {
        Ok(self.update(id, &[SwarmRunStatus::Running], |r| {
            r.status = SwarmRunStatus::Completed;
            r.final_verdict = verdict;
            r.combined_score = score;
            r.agent_results = results.to_vec();
        }))
    }
    async fn fail(&self, id: &Uuid, error: &str, results: &[AgentResult]) -> Result<bool, DomainError> {
        Ok(self.update(id, &[SwarmRunStatus::Queued, SwarmRunStatus::Running], |r| {
            r.status = SwarmRunStatus::Failed;
            r.error = Some(error.into());
            r.agent_results = results.to_vec();
        }))
    }
    async fn skip(&self, id: &Uuid, reason: &str, results: &[AgentResult]) -> Result<bool, DomainError> {
        Ok(self.update(id, &[SwarmRunStatus::Queued, SwarmRunStatus::Running], |r| {
            r.status = SwarmRunStatus::Skipped;
            r.error = Some(reason.into());
            r.agent_results = results.to_vec();
        }))
    }
    async fn find_by_id(&self, id: &Uuid) -> Result<Option<SwarmRun>, DomainError> {
        Ok(self.runs.lock().unwrap().values().find(|r| r.id == *id).cloned())
    }
    async fn latest_for_mr(&self, _: &Uuid) -> Result<Option<SwarmRun>, DomainError> { Ok(None) }
    async fn list_for_mr(&self, _: &Uuid, _: i64) -> Result<Vec<SwarmRun>, DomainError> { Ok(vec![]) }
    /// Expire tous les runs non terminaux (l'ancienneté est ignorée en test).
    async fn expire_stale(&self, _: std::time::Duration) -> Result<Vec<SwarmRun>, DomainError> {
        let mut runs = self.runs.lock().unwrap();
        let mut expired = Vec::new();
        for r in runs.values_mut().filter(|r| !r.status.is_terminal()) {
            r.status = SwarmRunStatus::Failed;
            r.error = Some("expired".into());
            expired.push(r.clone());
        }
        Ok(expired)
    }
}

// ── Harnais ───────────────────────────────────────────────────────────

struct Harness {
    uc: SwarmReviewUseCase,
    mr: MergeRequest,
    mr_repo: Arc<MockMrRepo>,
    swarm: Arc<MemSwarmRepo>,
    reporter: Arc<RecordingReporter>,
    llms: Vec<Arc<SpyLlm>>,
}

impl Harness {
    fn calls(&self) -> usize {
        self.llms.iter().map(|l| l.calls()).sum()
    }
}

fn calc_diff() -> FileDiff {
    FileDiff {
        path: "src/calc.rs".into(),
        status: DiffStatus::Modified,
        hunks: vec![DiffHunk {
            header: "@@ -1,1 +1,2 @@".into(),
            lines: vec![
                DiffLine { kind: DiffLineKind::Context, content: "pub mod calc;".into(), old_line: Some(1), new_line: Some(1) },
                DiffLine { kind: DiffLineKind::Add, content: "pub fn div(a: i32, b: i32) -> i32 { a / b }".into(), old_line: None, new_line: Some(2) },
            ],
        }],
        additions: 1,
        deletions: 0,
        too_large: false,
    }
}

/// Construit le harnais. `responses` = (Sannin, Oracle, Ronin) ; `provider`
/// des juges ; `target_yaml` = jutsu.yml de `main` ; `source_yaml` = celui de la MR.
fn harness(
    responses: [&str; 3],
    provider: &'static str,
    allow_external: bool,
    target_yaml: Option<&str>,
    source_yaml: Option<&str>,
) -> Harness {
    let repo_id = Uuid::new_v4();
    let mut repo = Repository::new(Uuid::new_v4(), "kunai-calc", "Kunai Calc");
    repo.id = repo_id;
    repo.allow_external_llm = allow_external;

    let mr = MergeRequest::new(repo_id, Uuid::new_v4(), 7, "Ajout de div".into(), None, "feat/div".into(), "main".into());
    let mr_repo = Arc::new(MockMrRepo {
        mr: mr.clone(),
        reviews: Mutex::new(vec![]),
        events: Mutex::new(vec![]),
        purged: Mutex::new(vec![]),
    });

    let mut blobs = HashMap::new();
    if let Some(y) = target_yaml {
        blobs.insert(("main".to_string(), "jutsu.yml".to_string()), y.as_bytes().to_vec());
    }
    if let Some(y) = source_yaml {
        blobs.insert((HEAD.to_string(), "jutsu.yml".to_string()), y.as_bytes().to_vec());
        blobs.insert(("feat/div".to_string(), "jutsu.yml".to_string()), y.as_bytes().to_vec());
    }
    blobs.insert((HEAD.to_string(), "src/calc.rs".to_string()), b"pub mod calc;\npub fn div(a: i32, b: i32) -> i32 { a / b }\n".to_vec());
    let vcs = Arc::new(MockVcs::simple(HEAD, blobs, vec![calc_diff()]));

    let llms: Vec<Arc<SpyLlm>> = responses
        .iter()
        .map(|r| SpyLlm::with_response(provider, "judge-model", r))
        .collect();
    let judges = SwarmAgent::ALL
        .iter()
        .zip(&llms)
        .map(|(agent, llm)| SwarmJudge { agent: *agent, llm: as_dyn(llm) })
        .collect();

    let swarm = Arc::new(MemSwarmRepo::default());
    let reporter = Arc::new(RecordingReporter::default());
    let uc = SwarmReviewUseCase::new(
        mr_repo.clone(),
        Arc::new(MockRepoRepo::single(repo)),
        vcs,
        swarm.clone(),
        reporter.clone(),
        judges,
        None::<Arc<dyn LlmService>>,
    );
    Harness { uc, mr, mr_repo, swarm, reporter, llms }
}

fn local(responses: [&str; 3], yaml: &str) -> Harness {
    harness(responses, "ollama", false, Some(yaml), None)
}

fn mr_request(h: &Harness, trigger: SwarmTrigger) -> SwarmRequest {
    SwarmRequest::for_mr(h.mr.repository_id, h.mr.id, trigger)
}

// ── Tests ─────────────────────────────────────────────────────────────

#[tokio::test]
async fn strict_veto_produces_three_signed_reviews_and_failure_status() {
    let h = local([APPROVE, VETO, APPROVE], YAML_STRICT);
    let out = h.uc.execute(&mr_request(&h, SwarmTrigger::MrOpened)).await.unwrap();

    let run = h.swarm.only();
    assert!(matches!(&out[0], SwarmOutcome::Judged { verdict, .. } if verdict == "changes_requested"));
    assert_eq!(run.status, SwarmRunStatus::Completed);
    assert_eq!(run.final_verdict, Some(FinalVerdict::ChangesRequested));
    assert_eq!(run.combined_score, Some(6)); // (8 + 3 + 8) / 3 = 6.33
    assert_eq!(run.agent_results.len(), 3);

    let reviews = h.mr_repo.reviews.lock().unwrap().clone();
    assert_eq!(reviews.len(), 3);
    assert!(reviews.iter().all(|r| r.swarm_run_id == Some(run.id)));
    let oracle = reviews.iter().find(|r| r.reviewer_id == SwarmAgent::Oracle.actor_id()).unwrap();
    assert_eq!(oracle.verdict, MrVerdict::ChangesRequested);
    let body = oracle.body.as_deref().unwrap();
    assert!(body.contains("### 🔍 Oracle"));
    assert!(body.contains("`src/calc.rs:2`"));

    let events = h.mr_repo.events.lock().unwrap().clone();
    assert_eq!(events.iter().filter(|e| e.event_type == MrEventType::ChangesRequested).count(), 1);
    assert_eq!(events.iter().filter(|e| e.event_type == MrEventType::Approved).count(), 2);

    assert_eq!(h.reporter.states(), vec!["pending", "failure"]);
    // Phase D7-fix : chaque juge appelle `generate_json` (pas `generate`).
    assert!(h.llms.iter().all(|l| l.json_calls() == 1));
    let reports = h.reporter.reports.lock().unwrap().clone();
    assert!(reports.iter().all(|r| r.1 == "jutsu/swarm"));
    assert!(reports[1].2.contains("veto : Oracle"));
}

#[tokio::test]
async fn unanimous_approval_is_success() {
    let h = local([APPROVE, APPROVE, APPROVE], YAML_STRICT);
    h.uc.execute(&mr_request(&h, SwarmTrigger::MrOpened)).await.unwrap();
    assert_eq!(h.swarm.only().final_verdict, Some(FinalVerdict::Approved));
    assert_eq!(h.reporter.states(), vec!["pending", "success"]);
}

#[tokio::test]
async fn disabled_swarm_creates_no_run_and_calls_no_llm() {
    let h = local([APPROVE, APPROVE, APPROVE], YAML_OFF);
    let out = h.uc.execute(&mr_request(&h, SwarmTrigger::MrOpened)).await.unwrap();
    assert!(matches!(out[0], SwarmOutcome::Disabled { .. }));
    assert!(h.swarm.runs.lock().unwrap().is_empty());
    assert_eq!(h.calls(), 0);
    assert!(h.reporter.states().is_empty());
}

#[tokio::test]
async fn jutsu_yml_is_read_on_target_branch_not_source() {
    // Q2 — la MR active `swarm: advisory` sur sa branche, mais `main` dit non.
    let h = harness([APPROVE, APPROVE, APPROVE], "ollama", false, Some(YAML_OFF), Some(YAML_ADVISORY));
    let out = h.uc.execute(&mr_request(&h, SwarmTrigger::MrOpened)).await.unwrap();
    assert!(matches!(out[0], SwarmOutcome::Disabled { .. }));
    assert_eq!(h.calls(), 0);
}

#[tokio::test]
async fn missing_jutsu_yml_on_target_disables_swarm() {
    let h = harness([APPROVE, APPROVE, APPROVE], "ollama", false, None, Some(YAML_STRICT));
    let out = h.uc.execute(&mr_request(&h, SwarmTrigger::MrOpened)).await.unwrap();
    assert!(matches!(out[0], SwarmOutcome::Disabled { .. }));
}

#[tokio::test]
async fn same_commit_is_judged_once() {
    let h = local([APPROVE, VETO, APPROVE], YAML_STRICT);
    h.uc.execute(&mr_request(&h, SwarmTrigger::MrOpened)).await.unwrap();
    let push = SwarmRequest {
        repository_id: h.mr.repository_id,
        mr_id: None,
        commit_sha: Some(HEAD.into()),
        source_branch: Some("feat/div".into()),
        trigger: SwarmTrigger::Push,
        force: false,
    };
    let out = h.uc.execute(&push).await.unwrap();
    assert!(matches!(out[0], SwarmOutcome::Duplicate { .. }));
    assert_eq!(h.calls(), 3);
    assert_eq!(h.mr_repo.reviews.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn manual_rerun_resets_run_and_purges_its_reviews() {
    // Q3 — même commit, clic « 🐝 Invoquer » : même run, reviews remplacées.
    let h = local([APPROVE, VETO, APPROVE], YAML_STRICT);
    h.uc.execute(&mr_request(&h, SwarmTrigger::MrOpened)).await.unwrap();
    let first = h.swarm.only();

    let out = h.uc.execute(&mr_request(&h, SwarmTrigger::Manual)).await.unwrap();
    assert!(matches!(out[0], SwarmOutcome::Judged { .. }));
    let second = h.swarm.only();
    assert_eq!(second.id, first.id);
    assert_eq!(second.trigger_event, SwarmTrigger::Manual);
    assert_eq!(*h.mr_repo.purged.lock().unwrap(), vec![first.id]);
    assert_eq!(h.mr_repo.reviews.lock().unwrap().len(), 3);
    assert_eq!(h.calls(), 6);
}

#[tokio::test]
async fn privacy_shield_skips_when_no_judge_is_allowed() {
    let h = harness([APPROVE, APPROVE, APPROVE], "gemini", false, Some(YAML_STRICT), None);
    let out = h.uc.execute(&mr_request(&h, SwarmTrigger::MrOpened)).await.unwrap();
    assert!(matches!(out[0], SwarmOutcome::Skipped { .. }));
    let run = h.swarm.only();
    assert_eq!(run.status, SwarmRunStatus::Skipped);
    assert!(run.agent_results.iter().all(|r| r.status == AgentStatus::Skipped));
    assert_eq!(h.calls(), 0, "aucun octet de code ne doit partir");
    assert_eq!(h.reporter.states(), vec!["pending", "error"]);
}

#[tokio::test]
async fn external_judges_run_when_repository_opts_in() {
    let h = harness([APPROVE, APPROVE, APPROVE], "gemini", true, Some(YAML_STRICT), None);
    h.uc.execute(&mr_request(&h, SwarmTrigger::MrOpened)).await.unwrap();
    let run = h.swarm.only();
    assert_eq!(run.final_verdict, Some(FinalVerdict::Approved));
    assert!(run.agent_results.iter().all(|r| r.privacy_mode.as_deref() == Some("external_allowed")));
}

#[tokio::test]
async fn invalid_json_from_one_judge_is_isolated() {
    let h = local([APPROVE, "je refuse de répondre en JSON", APPROVE], YAML_STRICT);
    h.uc.execute(&mr_request(&h, SwarmTrigger::MrOpened)).await.unwrap();
    let run = h.swarm.only();
    assert_eq!(run.status, SwarmRunStatus::Completed);
    assert_eq!(run.final_verdict, Some(FinalVerdict::Approved));
    let oracle = run.agent_results.iter().find(|r| r.agent == SwarmAgent::Oracle).unwrap();
    assert_eq!(oracle.status, AgentStatus::Failed);
    assert_eq!(h.mr_repo.reviews.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn all_judges_failing_fails_the_run() {
    let h = local(["nope", "nope", "nope"], YAML_STRICT);
    let out = h.uc.execute(&mr_request(&h, SwarmTrigger::MrOpened)).await.unwrap();
    assert!(matches!(out[0], SwarmOutcome::Failed { .. }));
    assert_eq!(h.swarm.only().status, SwarmRunStatus::Failed);
    assert_eq!(h.reporter.states(), vec!["pending", "error"]);
    assert!(h.mr_repo.reviews.lock().unwrap().is_empty());
}

#[tokio::test]
async fn advisory_reviews_are_comments_and_status_stays_green() {
    let h = local([APPROVE, VETO, COMMENT], YAML_ADVISORY);
    h.uc.execute(&mr_request(&h, SwarmTrigger::MrOpened)).await.unwrap();
    let reviews = h.mr_repo.reviews.lock().unwrap().clone();
    assert!(reviews.iter().all(|r| r.verdict == MrVerdict::Comment));
    assert_eq!(h.swarm.only().final_verdict, Some(FinalVerdict::Commented));
    assert_eq!(h.reporter.states(), vec!["pending", "success"]);
    let ronin = reviews.iter().find(|r| r.reviewer_id == SwarmAgent::Ronin.actor_id()).unwrap();
    assert!(ronin.body.as_deref().unwrap().contains("hors périmètre"));
}

#[tokio::test]
async fn after_stages_config_ignores_mr_events_but_accepts_pipeline() {
    let h = local([APPROVE, APPROVE, APPROVE], YAML_AFTER_STAGES);
    let out = h.uc.execute(&mr_request(&h, SwarmTrigger::MrOpened)).await.unwrap();
    assert!(matches!(out[0], SwarmOutcome::NotTriggered { .. }));

    let after = SwarmRequest {
        repository_id: h.mr.repository_id,
        mr_id: None,
        commit_sha: Some(HEAD.into()),
        source_branch: None, // comme FinalizePipelineUseCase : le commit seul
        trigger: SwarmTrigger::AfterStages,
        force: false,
    };
    let out = h.uc.execute(&after).await.unwrap();
    assert!(matches!(out[0], SwarmOutcome::Judged { .. }));
}

#[tokio::test]
async fn stale_commit_is_ignored() {
    let h = local([APPROVE, APPROVE, APPROVE], YAML_STRICT);
    let old = SwarmRequest {
        repository_id: h.mr.repository_id,
        mr_id: None,
        commit_sha: Some("2".repeat(40)),
        source_branch: Some("feat/div".into()),
        trigger: SwarmTrigger::Push,
        force: false,
    };
    let out = h.uc.execute(&old).await.unwrap();
    assert!(matches!(out[0], SwarmOutcome::Stale { .. }));
    assert_eq!(h.calls(), 0);
}

#[tokio::test]
async fn unknown_branch_has_no_merge_request() {
    let h = local([APPROVE, APPROVE, APPROVE], YAML_STRICT);
    let req = SwarmRequest {
        repository_id: h.mr.repository_id,
        mr_id: None,
        commit_sha: None,
        source_branch: Some("autre".into()),
        trigger: SwarmTrigger::Push,
        force: false,
    };
    assert_eq!(h.uc.execute(&req).await.unwrap(), vec![SwarmOutcome::NoMergeRequest]);
}

#[tokio::test]
async fn watchdog_expires_active_runs_and_reports_error() {
    let repo = MemSwarmRepo::default();
    let reporter = RecordingReporter::default();
    let stuck = SwarmRun::new(
        Uuid::new_v4(),
        Uuid::new_v4(),
        "a".repeat(40),
        SwarmTrigger::Push,
        domain::entities::swarm::ConsensusRule::Strict,
    );
    repo.claim(&stuck, false).await.unwrap();

    let n = super::expire_stale_swarm_runs(&repo, &reporter, std::time::Duration::from_secs(1))
        .await
        .unwrap();

    assert_eq!(n, 1);
    assert_eq!(repo.only().status, SwarmRunStatus::Failed);
    assert_eq!(reporter.states(), vec!["error".to_string()]);
    // Second passage : plus rien à expirer, aucun status supplémentaire.
    let n = super::expire_stale_swarm_runs(&repo, &reporter, std::time::Duration::from_secs(1))
        .await
        .unwrap();
    assert_eq!(n, 0);
    assert_eq!(reporter.states().len(), 1);
}

// ── Phase D6 — Cross-repo `after_stages` + double saisine D1 ──────────

struct CrossRepoHarness {
    uc: SwarmReviewUseCase,
    parent_id: Uuid,
    fork_id: Uuid,
    mr: MergeRequest,
    vcs: Arc<MockVcs>,
    pipelines: Arc<InMemoryPipelineRepo>,
    swarm: Arc<MemSwarmRepo>,
    mr_repo: Arc<MockMrRepo>,
    llms: Vec<Arc<SpyLlm>>,
}

impl CrossRepoHarness {
    fn calls(&self) -> usize {
        self.llms.iter().map(|l| l.calls()).sum()
    }
}

/// Harnais cross-repo strict (`require_init = true`) : `parent` a `parent_yaml`
/// sur `main`, `fork` tente de mettre `YAML_OFF` sur sa branche `feat/fork`.
fn cross_repo_harness(parent_yaml: &str) -> CrossRepoHarness {
    let parent_owner = Uuid::new_v4();
    let fork_owner = Uuid::new_v4();
    let parent = Repository::new(parent_owner, "kunai-calc", "Kunai Calc");
    let mut fork = Repository::new(fork_owner, "kunai-calc", "Kunai Calc Fork");
    fork.forked_from_id = Some(parent.id);
    let (parent_id, fork_id) = (parent.id, fork.id);

    let mr = MergeRequest::new_cross_repo(
        parent_id,
        fork_id,
        fork_owner,
        14,
        "Fix depuis fork".into(),
        None,
        "feat/fork".into(),
        "main".into(),
    );
    let mr_repo = Arc::new(MockMrRepo {
        mr: mr.clone(),
        reviews: Mutex::new(vec![]),
        events: Mutex::new(vec![]),
        purged: Mutex::new(vec![]),
    });

    let mut repos = HashMap::new();
    repos.insert(parent_id, parent);
    repos.insert(fork_id, fork);

    // Parent n'a que `main` (pas la branche du fork) ; le fork a `feat/fork → HEAD`.
    let mut refs_by_repo = HashMap::new();
    refs_by_repo.insert(
        parent_id,
        vec![RefInfo { name: "main".into(), target: "0".repeat(40), kind: RefKind::Branch }],
    );
    refs_by_repo.insert(
        fork_id,
        vec![
            RefInfo { name: "main".into(), target: "0".repeat(40), kind: RefKind::Branch },
            RefInfo { name: "feat/fork".into(), target: HEAD.into(), kind: RefKind::Branch },
        ],
    );

    let mut blobs_by_repo = HashMap::new();
    blobs_by_repo.insert(
        (parent_id, "main".to_string(), "jutsu.yml".to_string()),
        parent_yaml.as_bytes().to_vec(),
    );
    // Le fork tente de désactiver le Swarm : la loi du parent doit l'emporter.
    blobs_by_repo.insert(
        (fork_id, "main".to_string(), "jutsu.yml".to_string()),
        YAML_OFF.as_bytes().to_vec(),
    );
    blobs_by_repo.insert(
        (fork_id, HEAD.to_string(), "jutsu.yml".to_string()),
        YAML_OFF.as_bytes().to_vec(),
    );
    // Après fetch_fork_refs, le commit du fork est lisible dans le store du parent.
    blobs_by_repo.insert(
        (parent_id, HEAD.to_string(), "src/calc.rs".to_string()),
        b"pub mod calc;\npub fn div(a: i32, b: i32) -> i32 { a / b }\n".to_vec(),
    );

    let vcs = Arc::new(MockVcs {
        refs_by_repo,
        default_refs: vec![],
        blobs_by_repo,
        blobs: HashMap::new(),
        diffs: vec![calc_diff()],
        require_init: true,
        initialized: Mutex::new(HashSet::new()),
        fetched_forks: Mutex::new(Vec::new()),
    });

    let llms: Vec<Arc<SpyLlm>> = [APPROVE, APPROVE, APPROVE]
        .iter()
        .map(|r| SpyLlm::with_response("ollama", "judge-model", r))
        .collect();
    let judges = SwarmAgent::ALL
        .iter()
        .zip(&llms)
        .map(|(agent, llm)| SwarmJudge { agent: *agent, llm: as_dyn(llm) })
        .collect();

    let pipelines = Arc::new(InMemoryPipelineRepo::default());
    let swarm = Arc::new(MemSwarmRepo::default());
    let reporter = Arc::new(RecordingReporter::default());
    let uc = SwarmReviewUseCase::new(
        mr_repo.clone(),
        Arc::new(MockRepoRepo { repos }),
        vcs.clone(),
        swarm.clone(),
        reporter,
        judges,
        None::<Arc<dyn LlmService>>,
    )
    .with_pipeline_repo(pipelines.clone());

    CrossRepoHarness { uc, parent_id, fork_id, mr, vcs, pipelines, swarm, mr_repo, llms }
}

#[tokio::test]
async fn d6_cross_repo_after_stages_from_fork_initializes_parent_and_judges() {
    let h = cross_repo_harness(YAML_AFTER_STAGES);

    // Le pipeline a tourné sur le FORK (push → CI) et porte `ref_name`.
    // Aucun workspace n'est pré-initialisé (simule un redémarrage ou seul le fork chargé).
    let req = SwarmRequest {
        repository_id: h.fork_id,
        mr_id: None,
        commit_sha: Some(HEAD.into()),
        source_branch: Some("feat/fork".into()),
        trigger: SwarmTrigger::AfterStages,
        force: false,
    };
    let out = h.uc.execute(&req).await.unwrap();
    assert!(matches!(&out[0], SwarmOutcome::Judged { verdict, .. } if verdict == "approved"));
    assert_eq!(h.swarm.only().repository_id, h.parent_id);
    assert_eq!(h.calls(), 3);
    // Parent et fork ont tous deux été initialisés avant fetch_fork_refs.
    assert!(h.vcs.initialized.lock().unwrap().contains(&h.parent_id));
    assert!(h.vcs.initialized.lock().unwrap().contains(&h.fork_id));
    assert_eq!(*h.vcs.fetched_forks.lock().unwrap(), vec![(h.parent_id, h.fork_id)]);
}

#[tokio::test]
async fn d6_cross_repo_after_stages_from_fork_without_branch_resolves_via_refs() {
    let h = cross_repo_harness(YAML_AFTER_STAGES);

    // Pipeline manuel sur le fork sans `ref_name` (`source_branch: None`).
    let req = SwarmRequest {
        repository_id: h.fork_id,
        mr_id: None,
        commit_sha: Some(HEAD.into()),
        source_branch: None,
        trigger: SwarmTrigger::AfterStages,
        force: false,
    };
    let out = h.uc.execute(&req).await.unwrap();
    assert!(matches!(&out[0], SwarmOutcome::Judged { .. }));
    assert_eq!(h.swarm.only().repository_id, h.parent_id);
}

#[tokio::test]
async fn d6_cross_repo_after_stages_from_target_pipeline_finds_fork_mr() {
    let h = cross_repo_harness(YAML_AFTER_STAGES);

    // Pipeline exécuté sur le dépôt PARENT (cible) pour le SHA du fork :
    // `refs/heads/*` du parent ne contient pas `feat/fork`, mais
    // `list_open_cross_repo_by_target` retrouve la MR et vérifie sa tête dans le fork.
    let req = SwarmRequest {
        repository_id: h.parent_id,
        mr_id: None,
        commit_sha: Some(HEAD.into()),
        source_branch: None,
        trigger: SwarmTrigger::AfterStages,
        force: false,
    };
    let out = h.uc.execute(&req).await.unwrap();
    assert!(matches!(&out[0], SwarmOutcome::Judged { verdict, .. } if verdict == "approved"));
    assert_eq!(h.swarm.only().repository_id, h.parent_id);
    assert_eq!(h.calls(), 3);
}

#[tokio::test]
async fn d6_after_stages_mr_opened_catches_up_when_fork_pipeline_already_green() {
    let h = cross_repo_harness(YAML_AFTER_STAGES);
    let open_req = SwarmRequest::for_mr(h.parent_id, h.mr.id, SwarmTrigger::MrOpened);

    // 1. Aucun pipeline vert encore → ignoré.
    let out = h.uc.execute(&open_req).await.unwrap();
    assert!(matches!(out[0], SwarmOutcome::NotTriggered { .. }));

    // 2. Un pipeline en échec ne suffit pas → ignoré.
    let mut failed = Pipeline::new(h.fork_id, HEAD.into(), TriggerEvent::Push, Some("ci".into()), None);
    failed.status = PipelineStatus::Failure;
    h.pipelines.create(&failed).await.unwrap();
    let out = h.uc.execute(&open_req).await.unwrap();
    assert!(matches!(out[0], SwarmOutcome::NotTriggered { .. }));

    // 3. Un pipeline `success` sur le fork existe avant l'ouverture de la MR → jugé !
    let mut ok_pipe = Pipeline::new(h.fork_id, HEAD.into(), TriggerEvent::Push, Some("ci".into()), None);
    ok_pipe.status = PipelineStatus::Success;
    h.pipelines.create(&ok_pipe).await.unwrap();
    let out = h.uc.execute(&open_req).await.unwrap();
    assert!(matches!(out[0], SwarmOutcome::Judged { .. }));
    assert_eq!(h.calls(), 3);
}

#[tokio::test]
async fn d6_d1_mr_opened_and_after_stages_deduplicate_in_both_modes() {
    // 1. Mode `on_mr` : `MrOpened` juge, `AfterStages` du pipeline shadow est ignoré.
    let h_on_mr = cross_repo_harness(YAML_STRICT);
    let open = SwarmRequest::for_mr(h_on_mr.parent_id, h_on_mr.mr.id, SwarmTrigger::MrOpened);
    let after = SwarmRequest {
        repository_id: h_on_mr.fork_id,
        mr_id: None,
        commit_sha: Some(HEAD.into()),
        source_branch: Some("feat/fork".into()),
        trigger: SwarmTrigger::AfterStages,
        force: false,
    };
    assert!(matches!(h_on_mr.uc.execute(&open).await.unwrap()[0], SwarmOutcome::Judged { .. }));
    assert!(matches!(h_on_mr.uc.execute(&after).await.unwrap()[0], SwarmOutcome::NotTriggered { .. }));
    assert_eq!(h_on_mr.calls(), 3);
    assert_eq!(h_on_mr.mr_repo.reviews.lock().unwrap().len(), 3);

    // 2. Mode `after_stages` avec pipeline déjà vert (course D1) :
    // `MrOpened` juge via rattrapage, `AfterStages` qui arrive ensuite est dédupliqué (Duplicate).
    let h_after = cross_repo_harness(YAML_AFTER_STAGES);
    let mut ok_pipe = Pipeline::new(h_after.fork_id, HEAD.into(), TriggerEvent::KageBunshin, Some("ci".into()), None);
    ok_pipe.status = PipelineStatus::Success;
    h_after.pipelines.create(&ok_pipe).await.unwrap();

    let open = SwarmRequest::for_mr(h_after.parent_id, h_after.mr.id, SwarmTrigger::MrOpened);
    let after = SwarmRequest {
        repository_id: h_after.fork_id,
        mr_id: None,
        commit_sha: Some(HEAD.into()),
        source_branch: Some("feat/fork".into()),
        trigger: SwarmTrigger::AfterStages,
        force: false,
    };
    assert!(matches!(h_after.uc.execute(&open).await.unwrap()[0], SwarmOutcome::Judged { .. }));
    assert!(matches!(h_after.uc.execute(&after).await.unwrap()[0], SwarmOutcome::Duplicate { .. }));
    assert_eq!(h_after.calls(), 3);
    assert_eq!(h_after.mr_repo.reviews.lock().unwrap().len(), 3);
}

// ── Phase D7 — Heartbeat `touch_running`, ordre CAS & timeout juge ────

/// Mock LLM qui déclenche le watchdog pendant la délibération, puis renvoie
/// une réponse normale (simule la course worker vs watchdog).
struct WatchdogRacingLlm {
    response: String,
    swarm: Arc<MemSwarmRepo>,
    reporter: Arc<RecordingReporter>,
    fired: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl LlmService for WatchdogRacingLlm {
    async fn generate(
        &self,
        _prompt: &str,
        _system_prompt: &str,
    ) -> Result<domain::ports::llm_service::LlmResponse, DomainError> {
        if !self.fired.swap(true, std::sync::atomic::Ordering::SeqCst) {
            let _ = super::expire_stale_swarm_runs(
                self.swarm.as_ref(),
                self.reporter.as_ref(),
                std::time::Duration::from_secs(1),
            )
            .await;
        }
        Ok(domain::ports::llm_service::LlmResponse {
            content: self.response.clone(),
            model: "judge-model".into(),
            duration_ms: 10,
        })
    }

    async fn generate_stream(
        &self,
        _prompt: &str,
        _system_prompt: &str,
    ) -> Result<tokio::sync::mpsc::Receiver<domain::ports::llm_service::LlmStreamChunk>, DomainError>
    {
        unimplemented!()
    }

    fn model_name(&self) -> &str {
        "judge-model"
    }

    fn provider(&self) -> &str {
        "ollama"
    }
}

/// Mock LLM lent pour tester `with_agent_timeout`.
struct SlowLlm(std::time::Duration);

#[async_trait]
impl LlmService for SlowLlm {
    async fn generate(
        &self,
        _prompt: &str,
        _system_prompt: &str,
    ) -> Result<domain::ports::llm_service::LlmResponse, DomainError> {
        tokio::time::sleep(self.0).await;
        Ok(domain::ports::llm_service::LlmResponse {
            content: APPROVE.into(),
            model: "slow-model".into(),
            duration_ms: self.0.as_millis() as u64,
        })
    }

    async fn generate_stream(
        &self,
        _prompt: &str,
        _system_prompt: &str,
    ) -> Result<tokio::sync::mpsc::Receiver<domain::ports::llm_service::LlmStreamChunk>, DomainError>
    {
        unimplemented!()
    }

    fn model_name(&self) -> &str {
        "slow-model"
    }

    fn provider(&self) -> &str {
        "gemini"
    }
}

#[tokio::test]
async fn d7_deliberate_emits_heartbeat_after_each_judge() {
    // 2 juges répondent, 1 échoue (JSON invalide) → 3 heartbeats émis malgré l'échec isolé.
    let h = local([APPROVE, "invalide", APPROVE], YAML_STRICT);
    let out = h.uc.execute(&mr_request(&h, SwarmTrigger::MrOpened)).await.unwrap();
    assert!(matches!(out[0], SwarmOutcome::Judged { .. }));

    let run = h.swarm.only();
    assert_eq!(h.swarm.touch_count(&run.id), 3);
}

#[tokio::test]
async fn d7_heartbeat_error_is_non_fatal() {
    let h = local([APPROVE, APPROVE, APPROVE], YAML_STRICT);
    *h.swarm.fail_touch.lock().unwrap() = true;

    let out = h.uc.execute(&mr_request(&h, SwarmTrigger::MrOpened)).await.unwrap();
    assert!(matches!(&out[0], SwarmOutcome::Judged { verdict, .. } if verdict == "approved"));
    assert_eq!(h.swarm.only().status, SwarmRunStatus::Completed);
    assert_eq!(h.mr_repo.reviews.lock().unwrap().len(), 3);
    assert_eq!(h.reporter.states(), vec!["pending", "success"]);
}

#[tokio::test]
async fn d7_cas_lost_to_watchdog_skips_reviews_events_and_final_status() {
    let repo_id = Uuid::new_v4();
    let mut repo = Repository::new(Uuid::new_v4(), "kunai-calc", "Kunai Calc");
    repo.id = repo_id;
    let mr = MergeRequest::new(repo_id, Uuid::new_v4(), 21, "Race watchdog".into(), None, "feat/div".into(), "main".into());
    let mr_repo = Arc::new(MockMrRepo {
        mr: mr.clone(),
        reviews: Mutex::new(vec![]),
        events: Mutex::new(vec![]),
        purged: Mutex::new(vec![]),
    });

    let mut blobs = HashMap::new();
    blobs.insert(("main".to_string(), "jutsu.yml".to_string()), YAML_STRICT.as_bytes().to_vec());
    blobs.insert((HEAD.to_string(), "src/calc.rs".to_string()), b"pub fn div(a: i32, b: i32) -> i32 { a / b }\n".to_vec());
    let vcs = Arc::new(MockVcs::simple(HEAD, blobs, vec![calc_diff()]));

    let swarm = Arc::new(MemSwarmRepo::default());
    let reporter = Arc::new(RecordingReporter::default());
    let racing_llm: Arc<dyn LlmService> = Arc::new(WatchdogRacingLlm {
        response: APPROVE.into(),
        swarm: swarm.clone(),
        reporter: reporter.clone(),
        fired: std::sync::atomic::AtomicBool::new(false),
    });
    let judges = SwarmAgent::ALL
        .iter()
        .map(|agent| SwarmJudge { agent: *agent, llm: racing_llm.clone() })
        .collect();

    let uc = SwarmReviewUseCase::new(
        mr_repo.clone(),
        Arc::new(MockRepoRepo::single(repo)),
        vcs,
        swarm.clone(),
        reporter.clone(),
        judges,
        None,
    );

    let req = SwarmRequest::for_mr(mr.repository_id, mr.id, SwarmTrigger::MrOpened);
    let out = uc.execute(&req).await.unwrap();

    // Le watchdog a expiré le run pendant la délibération → complete() == false :
    // aucune review, aucun event, et le statut commit `error` du watchdog est préservé.
    assert!(matches!(&out[0], SwarmOutcome::Failed { error, .. } if error.contains("watchdog")));
    assert_eq!(swarm.only().status, SwarmRunStatus::Failed);
    assert!(mr_repo.reviews.lock().unwrap().is_empty(), "aucune review ne doit être écrite après expiration");
    assert!(mr_repo.events.lock().unwrap().is_empty(), "aucun event ne doit être écrit après expiration");
    assert_eq!(reporter.states(), vec!["pending", "error"]);
}

#[tokio::test]
async fn d7_cas_lost_when_all_judges_fail_skips_duplicate_error_status() {
    let repo_id = Uuid::new_v4();
    let mut repo = Repository::new(Uuid::new_v4(), "kunai-calc", "Kunai Calc");
    repo.id = repo_id;
    let mr = MergeRequest::new(repo_id, Uuid::new_v4(), 22, "Race fail".into(), None, "feat/div".into(), "main".into());
    let mr_repo = Arc::new(MockMrRepo {
        mr: mr.clone(),
        reviews: Mutex::new(vec![]),
        events: Mutex::new(vec![]),
        purged: Mutex::new(vec![]),
    });

    let mut blobs = HashMap::new();
    blobs.insert(("main".to_string(), "jutsu.yml".to_string()), YAML_STRICT.as_bytes().to_vec());
    blobs.insert((HEAD.to_string(), "src/calc.rs".to_string()), b"pub fn div(a: i32, b: i32) -> i32 { a / b }\n".to_vec());
    let vcs = Arc::new(MockVcs::simple(HEAD, blobs, vec![calc_diff()]));

    let swarm = Arc::new(MemSwarmRepo::default());
    let reporter = Arc::new(RecordingReporter::default());
    let racing_llm: Arc<dyn LlmService> = Arc::new(WatchdogRacingLlm {
        response: "pas du json".into(),
        swarm: swarm.clone(),
        reporter: reporter.clone(),
        fired: std::sync::atomic::AtomicBool::new(false),
    });
    let judges = SwarmAgent::ALL
        .iter()
        .map(|agent| SwarmJudge { agent: *agent, llm: racing_llm.clone() })
        .collect();

    let uc = SwarmReviewUseCase::new(
        mr_repo.clone(),
        Arc::new(MockRepoRepo::single(repo)),
        vcs,
        swarm.clone(),
        reporter.clone(),
        judges,
        None,
    );

    let req = SwarmRequest::for_mr(mr.repository_id, mr.id, SwarmTrigger::MrOpened);
    let out = uc.execute(&req).await.unwrap();

    assert!(matches!(out[0], SwarmOutcome::Failed { .. }));
    // Seulement `pending` + l'`error` du watchdog (pas de second `error` doublon).
    assert_eq!(reporter.states(), vec!["pending", "error"]);
}

#[tokio::test]
async fn d7_custom_agent_timeout_expires_slow_judge() {
    let repo_id = Uuid::new_v4();
    let mut repo = Repository::new(Uuid::new_v4(), "kunai-calc", "Kunai Calc");
    repo.id = repo_id;
    repo.allow_external_llm = true;
    let mr = MergeRequest::new(repo_id, Uuid::new_v4(), 23, "Timeout juge".into(), None, "feat/div".into(), "main".into());
    let mr_repo = Arc::new(MockMrRepo {
        mr: mr.clone(),
        reviews: Mutex::new(vec![]),
        events: Mutex::new(vec![]),
        purged: Mutex::new(vec![]),
    });

    let mut blobs = HashMap::new();
    blobs.insert(("main".to_string(), "jutsu.yml".to_string()), YAML_STRICT.as_bytes().to_vec());
    blobs.insert((HEAD.to_string(), "src/calc.rs".to_string()), b"pub fn div(a: i32, b: i32) -> i32 { a / b }\n".to_vec());
    let vcs = Arc::new(MockVcs::simple(HEAD, blobs, vec![calc_diff()]));

    let fast = SpyLlm::with_response("gemini", "fast-model", APPROVE);
    let slow: Arc<dyn LlmService> = Arc::new(SlowLlm(std::time::Duration::from_millis(250)));
    let judges = vec![
        SwarmJudge { agent: SwarmAgent::Sannin, llm: as_dyn(&fast) },
        SwarmJudge { agent: SwarmAgent::Oracle, llm: slow },
        SwarmJudge { agent: SwarmAgent::Ronin, llm: as_dyn(&fast) },
    ];

    let swarm = Arc::new(MemSwarmRepo::default());
    let reporter = Arc::new(RecordingReporter::default());
    let uc = SwarmReviewUseCase::new(
        mr_repo.clone(),
        Arc::new(MockRepoRepo::single(repo)),
        vcs,
        swarm.clone(),
        reporter.clone(),
        judges,
        None,
    )
    .with_agent_timeout(std::time::Duration::from_millis(40));

    let req = SwarmRequest::for_mr(mr.repository_id, mr.id, SwarmTrigger::MrOpened);
    let out = uc.execute(&req).await.unwrap();

    assert!(matches!(&out[0], SwarmOutcome::Judged { verdict, .. } if verdict == "approved"));
    let run = swarm.only();
    let oracle = run.agent_results.iter().find(|r| r.agent == SwarmAgent::Oracle).unwrap();
    assert_eq!(oracle.status, AgentStatus::Failed);
    assert!(oracle.error.as_deref().unwrap_or("").contains("délai dépassé"));
    assert_eq!(mr_repo.reviews.lock().unwrap().len(), 2);
}

// ── Phase 42-pre V2 — Routage LLM par dépôt, local_gate et cross-repo ─

/// LLM local lent qui mesure la concurrence maximale observée (prouve que
/// `local_gate` sérialise bien les juges dynamiquement routés vers `ollama`).
struct ConcurrencyTrackingOllama {
    response: String,
    delay: std::time::Duration,
    in_flight: std::sync::atomic::AtomicUsize,
    max_in_flight: std::sync::atomic::AtomicUsize,
    calls: std::sync::atomic::AtomicUsize,
}

impl ConcurrencyTrackingOllama {
    fn new(delay: std::time::Duration) -> Arc<Self> {
        Arc::new(Self {
            response: APPROVE.to_string(),
            delay,
            in_flight: std::sync::atomic::AtomicUsize::new(0),
            max_in_flight: std::sync::atomic::AtomicUsize::new(0),
            calls: std::sync::atomic::AtomicUsize::new(0),
        })
    }
}

#[async_trait]
impl LlmService for ConcurrencyTrackingOllama {
    async fn generate(&self, _: &str, _: &str) -> Result<domain::ports::llm_service::LlmResponse, DomainError> {
        use std::sync::atomic::Ordering;
        let current = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_in_flight.fetch_max(current, Ordering::SeqCst);
        self.calls.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(self.delay).await;
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        Ok(domain::ports::llm_service::LlmResponse {
            content: self.response.clone(),
            model: "granite3-dense:2b".to_string(),
            duration_ms: self.delay.as_millis() as u64,
        })
    }
    async fn generate_stream(
        &self,
        _: &str,
        _: &str,
    ) -> Result<tokio::sync::mpsc::Receiver<domain::ports::llm_service::LlmStreamChunk>, DomainError> {
        let (_tx, rx) = tokio::sync::mpsc::channel(1);
        Ok(rx)
    }
    fn model_name(&self) -> &str {
        "granite3-dense:2b"
    }
    fn provider(&self) -> &str {
        "ollama"
    }
}

#[tokio::test]
async fn v2_repo_llm_routes_overrides_judges_and_serializes_dynamic_ollama_on_local_gate() {
    use std::sync::atomic::Ordering;

    // Serveur configuré en Gemini par défaut, mais le dépôt force Sannin + Ronin
    // sur Ollama (Oracle reste sur Gemini). `local_gate` doit sérialiser Sannin & Ronin.
    let repo_id = Uuid::new_v4();
    let mut repo = Repository::new(Uuid::new_v4(), "kunai-calc", "Kunai Calc");
    repo.id = repo_id;
    repo.allow_external_llm = true;
    repo.llm_routes = RepoLlmRoutes {
        sannin: Some(LlmRoute::Ollama),
        ronin: Some(LlmRoute::Ollama),
        ..Default::default()
    };

    let mr = MergeRequest::new(repo_id, Uuid::new_v4(), 30, "V2 gate".into(), None, "feat/div".into(), "main".into());
    let mr_repo = Arc::new(MockMrRepo {
        mr: mr.clone(),
        reviews: Mutex::new(vec![]),
        events: Mutex::new(vec![]),
        purged: Mutex::new(vec![]),
    });

    let mut blobs = HashMap::new();
    blobs.insert(("main".to_string(), "jutsu.yml".to_string()), YAML_STRICT.as_bytes().to_vec());
    blobs.insert((HEAD.to_string(), "src/calc.rs".to_string()), b"pub fn div(a: i32, b: i32) -> i32 { a / b }\n".to_vec());
    let vcs = Arc::new(MockVcs::simple(HEAD, blobs, vec![calc_diff()]));

    let gemini = SpyLlm::with_response("gemini", "gemini-flash", APPROVE);
    let local_ollama = ConcurrencyTrackingOllama::new(std::time::Duration::from_millis(40));
    let local_dyn: Arc<dyn LlmService> = local_ollama.clone();

    let judges = SwarmAgent::ALL
        .iter()
        .map(|agent| SwarmJudge { agent: *agent, llm: as_dyn(&gemini) })
        .collect();
    let router = MockLlmRouter::new(
        [
            (LlmRoute::Gemini, as_dyn(&gemini)),
            (LlmRoute::Ollama, local_dyn.clone()),
        ],
        Some(local_dyn.clone()),
    );

    let swarm = Arc::new(MemSwarmRepo::default());
    let reporter = Arc::new(RecordingReporter::default());
    let uc = SwarmReviewUseCase::new(
        mr_repo,
        Arc::new(MockRepoRepo::single(repo)),
        vcs,
        swarm.clone(),
        reporter,
        judges,
        Some(local_dyn),
    )
    .with_llm_router(router);

    let out = uc
        .execute(&SwarmRequest::for_mr(repo_id, mr.id, SwarmTrigger::MrOpened))
        .await
        .unwrap();
    assert!(matches!(&out[0], SwarmOutcome::Judged { verdict, .. } if verdict == "approved"));

    // Oracle est resté sur Gemini (1 appel) ; Sannin + Ronin sont passés par Ollama (2 appels),
    // strictement sérialisés par `local_gate` (max_in_flight == 1).
    assert_eq!(gemini.calls(), 1, "seul Oracle devait utiliser Gemini");
    assert_eq!(local_ollama.calls.load(Ordering::SeqCst), 2, "Sannin et Ronin devaient passer sur Ollama");
    assert_eq!(
        local_ollama.max_in_flight.load(Ordering::SeqCst),
        1,
        "local_gate doit sérialiser les juges Ollama routés dynamiquement"
    );
}

#[tokio::test]
async fn v2_privacy_shield_blocks_external_route_override_when_allow_external_is_false() {
    let repo_id = Uuid::new_v4();
    let mut repo = Repository::new(Uuid::new_v4(), "kunai-calc", "Kunai Calc");
    repo.id = repo_id;
    repo.allow_external_llm = false;
    repo.llm_routes = RepoLlmRoutes {
        default: Some(LlmRoute::Gemini),
        ..Default::default()
    };

    let mr = MergeRequest::new(repo_id, Uuid::new_v4(), 31, "V2 shield".into(), None, "feat/div".into(), "main".into());
    let mr_repo = Arc::new(MockMrRepo {
        mr: mr.clone(),
        reviews: Mutex::new(vec![]),
        events: Mutex::new(vec![]),
        purged: Mutex::new(vec![]),
    });

    let mut blobs = HashMap::new();
    blobs.insert(("main".to_string(), "jutsu.yml".to_string()), YAML_STRICT.as_bytes().to_vec());
    blobs.insert((HEAD.to_string(), "src/calc.rs".to_string()), b"pub fn div(a: i32, b: i32) -> i32 { a / b }\n".to_vec());
    let vcs = Arc::new(MockVcs::simple(HEAD, blobs, vec![calc_diff()]));

    let gemini = SpyLlm::with_response("gemini", "gemini-flash", APPROVE);
    let ollama = SpyLlm::with_response("ollama", "granite3-dense:2b", APPROVE);
    let judges = SwarmAgent::ALL
        .iter()
        .map(|agent| SwarmJudge { agent: *agent, llm: as_dyn(&ollama) })
        .collect();
    let router = MockLlmRouter::new(
        [
            (LlmRoute::Gemini, as_dyn(&gemini)),
            (LlmRoute::Ollama, as_dyn(&ollama)),
        ],
        Some(as_dyn(&ollama)),
    );

    let swarm = Arc::new(MemSwarmRepo::default());
    let reporter = Arc::new(RecordingReporter::default());
    let uc = SwarmReviewUseCase::new(
        mr_repo,
        Arc::new(MockRepoRepo::single(repo)),
        vcs,
        swarm.clone(),
        reporter,
        judges,
        Some(as_dyn(&ollama)),
    )
    .with_llm_router(router);

    let out = uc
        .execute(&SwarmRequest::for_mr(repo_id, mr.id, SwarmTrigger::MrOpened))
        .await
        .unwrap();
    assert!(matches!(&out[0], SwarmOutcome::Judged { verdict, .. } if verdict == "approved"));
    assert_eq!(gemini.calls(), 0, "aucun appel externe quand allow_external_llm = false");
    assert_eq!(ollama.calls(), 3);
    assert!(swarm
        .only()
        .agent_results
        .iter()
        .all(|r| r.privacy_mode.as_deref() == Some("local_fallback")));
}

#[tokio::test]
async fn v2_cross_repo_mr_reads_llm_routes_from_target_repository_not_fork() {
    // Règle cross-repo : le fork tente de forcer `default = gemini` (avec allow_external_llm = true),
    // mais le dépôt cible force `default = ollama` (même si allow_external_llm = true sur la cible).
    // C'est `llm_routes` du dépôt CIBLE qui s'applique.
    let parent_owner = Uuid::new_v4();
    let fork_owner = Uuid::new_v4();
    let mut parent = Repository::new(parent_owner, "kunai-calc", "Kunai Calc");
    parent.allow_external_llm = true;
    parent.llm_routes = RepoLlmRoutes {
        default: Some(LlmRoute::Ollama),
        ..Default::default()
    };
    let mut fork = Repository::new(fork_owner, "kunai-calc", "Kunai Calc Fork");
    fork.forked_from_id = Some(parent.id);
    fork.allow_external_llm = true;
    fork.llm_routes = RepoLlmRoutes {
        default: Some(LlmRoute::Gemini),
        ..Default::default()
    };

    let mr = MergeRequest::new_cross_repo(
        parent.id,
        fork.id,
        fork_owner,
        32,
        "Cross-repo route".into(),
        None,
        "feat/fork".into(),
        "main".into(),
    );
    let mr_repo = Arc::new(MockMrRepo {
        mr: mr.clone(),
        reviews: Mutex::new(vec![]),
        events: Mutex::new(vec![]),
        purged: Mutex::new(vec![]),
    });

    let mut repos = HashMap::new();
    repos.insert(parent.id, parent.clone());
    repos.insert(fork.id, fork.clone());
    let repo_repo = Arc::new(MockRepoRepo { repos });

    let mut refs_by_repo = HashMap::new();
    refs_by_repo.insert(fork.id, vec![RefInfo { name: "feat/fork".into(), target: HEAD.into(), kind: RefKind::Branch }]);
    refs_by_repo.insert(parent.id, vec![RefInfo { name: "main".into(), target: "0".repeat(40), kind: RefKind::Branch }]);

    let mut blobs_by_repo = HashMap::new();
    blobs_by_repo.insert((parent.id, "main".into(), "jutsu.yml".into()), YAML_STRICT.as_bytes().to_vec());
    blobs_by_repo.insert((parent.id, HEAD.into(), "src/calc.rs".into()), b"pub fn div(a: i32, b: i32) -> i32 { a / b }\n".to_vec());
    let vcs = Arc::new(MockVcs {
        refs_by_repo,
        default_refs: vec![],
        blobs_by_repo,
        blobs: HashMap::new(),
        diffs: vec![calc_diff()],
        initialized: Mutex::new(HashSet::new()),
        require_init: true,
        fetched_forks: Mutex::new(Vec::new()),
    });

    // Serveur par défaut en Gemini ; la cible force Ollama.
    let gemini = SpyLlm::with_response("gemini", "gemini-flash", APPROVE);
    let ollama = SpyLlm::with_response("ollama", "granite3-dense:2b", APPROVE);
    let judges = SwarmAgent::ALL
        .iter()
        .map(|agent| SwarmJudge { agent: *agent, llm: as_dyn(&gemini) })
        .collect();
    let router = MockLlmRouter::new(
        [
            (LlmRoute::Gemini, as_dyn(&gemini)),
            (LlmRoute::Ollama, as_dyn(&ollama)),
        ],
        Some(as_dyn(&ollama)),
    );

    let swarm = Arc::new(MemSwarmRepo::default());
    let reporter = Arc::new(RecordingReporter::default());
    let uc = SwarmReviewUseCase::new(
        mr_repo,
        repo_repo,
        vcs,
        swarm.clone(),
        reporter,
        judges,
        Some(as_dyn(&ollama)),
    )
    .with_llm_router(router);

    let out = uc
        .execute(&SwarmRequest::for_mr(parent.id, mr.id, SwarmTrigger::MrOpened))
        .await
        .unwrap();
    assert!(matches!(&out[0], SwarmOutcome::Judged { verdict, .. } if verdict == "approved"));
    assert_eq!(gemini.calls(), 0, "la route Gemini du fork ne doit jamais s'imposer à la cible");
    assert_eq!(ollama.calls(), 3, "les 3 juges doivent suivre la route Ollama du dépôt cible");
    assert!(swarm
        .only()
        .agent_results
        .iter()
        .all(|r| r.privacy_mode.as_deref() == Some("local")));
}
