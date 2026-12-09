//! Use Case : SwarmReview — Tribunal de Revue Multi-Agents (Phase 43) 🐝⚖️
//!
//! Deuxième outil natif du CI/CD Shinobi. Trois juges IA délibèrent en
//! **Map-Reduce** sur une Merge Request, chacun sous son propre bot :
//!
//! ```text
//! SwarmRequest ─► MR(s) ─► jutsu.yml (branche CIBLE) ─► claim (MR, commit)
//!      │                                                   │
//!      │        ┌──────────── Map (parallèle) ─────────────┤
//!      │        ▼                 ▼                  ▼     │
//!      │   📜 Sannin         🔍 Oracle          😈 Ronin   │  Privacy Shield
//!      │        └──────────── Reduce ──────────────────────┘  par juge
//!      ▼                compute_consensus
//!  3 MrReview signées + swarm_runs + commit status `jutsu/swarm`
//! ```
//!
//! ## Garanties
//! - **Loi du dépôt parent** : `jutsu.yml` est lu sur la branche **cible**
//!   (une MR ne peut pas désactiver son propre jugement — Q2).
//! - **Idempotence** : un jugement par `(MR, commit)` (claim CAS). Une relance
//!   manuelle réinitialise le run et purge ses reviews (Q3).
//! - **Isolation des pannes** : un juge en erreur/timeout n'affecte pas les autres.
//! - **Non bloquant** : le verdict n'empêche pas le merge (Q1) — il se lit
//!   dans le commit status et le bandeau Makimono.
//! - **Le Swarm juge, il ne répare jamais** : aucun résultat ne déclenche le
//!   Kage Bunshin (Tweak 2).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tracing::{info, warn};
use uuid::Uuid;

use domain::entities::actor::SYSTEM_ACTOR_ID;
use domain::entities::llm_routing::{LlmTask, RepoLlmRoutes};
use domain::entities::merge_request::{MergeRequest, MrEvent, MrEventType, MrReview, MrVerdict};
use domain::entities::swarm::{
    compute_consensus, AgentReport, AgentResult, AgentStatus, AgentVerdict, ConsensusRule,
    SwarmAgent, SwarmConfig, SwarmRequest, SwarmRun, SWARM_STATUS_CONTEXT,
};
use domain::errors::DomainError;
use domain::ports::llm_router::LlmRouter;
use domain::ports::llm_service::LlmService;
use domain::ports::mr_repository::MrRepository;
use domain::ports::pipeline_repository::PipelineRepository;
use domain::ports::repo_repository::RepoRepository;
use domain::ports::swarm_repository::{ClaimOutcome, SwarmRepository};
use domain::ports::vcs_engine::{FileDiff, RefKind, VcsEngine};

use super::finalize_pipeline::CommitStatusReporter;
use super::llm_json::parse_llm_json;
use super::llm_privacy::{select_llm, LlmChoice, LOCAL_PROVIDER};
use super::parse_jutsu_config::ParseJutsuConfigUseCase;
use super::swarm_prompts::{
    build_context, diff_paths, mark_out_of_scope, render_review_markdown, reviewable_files,
    system_prompt, MrContextMeta, ReviewFooter, SourceFile,
};
use super::text_budget::MAX_FILE_BYTES_EXTERNAL;

/// Délai maximal de réponse d'un juge.
pub const DEFAULT_AGENT_TIMEOUT: Duration = Duration::from_secs(240);

/// Motif de skip quand le Privacy Shield refuse tous les juges.
pub const SWARM_PRIVACY_SKIP_REASON: &str =
    "🔒 Aucun juge autorisé : LLM externe interdit pour ce dépôt et aucun LLM local";

/// Juge câblé : agent + LLM routé par le Hub d'Agents.
#[derive(Clone)]
pub struct SwarmJudge {
    pub agent: SwarmAgent,
    pub llm: Arc<dyn LlmService>,
}

/// Issue d'un jugement pour une MR.
#[derive(Debug, Clone, PartialEq)]
pub enum SwarmOutcome {
    /// Aucune MR ouverte ne correspond à la demande.
    NoMergeRequest,
    /// Swarm absent / désactivé dans `jutsu.yml` de la branche cible.
    Disabled { mr_id: Uuid, reason: String },
    /// Le déclencheur n'est pas celui configuré (`auto_trigger`).
    NotTriggered { mr_id: Uuid },
    /// Commit obsolète (la tête de la MR a avancé) ou tête introuvable.
    Stale { mr_id: Uuid },
    /// Un jugement existe déjà (en cours ou terminé) sur ce commit.
    Duplicate { mr_id: Uuid, run_id: Uuid },
    /// Jugement rendu.
    Judged { mr_id: Uuid, run_id: Uuid, verdict: String },
    /// Run ignoré (Privacy Shield, diff vide).
    Skipped { mr_id: Uuid, run_id: Uuid, reason: String },
    /// Run en échec (aucun juge n'a répondu, erreur inattendue).
    Failed { mr_id: Uuid, run_id: Uuid, error: String },
}

