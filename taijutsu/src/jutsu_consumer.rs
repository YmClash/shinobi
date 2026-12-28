//! Consumer Kafka — JutsuConsumer (Phase 40 — Jutsu Runner Natif) 🥷⚡
//!
//! Écoute le topic `shinobi.jutsu.pipeline` et dispatch les événements
//! vers un pool de workers qui exécutent les pipelines CI/CD natifs.
//!
//! ## Architecture
//! ```text
//! Kafka Topic → JutsuConsumer → mpsc channel → Worker Pool
//!   ↓                                              ↓
//! Messages JSON                              RunPipelineUseCase
//! ```
//!
//! ## Pattern
//! - Consumer Kafka rdkafka (`StreamConsumer`)
//! - mpsc bounded channel pour découpler la consommation des workers
//! - Chaque worker : parse jutsu.yml → valide → exécute le pipeline
//! - Workspace éphémère via `tempfile::TempDir` (Vegapunk Tweak #1)
//! - Graceful shutdown via `CancellationToken`
//!
//! ## Idempotence (Phase 42-pre-Fix)
//! `auto.offset.reset = earliest` + garde avant exécution :
//! - message avec `pipeline_id` → ignoré si le pipeline n'est plus `queued` ;
//! - message auto (push…) → ignoré si `EXISTS` un pipeline pour le triplet
//!   exact (dépôt, commit, trigger) — sans fenêtre ni limite —, doublé par
//!   l'index unique partiel `uq_pipelines_repo_commit_trigger_auto` (032)
//!   qui ferme la course entre deux workers.

use std::path::PathBuf;
use std::sync::Arc;

use rdkafka::config::ClientConfig;
use rdkafka::consumer::{CommitMode, Consumer, StreamConsumer};
use rdkafka::message::Message;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};
use uuid::Uuid;

use application::use_cases::parse_jutsu_config::ParseJutsuConfigUseCase;
use application::use_cases::run_pipeline::RunPipelineUseCase;
use domain::entities::pipeline::{PipelineStatus, TriggerEvent};
use domain::entities::poll_interval::{
    channel_buffer_size, clamp_poll_interval_ms, effective_worker_count,
    DEFAULT_SESSION_TIMEOUT_MS,
};
use domain::errors::DomainError;
use domain::ports::pipeline_repository::PipelineRepository;
use domain::ports::repo_repository::RepoRepository;
use domain::ports::vcs_engine::VcsEngine;

/// Message reçu depuis Kafka pour déclencher un pipeline.
#[derive(Debug, Clone)]
struct PipelineRequest {
    repository_id: Uuid,
    commit_id: String,
    trigger_event: String,
    /// Phase 40-E-Fix : UUID du pipeline pré-créé par le trigger endpoint.
    /// Some pour les manual triggers, None pour les git push auto-triggers.
    pipeline_id: Option<Uuid>,
    /// Phase D1 — branche déclenchante, normalisée (sans `refs/heads/`).
    ref_name: Option<String>,
}

/// Consumer Kafka pour le Jutsu Runner.
///
/// Écoute le topic `shinobi.jutsu.pipeline` et dispatch les pipelines
/// vers un pool de workers.
pub struct JutsuConsumer {
    consumer: StreamConsumer,
    cancel_token: CancellationToken,
}

impl JutsuConsumer {
    /// Crée un nouveau JutsuConsumer.
    ///
    /// # Arguments
    /// - `brokers` : liste de brokers Kafka
    /// - `topic` : topic à écouter (ex: "shinobi.jutsu.pipeline")
    /// - `group` : consumer group (ex: "shinobi-jutsu-runner")
    /// - `max_poll_interval_ms` : budget Kafka avant rebalance (Phase D7)
    /// - `cancel_token` : token de shutdown gracieux
    pub fn new(
        brokers: &str,
        topic: &str,
        group: &str,
        max_poll_interval_ms: u64,
        cancel_token: CancellationToken,
    ) -> Result<Self, domain::errors::DomainError> {
        let max_poll_interval_ms = clamp_poll_interval_ms(max_poll_interval_ms);
        let consumer: StreamConsumer = ClientConfig::new()
            .set("bootstrap.servers", brokers)
            .set("group.id", group)
            // Phase 42-pre-Fix : `earliest` (sans offset commité uniquement) —
            // les replays sont neutralisés par la garde d'idempotence.
            .set("auto.offset.reset", "earliest")
            .set("enable.auto.commit", "false")
            // Phase D7 — éviter PollExceeded (300 s par défaut) sur les pipelines longs.
            .set("session.timeout.ms", DEFAULT_SESSION_TIMEOUT_MS.to_string())
            .set("max.poll.interval.ms", max_poll_interval_ms.to_string())
            .create()
            .map_err(|e| {
                domain::errors::DomainError::Internal(format!(
                    "Jutsu Kafka consumer creation failed: {e}"
                ))
            })?;

        consumer.subscribe(&[topic]).map_err(|e| {
            domain::errors::DomainError::Internal(format!("Jutsu Kafka subscribe failed: {e}"))
        })?;

        info!(
            brokers = %brokers,
            topic = %topic,
            group = %group,
            max_poll_interval_ms,
            "🥷 JutsuConsumer initialisé"
        );

        Ok(Self {
            consumer,
            cancel_token,
        })
    }