/// Use case du Tribunal.
pub struct SwarmReviewUseCase {
    mr_repo: Arc<dyn MrRepository>,
    repo_repo: Arc<dyn RepoRepository>,
    vcs: Arc<dyn VcsEngine>,
    swarm_repo: Arc<dyn SwarmRepository>,
    status_reporter: Arc<dyn CommitStatusReporter>,
    judges: HashMap<SwarmAgent, Arc<dyn LlmService>>,
    local_llm: Option<Arc<dyn LlmService>>,
    agent_timeout: Duration,
    /// Sérialise les appels Ollama (un seul modèle local chargé à la fois).
    local_gate: Arc<Semaphore>,
    /// Phase D6 — lookup de pipelines réussis pour le rattrapage `after_stages`
    /// quand une MR est ouverte après que la CI de son commit est déjà verte.
    pipeline_repo: Option<Arc<dyn PipelineRepository>>,
    /// Phase 42-pre V2 — routeur dynamique pour les surcharges `Repository::llm_routes`
    /// (lues sur le dépôt **cible** de la MR).
    llm_router: Option<Arc<dyn LlmRouter>>,
}

impl SwarmReviewUseCase {
    pub fn new(
        mr_repo: Arc<dyn MrRepository>,
        repo_repo: Arc<dyn RepoRepository>,
        vcs: Arc<dyn VcsEngine>,
        swarm_repo: Arc<dyn SwarmRepository>,
        status_reporter: Arc<dyn CommitStatusReporter>,
        judges: Vec<SwarmJudge>,
        local_llm: Option<Arc<dyn LlmService>>,
    ) -> Self {
        Self {
            mr_repo,
            repo_repo,
            vcs,
            swarm_repo,
            status_reporter,
            judges: judges.into_iter().map(|j| (j.agent, j.llm)).collect(),
            local_llm,
            agent_timeout: DEFAULT_AGENT_TIMEOUT,
            local_gate: Arc::new(Semaphore::new(1)),
            pipeline_repo: None,
            llm_router: None,
        }
    }

    /// Ajuste le délai maximal par juge.
    pub fn with_agent_timeout(mut self, timeout: Duration) -> Self {
        self.agent_timeout = timeout;
        self
    }

    /// Phase D6 — Branche le repository de pipelines pour le rattrapage
    /// `after_stages` à l'ouverture d'une MR (`MrOpened`).
    pub fn with_pipeline_repo(mut self, pipeline_repo: Arc<dyn PipelineRepository>) -> Self {
        self.pipeline_repo = Some(pipeline_repo);
        self
    }

    /// Phase 42-pre V2 — Branche le routeur LLM dynamique (surcharges par dépôt cible).
    pub fn with_llm_router(mut self, router: Arc<dyn LlmRouter>) -> Self {
        self.llm_router = Some(router);
        self
    }

    /// Traite une demande de jugement (une ou plusieurs MR).
    pub async fn execute(&self, req: &SwarmRequest) -> Result<Vec<SwarmOutcome>, DomainError> {
        let mrs = self.resolve_mrs(req).await?;
        if mrs.is_empty() {
            return Ok(vec![SwarmOutcome::NoMergeRequest]);
        }
        let mut outcomes = Vec::with_capacity(mrs.len());
        for mr in mrs {
            outcomes.push(self.judge_mr(&mr, req).await?);
        }
        Ok(outcomes)
    }

    /// Phase D6 — S'assure que le workspace VCS d'un dépôt est chargé en mémoire.
    ///
    /// Indispensable en cross-repo (et après un redémarrage) : un push + pipeline
    /// sur un fork n'initialise que le fork, pas le dépôt parent dont on doit
    /// pourtant lire `jutsu.yml` et importer les refs (`fetch_fork_refs`).
    async fn ensure_workspace(&self, repo_id: &Uuid) {
        match self.repo_repo.find_by_id(repo_id).await {
            Ok(Some(repo)) => {
                if let Err(e) = self.vcs.init_workspace(&repo.owner_id, &repo.id).await {
                    warn!(repo_id = %repo_id, error = %e, "🐝 Swarm — init_workspace échoué");
                }
            }
            Ok(None) => {
                warn!(repo_id = %repo_id, "🐝 Swarm — dépôt introuvable pour init_workspace");
            }
            Err(e) => {
                warn!(repo_id = %repo_id, error = %e, "🐝 Swarm — lecture dépôt échouée pour init_workspace");
            }
        }
    }

    /// MR ciblées par la demande (ouvertes uniquement).
    async fn resolve_mrs(&self, req: &SwarmRequest) -> Result<Vec<MergeRequest>, DomainError> {
        if let Some(mr_id) = req.mr_id {
            return Ok(self
                .mr_repo
                .find_by_id(&mr_id)
                .await?
                .filter(|mr| mr.is_open())
                .into_iter()
                .collect());
        }

        let mut mrs: Vec<MergeRequest> = match (&req.source_branch, &req.commit_sha) {
            (Some(branch), _) => self.mr_repo.list_open_by_source(&req.repository_id, branch).await?,
            // after_stages sans `source_branch` (ex. pipeline manuel) :
            // on retrouve les branches qui pointent sur ce commit, puis leurs MR
            // ouvertes (intra-repo ou cross-repo envoyées depuis ce fork).
            (None, Some(sha)) => {
                self.ensure_workspace(&req.repository_id).await;
                let refs = self.vcs.list_refs(&req.repository_id).await.unwrap_or_default();
                let mut found: Vec<MergeRequest> = Vec::new();
                for r in refs.iter().filter(|r| r.kind == RefKind::Branch && &r.target == sha) {
                    for mr in self.mr_repo.list_open_by_source(&req.repository_id, &r.name).await? {
                        if !found.iter().any(|m| m.id == mr.id) {
                            found.push(mr);
                        }
                    }
                }
                found
            }
            (None, None) => return Ok(Vec::new()),
        };

        // Phase D6 — `after_stages` cross-repo sur le dépôt cible :
        // si un pipeline réussit sur le dépôt parent pour un commit vivant sur
        // un fork, `list_refs(&parent)` ne contient pas la branche du fork.
        // On inspecte alors les MR cross-repo ouvertes ciblant `req.repository_id`.
        if req.trigger == domain::entities::swarm::SwarmTrigger::AfterStages {
            if let Some(sha) = req.commit_sha.as_deref() {
                let incoming = self
                    .mr_repo
                    .list_open_cross_repo_by_target(&req.repository_id)
                    .await?;
                for mr in incoming {
                    if mrs.iter().any(|m| m.id == mr.id) {
                        continue;
                    }
                    if let Some(src) = mr.source_repository_id {
                        self.ensure_workspace(&src).await;
                    }
                    if self.source_head(&mr).await.as_deref() == Some(sha) {
                        mrs.push(mr);
                    }
                }
            }
        }

        Ok(mrs)
    }