    /// Lance la boucle de consommation avec un pool de workers.
    ///
    /// # Vegapunk Tweaks intégrés
    /// - **#1** : Workspace éphémère via `tempfile::TempDir` (cross-platform)
    /// - **#3** : `jj workspace forget` avant nettoyage (TODO: à implémenter quand VcsEngine supportera)
    pub async fn run(
        self,
        run_pipeline: Arc<RunPipelineUseCase>,
        parse_config: Arc<ParseJutsuConfigUseCase>,
        vcs_engine: Arc<dyn VcsEngine>,
        repo_repo: Arc<dyn RepoRepository>,
        pipeline_repo: Arc<dyn PipelineRepository>,
        workspace_root: PathBuf,
        worker_count: usize,
    ) {
        let workers = effective_worker_count(worker_count);
        let buffer_size = channel_buffer_size(16, workers);
        let (tx, rx) = mpsc::channel::<PipelineRequest>(buffer_size);
        let rx = Arc::new(tokio::sync::Mutex::new(rx));

        // Spawner les workers
        for worker_id in 0..workers {
            let rx = rx.clone();
            let run_pipeline = run_pipeline.clone();
            let parse_config = parse_config.clone();
            let vcs_engine = vcs_engine.clone();
            let repo_repo = repo_repo.clone();
            let pipeline_repo = pipeline_repo.clone();
            let workspace_root = workspace_root.clone();

            tokio::spawn(async move {
                loop {
                    let request = {
                        let mut guard = rx.lock().await;
                        guard.recv().await
                    };

                    let request = match request {
                        Some(r) => r,
                        None => {
                            info!(worker_id, "🥷 Jutsu Worker arrêté (channel fermé)");
                            break;
                        }
                    };

                    Self::process_request(
                        worker_id,
                        &request,
                        &run_pipeline,
                        &parse_config,
                        &*vcs_engine,
                        &*repo_repo,
                        &*pipeline_repo,
                        &workspace_root,
                    )
                    .await;
                }
            });
        }

        info!(workers, buffer_size, "🥷 Jutsu Worker Pool démarré");

        // Boucle de consommation Kafka
        use futures::StreamExt;
        let mut stream = self.consumer.stream();

        loop {
            tokio::select! {
                _ = self.cancel_token.cancelled() => {
                    info!("🥷 JutsuConsumer — shutdown gracieux");
                    break;
                }
                message = stream.next() => {
                    match message {
                        Some(Ok(msg)) => {
                            if let Some(payload) = msg.payload() {
                                match serde_json::from_slice::<serde_json::Value>(payload) {
                                    Ok(json) => {
                                        let repo_id_str = json["repository_id"].as_str().unwrap_or("");
                                        let commit_id = json["commit_id"].as_str().unwrap_or("").to_string();
                                        let trigger = json["trigger_event"].as_str().unwrap_or("push").to_string();

                                        // Phase 40-E-Fix : extraire le pipeline_id pré-créé (si présent)
                                        let pipeline_id = json["pipeline_id"]
                                            .as_str()
                                            .and_then(|s| Uuid::parse_str(s).ok());

                                        // Phase D1 — branche déclenchante (format canonique).
                                        let ref_name = json["ref_name"]
                                            .as_str()
                                            .map(|r| domain::entities::pipeline::normalize_branch(r).to_string())
                                            .filter(|r| !r.is_empty());

                                        if let Ok(repo_id) = Uuid::parse_str(repo_id_str) {
                                            let request = PipelineRequest {
                                                repository_id: repo_id,
                                                commit_id,
                                                trigger_event: trigger,
                                                pipeline_id,
                                                ref_name,
                                            };

                                            if tx.send(request).await.is_err() {
                                                warn!("⚠️ JutsuConsumer — worker channel fermé");
                                                break;
                                            }
                                        } else {
                                            warn!(
                                                raw_id = %repo_id_str,
                                                "⚠️ JutsuConsumer — repository_id invalide"
                                            );
                                        }
                                    }
                                    Err(e) => {
                                        warn!(error = %e, "⚠️ JutsuConsumer — JSON invalide");
                                    }
                                }
                            }

                            // Commit offset
                            if let Err(e) = self.consumer.commit_message(&msg, CommitMode::Async) {
                                warn!(error = %e, "⚠️ JutsuConsumer — commit offset échoué");
                            }
                        }
                        Some(Err(e)) => {
                            warn!(error = %e, "⚠️ JutsuConsumer — erreur Kafka");
                        }
                        None => {
                            info!("🥷 JutsuConsumer — stream terminé");
                            break;
                        }
                    }
                }
            }
        }
    }

    /// Traite une demande de pipeline individuelle.
    #[allow(clippy::too_many_arguments)]
    async fn process_request(
        worker_id: usize,
        request: &PipelineRequest,
        run_pipeline: &RunPipelineUseCase,
        parse_config: &ParseJutsuConfigUseCase,
        vcs_engine: &dyn VcsEngine,
        repo_repo: &dyn RepoRepository,
        pipeline_repo: &dyn PipelineRepository,
        workspace_root: &PathBuf,
    ) {
        info!(
            worker_id,
            repo_id = %request.repository_id,
            commit_id = %request.commit_id,
            trigger = %request.trigger_event,
            "🥷 Jutsu Worker — traitement pipeline"
        );

        // ── Phase 42-pre-Fix — Garde d'idempotence (replays Kafka) ──
        if Self::is_duplicate(request, pipeline_repo).await {
            return;
        }

        // 0. Résoudre owner_id et initialiser le workspace VCS
        //    init_workspace est idempotent — si déjà chargé, c'est un no-op.
        let repository = match repo_repo.find_by_id(&request.repository_id).await {
            Ok(Some(r)) => r,
            Ok(None) => {
                warn!(
                    repo_id = %request.repository_id,
                    "⚠️ Repository introuvable en BDD — pipeline ignoré"
                );
                return;
            }
            Err(e) => {
                warn!(
                    repo_id = %request.repository_id,
                    error = %e,
                    "⚠️ Erreur BDD lors de la résolution du repository"
                );
                return;
            }
        };

        if let Err(e) = vcs_engine
            .init_workspace(&repository.owner_id, &request.repository_id)
            .await
        {
            warn!(
                repo_id = %request.repository_id,
                owner_id = %repository.owner_id,
                error = %e,
                "⚠️ Impossible d'initialiser le workspace VCS — pipeline ignoré"
            );
            Self::abort_if_precreated(request, run_pipeline, "workspace VCS indisponible").await;
            return;
        }

        // 1. Lire le jutsu.yml depuis le dépôt
        let yaml_content = match vcs_engine
            .read_blob(&request.repository_id, &request.commit_id, "jutsu.yml")
            .await
        {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(s) => s,
                Err(e) => {
                    warn!(
                        repo_id = %request.repository_id,
                        error = %e,
                        "⚠️ jutsu.yml contient des octets non-UTF8 — ignoré"
                    );
                    Self::abort_if_precreated(request, run_pipeline, "jutsu.yml non UTF-8").await;
                    return;
                }
            },
            Err(e) => {
                warn!(
                    repo_id = %request.repository_id,
                    error = %e,
                    "⚠️ jutsu.yml introuvable ou illisible — pipeline ignoré"
                );
                Self::abort_if_precreated(request, run_pipeline, "jutsu.yml introuvable").await;
                return;
            }
        };

        // 2. Parser et valider le jutsu.yml
        let config = match parse_config.parse_and_validate(&yaml_content) {
            Ok(c) => c,
            Err(e) => {
                warn!(
                    repo_id = %request.repository_id,
                    error = %e,
                    "⚠️ jutsu.yml invalide — pipeline ignoré"
                );
                Self::abort_if_precreated(request, run_pipeline, "jutsu.yml invalide").await;
                return;
            }
        };