    /// Phase D6 — Décide si le déclencheur convoque le Tribunal pour cette MR.
    ///
    /// 1. `cfg.accepts(trigger)` : règle directe (`on_mr`, `after_stages`, `manual`).
    /// 2. Rattrapage `after_stages` sur `MrOpened` : si la CI du commit de tête
    ///    est déjà passée `success` avant l'ouverture de la MR (sur la cible ou
    ///    le fork source), le Tribunal est convoqué ; le claim CAS garantit
    ///    toujours une seule délibération en cas de course.
    async fn is_triggered(
        &self,
        mr: &MergeRequest,
        cfg: &SwarmConfig,
        trigger: domain::entities::swarm::SwarmTrigger,
        commit_sha: &str,
    ) -> Result<bool, DomainError> {
        if cfg.accepts(trigger) {
            return Ok(true);
        }
        if !cfg.accepts_when_pipeline_already_green(trigger) {
            return Ok(false);
        }
        let Some(pipeline_repo) = &self.pipeline_repo else {
            return Ok(false);
        };
        if pipeline_repo
            .has_successful_pipeline(&mr.repository_id, commit_sha)
            .await?
        {
            info!(
                mr_id = %mr.id,
                commit = %commit_sha,
                "🐝 Swarm — pipeline cible déjà vert à l'ouverture de la MR (rattrapage after_stages)"
            );
            return Ok(true);
        }
        if let Some(src) = mr.source_repository_id.filter(|s| *s != mr.repository_id) {
            if pipeline_repo.has_successful_pipeline(&src, commit_sha).await? {
                info!(
                    mr_id = %mr.id,
                    source_repo = %src,
                    commit = %commit_sha,
                    "🐝 Swarm — pipeline du fork déjà vert à l'ouverture de la MR (rattrapage after_stages)"
                );
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Tête de la branche source (SHA), dans le dépôt source (fork ou local).
    async fn source_head(&self, mr: &MergeRequest) -> Option<String> {
        let source_repo = mr.source_repository_id.unwrap_or(mr.repository_id);
        match self.vcs.list_refs(&source_repo).await {
            Ok(refs) => refs
                .into_iter()
                .find(|r| r.kind == RefKind::Branch && r.name == mr.source_branch)
                .map(|r| r.target),
            Err(e) => {
                warn!(mr_id = %mr.id, error = %e, "🐝 Swarm — refs illisibles");
                None
            }
        }
    }

    /// Configuration Swarm de la branche **cible** (loi du dépôt parent).
    async fn target_config(&self, mr: &MergeRequest) -> Result<SwarmConfig, String> {
        let bytes = self
            .vcs
            .read_blob(&mr.repository_id, &mr.target_branch, "jutsu.yml")
            .await
            .map_err(|_| format!("pas de jutsu.yml sur `{}`", mr.target_branch))?;
        let yaml = String::from_utf8_lossy(&bytes);
        match ParseJutsuConfigUseCase::new().parse_swarm_only(&yaml) {
            Ok(Some(cfg)) => Ok(cfg),
            Ok(None) => Err(format!("swarm désactivé dans jutsu.yml de `{}`", mr.target_branch)),
            Err(e) => Err(format!("bloc swarm invalide : {e}")),
        }
    }

    async fn judge_mr(
        &self,
        mr: &MergeRequest,
        req: &SwarmRequest,
    ) -> Result<SwarmOutcome, DomainError> {
        // Phase D6 — Charger/rafraîchir les workspaces VCS (cible + fork si
        // cross-repo) avant `source_head`, `target_config` et `fetch_fork_refs`.
        self.ensure_workspace(&mr.repository_id).await;
        if let Some(src) = mr.source_repository_id.filter(|s| *s != mr.repository_id) {
            self.ensure_workspace(&src).await;
        }

        // 1. Commit jugé = tête actuelle de la MR (un vieux message est ignoré).
        let head = self.source_head(mr).await;
        let commit_sha = match (head, req.commit_sha.as_deref()) {
            (Some(h), Some(asked)) if h != asked => {
                info!(mr_id = %mr.id, head = %h, asked, "🐝 Swarm — commit obsolète, ignoré");
                return Ok(SwarmOutcome::Stale { mr_id: mr.id });
            }
            (Some(h), _) => h,
            (None, Some(asked)) => asked.to_string(),
            (None, None) => return Ok(SwarmOutcome::Stale { mr_id: mr.id }),
        };

        // 2. jutsu.yml de la branche cible (Opt-In).
        let cfg = match self.target_config(mr).await {
            Ok(cfg) => cfg,
            Err(reason) => {
                info!(mr_id = %mr.id, %reason, "🐝 Swarm — non activé");
                return Ok(SwarmOutcome::Disabled { mr_id: mr.id, reason });
            }
        };
        if !self.is_triggered(mr, &cfg, req.trigger, &commit_sha).await? {
            return Ok(SwarmOutcome::NotTriggered { mr_id: mr.id });
        }

        // 3. Claim (MR, commit).
        let candidate = SwarmRun::new(
            mr.repository_id,
            mr.id,
            commit_sha.clone(),
            req.trigger,
            cfg.consensus,
        );
        let run = match self.swarm_repo.claim(&candidate, req.force).await? {
            ClaimOutcome::Claimed { run, reset } => {
                if reset {
                    let purged = self.mr_repo.delete_reviews_by_swarm_run(&run.id).await?;
                    info!(run_id = %run.id, purged, "🐝 Swarm — relance : reviews précédentes purgées");
                }
                run
            }
            ClaimOutcome::AlreadyActive(run) | ClaimOutcome::AlreadyDone(run) => {
                return Ok(SwarmOutcome::Duplicate { mr_id: mr.id, run_id: run.id });
            }
        };

        info!(
            mr_id = %mr.id,
            run_id = %run.id,
            commit = %commit_sha,
            trigger = req.trigger.as_str(),
            consensus = cfg.consensus.as_str(),
            "🐝⚖️ Le Tribunal est convoqué"
        );
        if !self.swarm_repo.mark_running(&run.id).await? {
            warn!(
                run_id = %run.id,
                "⏰🐝 Swarm — transition queued→running refusée (run déjà expiré/traité)"
            );
            return Ok(SwarmOutcome::Duplicate { mr_id: mr.id, run_id: run.id });
        }
        self.report(mr, &commit_sha, "pending", "🐝 Le Tribunal délibère…").await;

        // 4. Délibération — toute erreur inattendue finalise le run en échec.
        match self.deliberate(mr, &run, &cfg, &commit_sha).await {
            Ok(outcome) => Ok(outcome),
            Err(e) => {
                let error = format!("Erreur du Tribunal : {e}");
                warn!(run_id = %run.id, %error, "🐝 Swarm — échec");
                if self.swarm_repo.fail(&run.id, &error, &[]).await? {
                    self.report(mr, &commit_sha, "error", "⚠️ Le Tribunal n'a pas pu délibérer").await;
                } else {
                    warn!(
                        run_id = %run.id,
                        "⏰🐝 Swarm — échec non publié : run déjà finalisé (watchdog ?)"
                    );
                }
                Ok(SwarmOutcome::Failed { mr_id: mr.id, run_id: run.id, error })
            }
        }
    }

    async fn deliberate(
        &self,
        mr: &MergeRequest,
        run: &SwarmRun,
        cfg: &SwarmConfig,
        commit_sha: &str,
    ) -> Result<SwarmOutcome, DomainError> {
        // a. Routage par dépôt CIBLE (Phase 42-pre V2) + Privacy Shield par juge —
        //    AVANT toute lecture de code. En cross-repo, `allow_external_llm` et
        //    `llm_routes` sont toujours lus sur le dépôt cible (`mr.repository_id`).
        let (allow_external, repo_routes) = match self.repo_repo.find_by_id(&mr.repository_id).await {
            Ok(Some(repo)) => (repo.allow_external_llm, repo.llm_routes),
            _ => (false, RepoLlmRoutes::default()), // Fail-Closed
        };
        let mut results: Vec<AgentResult> = Vec::new();
        let mut chosen: Vec<(SwarmAgent, Arc<dyn LlmService>, &'static str)> = Vec::new();
        for agent in &cfg.agents {
            let task = swarm_agent_task(*agent);
            let candidate = match (repo_routes.for_task(task), self.llm_router.as_ref()) {
                (Some(route), Some(router)) => router.resolve_for_task(task, Some(route)),
                _ => self.judges.get(agent).cloned(),
            };
            let Some(routed) = candidate else {
                results.push(AgentResult::skipped(*agent, "juge non configuré sur ce serveur"));
                continue;
            };
            match select_llm(agent.display_name(), &routed, self.local_llm.as_ref(), allow_external) {
                LlmChoice::Use { llm, mode } => chosen.push((*agent, llm, privacy_label(mode))),
                LlmChoice::Denied => results.push(AgentResult::skipped(
                    *agent,
                    "🔒 LLM externe non autorisé et aucun LLM local",
                )),
            }
        }
        if chosen.is_empty() {
            if self.swarm_repo.skip(&run.id, SWARM_PRIVACY_SKIP_REASON, &results).await? {
                self.report(mr, commit_sha, "error", "🔒 Tribunal ignoré : aucun juge autorisé").await;
            }
            return Ok(SwarmOutcome::Skipped {
                mr_id: mr.id,
                run_id: run.id,
                reason: SWARM_PRIVACY_SKIP_REASON.to_string(),
            });
        }

        // b. Diff merge-base → source.
        let source_ref = match mr.source_repository_id {
            Some(src) => {
                self.vcs.fetch_fork_refs(&mr.repository_id, &src).await?;
                format!("fork-{}/{}", src, mr.source_branch)
            }
            None => mr.source_branch.clone(),
        };
        let diffs = self
            .vcs
            .diff_merge_base(&mr.repository_id, &source_ref, &mr.target_branch)
            .await?;
        if diffs.is_empty() {
            let reason = "Aucun changement à juger".to_string();
            if self.swarm_repo.skip(&run.id, &reason, &results).await? {
                self.report(mr, commit_sha, "success", "🐝 Aucun changement à juger").await;
            }
            return Ok(SwarmOutcome::Skipped { mr_id: mr.id, run_id: run.id, reason });
        }
        let sources = self.read_sources(mr, commit_sha, &diffs).await;
        let paths = diff_paths(&diffs);
        let related = self.read_related(mr, commit_sha, &sources, &paths).await;
        let meta = MrContextMeta {
            number: mr.number,
            title: &mr.title,
            description: mr.description.as_deref(),
            source_branch: &mr.source_branch,
            target_branch: &mr.target_branch,
        };

        // c. Map — juges en parallèle (Ollama sérialisé par sémaphore).
        let mut set = JoinSet::new();
        for (agent, llm, privacy) in chosen {
            let prompt = build_context(&meta, &diffs, &sources, &related, llm.provider());
            let gate = (llm.provider() == LOCAL_PROVIDER).then(|| self.local_gate.clone());
            let timeout = self.agent_timeout;
            set.spawn(run_judge(agent, llm, privacy, prompt, gate, timeout));
        }
        while let Some(joined) = set.join_next().await {
            match joined {
                Ok(mut result) => {
                    if let Some(report) = result.report.as_mut() {
                        mark_out_of_scope(report, &paths);
                    }
                    results.push(result);
                }
                Err(e) => warn!(run_id = %run.id, error = %e, "🐝 Swarm — tâche de juge interrompue"),
            }
            // Phase D7 — Heartbeat : rafraîchit `updated_at` à la fin de chaque juge
            // pour prouver au watchdog que la délibération progresse (Ollama sérialisé).
            match self.swarm_repo.touch_running(&run.id).await {
                Ok(true) => {}
                Ok(false) => warn!(
                    run_id = %run.id,
                    "⏰🐝 Swarm — heartbeat ignoré : le run n'est plus `running` (expiré par le watchdog ?)"
                ),
                Err(e) => warn!(
                    run_id = %run.id,
                    error = %e,
                    "⚠️🐝 Swarm — heartbeat `touch_running` échoué (non fatal)"
                ),
            }
        }
        results.sort_by_key(|r| r.agent);

        // d. Reduce.
        let outcome = compute_consensus(cfg.consensus, &results);
        let Some(verdict) = outcome.verdict else {
            let error = "Aucun juge n'a pu délibérer".to_string();
            if self.swarm_repo.fail(&run.id, &error, &results).await? {
                self.report(mr, commit_sha, outcome.commit_state.as_str(), &outcome.description).await;
            } else {
                warn!(
                    run_id = %run.id,
                    "⏰🐝 Swarm — CAS `fail` refusé (run déjà expiré/finalisé), statut commit ignoré"
                );
            }
            return Ok(SwarmOutcome::Failed { mr_id: mr.id, run_id: run.id, error });
        };

        // e. Finalisation CAS AVANT toute publication (Phase D7) :
        // si le watchdog a expiré le run pendant la délibération, `complete()`
        // retourne `false` (`WHERE status = 'running'`) → on n'écrit aucune
        // `MrReview` / `MrEvent` et on n'écrase pas le statut commit `error`.
        let won = self
            .swarm_repo
            .complete(&run.id, Some(verdict), outcome.combined_score, &results)
            .await?;
        if !won {
            let error = "Délibération expirée avant finalisation (watchdog)".to_string();
            warn!(
                run_id = %run.id,
                mr_id = %mr.id,
                verdict = verdict.as_str(),
                "⏰🐝 Swarm — CAS `complete` refusé (run déjà expiré/finalisé), reviews et statut commit ignorés"
            );
            return Ok(SwarmOutcome::Failed { mr_id: mr.id, run_id: run.id, error });
        }

        // f. Une review signée par juge ayant répondu (non fatal après CAS acquis :
        // le statut commit final doit toujours être publié).
        let run_id_str = run.id.to_string();
        let advisory = cfg.consensus == ConsensusRule::Advisory;
        for r in results.iter().filter(|r| r.status == AgentStatus::Responded) {
            let (Some(report), Some(agent_verdict)) = (r.report.as_ref(), r.verdict) else {
                continue;
            };
            let footer = ReviewFooter {
                run_id: &run_id_str,
                model: r.model.as_deref(),
                privacy_mode: r.privacy_mode.as_deref(),
                advisory,
            };
            let body = render_review_markdown(r.agent, agent_verdict, report, &footer);
            let mr_verdict = review_verdict(agent_verdict, advisory);
            let bot = r.agent.actor_id();
            let review = MrReview::new(mr.id, bot, mr_verdict, Some(body)).with_swarm_run(run.id);
            if let Err(e) = self.mr_repo.save_review(&review).await {
                warn!(
                    run_id = %run.id,
                    agent = r.agent.as_str(),
                    error = %e,
                    "🐝 Swarm — review non enregistrée"
                );
                continue;
            }
            let event = MrEvent::new(
                mr.id,
                bot,
                event_type(mr_verdict),
                serde_json::json!({
                    "verdict": mr_verdict.as_sql_str(),
                    "review_id": review.id,
                    "swarm_run_id": run.id,
                    "agent": r.agent.as_str(),
                    "score": report.score_10(),
                }),
            );
            if let Err(e) = self.mr_repo.save_event(&event).await {
                warn!(run_id = %run.id, error = %e, "🐝 Swarm — événement de timeline non enregistré");
            }
        }

        // g. Commit status final.
        self.report(mr, commit_sha, outcome.commit_state.as_str(), &outcome.description).await;
        info!(
            run_id = %run.id,
            verdict = verdict.as_str(),
            score = ?outcome.combined_score,
            "🐝⚖️ Le Tribunal a rendu son verdict"
        );
        Ok(SwarmOutcome::Judged {
            mr_id: mr.id,
            run_id: run.id,
            verdict: verdict.as_str().to_string(),
        })
    }

    /// Fichiers complets (version de la tête) des fichiers du diff.
    async fn read_sources(
        &self,
        mr: &MergeRequest,
        commit_sha: &str,
        diffs: &[FileDiff],
    ) -> Vec<SourceFile> {
        let mut out = Vec::new();
        for d in reviewable_files(diffs) {
            match self.vcs.read_blob(&mr.repository_id, commit_sha, &d.path).await {
                Ok(bytes) if bytes.len() <= MAX_FILE_BYTES_EXTERNAL * 4 && !bytes.contains(&0) => {
                    out.push(SourceFile {
                        path: d.path.clone(),
                        content: String::from_utf8_lossy(&bytes).into_owned(),
                    });
                }
                Ok(_) => {} // binaire ou énorme : le diff suffit
                Err(e) => warn!(path = %d.path, error = %e, "🐝 Swarm — fichier illisible, diff seul"),
            }
        }
        out
    }

    /// Fichiers liés au diff (modules déclarés, imports, tests voisins) —
    /// Phase 43-D : évite qu'un juge conclue à l'absence de tests situés
    /// hors du diff. Les candidats inexistants sont ignorés silencieusement.
    /// Phase D5 — lecture factorisée dans `related_context` (partagée avec l'Oracle).
    async fn read_related(
        &self,
        mr: &MergeRequest,
        commit_sha: &str,
        sources: &[SourceFile],
        diff_paths: &std::collections::HashSet<String>,
    ) -> Vec<SourceFile> {
        let out = super::related_context::read_related_files(
            self.vcs.as_ref(),
            &mr.repository_id,
            commit_sha,
            sources,
            diff_paths,
        )
        .await;
        if !out.is_empty() {
            tracing::debug!(
                mr_id = %mr.id,
                related = ?out.iter().map(|s| s.path.as_str()).collect::<Vec<_>>(),
                "🐝 Swarm — fichiers liés joints au contexte"
            );
        }
        out
    }

    /// Commit status `jutsu/swarm` (non fatal).
    async fn report(&self, mr: &MergeRequest, commit_sha: &str, state: &str, description: &str) {
        if let Err(e) = self
            .status_reporter
            .report(
                SYSTEM_ACTOR_ID,
                mr.repository_id,
                commit_sha,
                state,
                SWARM_STATUS_CONTEXT,
                Some(description.to_string()),
            )
            .await
        {
            warn!(mr_id = %mr.id, error = %e, "🐝 Swarm — commit status non publié");
        }
    }
}

/// Exécute un juge (tâche isolée : ses erreurs restent les siennes).
async fn run_judge(
    agent: SwarmAgent,
    llm: Arc<dyn LlmService>,
    privacy: &'static str,
    prompt: String,
    gate: Option<Arc<Semaphore>>,
    timeout: Duration,
) -> AgentResult {
    let _permit = match &gate {
        Some(g) => g.clone().acquire_owned().await.ok(),
        None => None,
    };
    let start = Instant::now();
    let system = system_prompt(agent);
    let call = tokio::time::timeout(timeout, llm.generate_json(&prompt, &system)).await;
    let duration_ms = start.elapsed().as_millis() as u64;

    let mut result = match call {
        Err(_) => AgentResult::failed(agent, format!("⏱️ délai dépassé ({} s)", timeout.as_secs())),
        Ok(Err(e)) => AgentResult::failed(agent, format!("erreur LLM : {e}")),
        Ok(Ok(resp)) => match parse_llm_json::<AgentReport>(&resp.content, agent.display_name()) {
            Ok(report) => {
                let mut r = AgentResult::responded(agent, report);
                r.model = Some(resp.model);
                r
            }
            Err(e) => AgentResult::failed(agent, e.to_string()),
        },
    };
    if result.model.is_none() {
        result.model = Some(llm.model_name().to_string());
    }
    result.provider = Some(llm.provider().to_string());
    result.privacy_mode = Some(privacy.to_string());
    result.duration_ms = duration_ms;
    info!(
        agent = agent.as_str(),
        status = ?result.status,
        verdict = ?result.verdict,
        duration_ms,
        "🐝 Juge {} {}",
        agent.emoji(),
        agent.display_name()
    );
    result
}

fn privacy_label(mode: super::llm_privacy::PrivacyMode) -> &'static str {
    use super::llm_privacy::PrivacyMode;
    match mode {
        PrivacyMode::Local => "local",
        PrivacyMode::ExternalAllowed => "external_allowed",
        PrivacyMode::LocalFallback => "local_fallback",
    }
}

/// Verdict de la `MrReview` signée par le juge.
///
/// En mode `advisory`, toutes les reviews sont consultatives (`comment`).
pub fn review_verdict(v: AgentVerdict, advisory: bool) -> MrVerdict {
    if advisory {
        return MrVerdict::Comment;
    }
    match v {
        AgentVerdict::Approve => MrVerdict::Approve,
        AgentVerdict::RequestChanges => MrVerdict::ChangesRequested,
        AgentVerdict::Comment => MrVerdict::Comment,
    }
}

fn swarm_agent_task(agent: SwarmAgent) -> LlmTask {
    match agent {
        SwarmAgent::Sannin => LlmTask::Sannin,
        SwarmAgent::Oracle => LlmTask::Oracle,
        SwarmAgent::Ronin => LlmTask::Ronin,
    }
}

fn event_type(v: MrVerdict) -> MrEventType {
    match v {
        MrVerdict::Approve => MrEventType::Approved,
        MrVerdict::ChangesRequested => MrEventType::ChangesRequested,
        MrVerdict::Comment => MrEventType::Reviewed,
    }
}

/// Publie une demande de jugement sans bloquer l'appelant (non fatal).
///
/// Utilisé par les déclencheurs : création de MR (humaine, cross-repo,
/// auto-fix Kage Bunshin), Sync Hook (push), fin de pipeline (after_stages).
/// Le consumer décide ensuite, selon `jutsu.yml` de la branche cible, si le
/// Tribunal siège réellement.
pub fn request_swarm_fire_and_forget(
    publisher: &Option<Arc<dyn domain::ports::event_publisher::EventPublisher>>,
    request: SwarmRequest,
) {
    let Some(publisher) = publisher.clone() else {
        return;
    };
    tokio::spawn(async move {
        if let Err(e) = publisher.publish_swarm_requested(&request).await {
            warn!(
                repository_id = %request.repository_id,
                trigger = request.trigger.as_str(),
                error = %e,
                "⚠️ Demande Swarm non publiée (non-fatal)"
            );
        }
    });
}

/// Watchdog du Tribunal : expire les runs `queued|running` inactifs et publie
/// `error` sur `jutsu/swarm` (sinon le commit resterait « pending » à vie
/// après un crash du worker). Retourne le nombre de runs expirés.
pub async fn expire_stale_swarm_runs(
    swarm_repo: &dyn SwarmRepository,
    reporter: &dyn CommitStatusReporter,
    older_than: Duration,
) -> Result<usize, DomainError> {
    let expired = swarm_repo.expire_stale(older_than).await?;
    for run in &expired {
        warn!(
            run_id = %run.id,
            mr_id = %run.mr_id,
            commit = %run.commit_sha,
            "⏰🐝 Swarm — run expiré par le watchdog"
        );
        if let Err(e) = reporter
            .report(
                SYSTEM_ACTOR_ID,
                run.repository_id,
                &run.commit_sha,
                "error",
                SWARM_STATUS_CONTEXT,
                Some("⏰ Délibération expirée (watchdog)".to_string()),
            )
            .await
        {
            warn!(run_id = %run.id, error = %e, "🐝 Swarm — commit status d'expiration non publié");
        }
    }
    Ok(expired.len())
}

#[cfg(test)]
#[path = "swarm_review_test.rs"]
mod tests;