        // 3. Vérifier que le trigger correspond
        // Le trigger "manual" bypasse toujours le filtre — c'est l'intérêt
        // du déclenchement CLI (`anbu jutsu trigger`) ou du bouton UI Makimono.
        // Phase D1 — idem pour `kage_bunshin` (règle portée par le domaine).
        let bypass_on_filter =
            TriggerEvent::from_sql(&request.trigger_event).is_some_and(|t| t.bypasses_on_filter());
        if !bypass_on_filter && !config.on.contains(&request.trigger_event) {
            info!(
                repo_id = %request.repository_id,
                trigger = %request.trigger_event,
                allowed = ?config.on,
                "ℹ️ Trigger non listé dans 'on:' — pipeline ignoré"
            );
            Self::abort_if_precreated(request, run_pipeline, "déclencheur non listé dans on:")
                .await;
            return;
        }

        // 4. Créer le workspace éphémère (Vegapunk Tweak #1)
        // Utilise tempfile::TempDir pour la gestion automatique cross-platform
        let temp_dir = match tempfile::TempDir::new() {
            Ok(d) => d,
            Err(e) => {
                error!(
                    error = %e,
                    "❌ Impossible de créer le répertoire temporaire pour le workspace CI"
                );
                Self::abort_if_precreated(
                    request,
                    run_pipeline,
                    "workspace temporaire indisponible",
                )
                .await;
                return;
            }
        };

        // Matérialiser le code source via git clone --shared depuis le bare repo
        // Le bare repo est à : {workspace_root}/{owner_id}/{repo_id}/.jj/repo/store/git
        // Pour V1, on utilise une approche simple : copier les fichiers via read_blob
        // ou git archive. Ici on utilise un git clone local depuis le bare repo.
        let bare_git_path = find_bare_git_path(workspace_root, &request.repository_id);
        let temp_path = temp_dir.path().to_path_buf();

        if let Err(e) =
            checkout_code_to_tempdir(&bare_git_path, &request.commit_id, &temp_path).await
        {
            error!(
                repo_id = %request.repository_id,
                commit_id = %request.commit_id,
                error = %e,
                "❌ Impossible de matérialiser le code dans le workspace éphémère"
            );
            Self::abort_if_precreated(request, run_pipeline, "checkout du commit impossible").await;
            return;
        }

        // 5. Exécuter le pipeline
        // Phase 42-pre-Fix : le commit status est reporté par repository_id
        // (fin du TODO owner="system" / repo_name=repo_id[..8]).
        match run_pipeline
            .execute(
                request.repository_id,
                &request.commit_id,
                &request.trigger_event,
                config.clone(),
                None,
                &temp_path,
                request.pipeline_id, // Phase 40-E-Fix : reprendre le pipeline pré-créé
                request.ref_name.as_deref(), // Phase D1 — garde anti-boucle
            )
            .await
        {
            Ok(pipeline) => {
                info!(
                    worker_id,
                    pipeline_id = %pipeline.id,
                    status = %pipeline.status,
                    "🏁 Pipeline traité par le worker"
                );
            }
            Err(DomainError::Duplicate(msg)) => {
                // Course entre deux workers : l'index unique a tranché.
                info!(
                    worker_id,
                    repo_id = %request.repository_id,
                    reason = %msg,
                    "⏭️ Pipeline doublon rejeté par l'index unique — ignoré"
                );
            }
            Err(e) => {
                error!(
                    worker_id,
                    repo_id = %request.repository_id,
                    error = %e,
                    "❌ Pipeline execution failed"
                );
            }
        }

        // 6. Nettoyage automatique — TempDir::drop() supprime le dossier
        //    Vegapunk Tweak #3 : `jj workspace forget` n'est pas nécessaire ici
        //    car on utilise un git clone local, pas un jj workspace add.
        drop(temp_dir);
    }

    /// Phase D1 — Si la demande porte un pipeline pré-créé (manuel ou Kage
    /// Bunshin), le finalise en `error` au lieu de le laisser `queued` :
    /// sinon son commit status `pending` bloquerait la MR indéfiniment.
    async fn abort_if_precreated(
        request: &PipelineRequest,
        run_pipeline: &RunPipelineUseCase,
        reason: &str,
    ) {
        if let Some(pid) = request.pipeline_id {
            run_pipeline.abort_precreated(&pid, reason).await;
        }
    }

    /// Phase 42-pre-Fix — `true` si la demande a déjà été traitée.
    ///
    /// - Avec `pipeline_id` (trigger REST) : le pipeline doit encore être `queued`.
    /// - Sans `pipeline_id` (push/tag/mr auto) : `EXISTS` exact sur
    ///   (dépôt, commit, trigger), sans fenêtre temporelle.
    /// - `manual` sans `pipeline_id` : jamais doublon (relance légitime).
    ///
    /// En cas d'erreur BDD, on laisse passer (l'index unique reste le filet).
    async fn is_duplicate(
        request: &PipelineRequest,
        pipeline_repo: &dyn PipelineRepository,
    ) -> bool {
        if let Some(pid) = request.pipeline_id {
            return match pipeline_repo.find_by_id(&pid).await {
                Ok(Some(p)) if p.status == PipelineStatus::Queued => false,
                Ok(Some(p)) => {
                    info!(
                        pipeline_id = %pid,
                        status = %p.status,
                        "⏭️ Replay ignoré — pipeline déjà démarré/terminé"
                    );
                    true
                }
                Ok(None) => {
                    warn!(pipeline_id = %pid, "⚠️ Pipeline pré-créé introuvable — demande ignorée");
                    true
                }
                Err(e) => {
                    warn!(error = %e, "⚠️ Garde d'idempotence indisponible — exécution autorisée");
                    false
                }
            };
        }

        let trigger = match TriggerEvent::from_sql(&request.trigger_event) {
            Some(t) => t,
            None => {
                // Phase D1 — repli conservé, mais jamais silencieux.
                warn!(trigger = %request.trigger_event, "⚠️ Déclencheur inconnu — traité comme `manual`");
                TriggerEvent::Manual
            }
        };
        if trigger == TriggerEvent::Manual {
            return false;
        }

        match pipeline_repo
            .exists_for_commit(&request.repository_id, &request.commit_id, &trigger)
            .await
        {
            Ok(true) => {
                info!(
                    repo_id = %request.repository_id,
                    commit_id = %request.commit_id,
                    trigger = %trigger,
                    "⏭️ Replay ignoré — pipeline déjà existant pour ce commit"
                );
                true
            }
            Ok(false) => false,
            Err(e) => {
                warn!(error = %e, "⚠️ Garde d'idempotence indisponible — l'index unique fera foi");
                false
            }
        }
    }
}

/// Trouve le chemin du bare Git repo pour un repo_id donné.
///
/// Cherche le pattern `{workspace_root}/*/{repo_id}/.jj/repo/store/git`
/// dans les sous-dossiers owner_id.
fn find_bare_git_path(workspace_root: &PathBuf, repo_id: &Uuid) -> PathBuf {
    let repo_id_str = repo_id.to_string();

    // Scanner les owner directories
    if let Ok(entries) = std::fs::read_dir(workspace_root) {
        for entry in entries.flatten() {
            let candidate = entry.path().join(&repo_id_str).join(".jj/repo/store/git");
            if candidate.exists() {
                return candidate;
            }
        }
    }

    // Fallback : chemin plat (legacy)
    workspace_root.join(&repo_id_str).join(".jj/repo/store/git")
}

/// Clone le code depuis le bare Git repo vers un dossier temporaire.
///
/// Utilise `git clone --shared --no-checkout` + `git checkout <commit>`.
/// Le `--shared` évite de copier les objets Git (utilise des alternates).
async fn checkout_code_to_tempdir(
    bare_git_path: &PathBuf,
    commit_id: &str,
    temp_dir: &PathBuf,
) -> Result<(), String> {
    let bare_str = bare_git_path
        .to_str()
        .ok_or("bare_git_path contient des caractères non-UTF8")?
        .to_string();
    let temp_str = temp_dir
        .to_str()
        .ok_or("temp_dir contient des caractères non-UTF8")?
        .to_string();
    let commit = commit_id.to_string();

    tokio::task::spawn_blocking(move || {
        // git clone --shared --no-checkout <bare> <tempdir>
        let output = std::process::Command::new("git")
            .args(["clone", "--shared", "--no-checkout", &bare_str, &temp_str])
            .output()
            .map_err(|e| format!("git clone failed: {e}"))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("git clone failed: {stderr}"));
        }

        // git checkout <commit_id>
        let output = std::process::Command::new("git")
            .args(["checkout", &commit])
            .current_dir(&temp_str)
            .output()
            .map_err(|e| format!("git checkout failed: {e}"))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("git checkout {commit} failed: {stderr}"));
        }

        Ok(())
    })
    .await
    .map_err(|e| format!("spawn_blocking join error: {e}"))?
}
