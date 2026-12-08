//! Consumer Kafka — SwarmConsumer (Phase 43 — Tribunal de Revue Multi-Agents) 🐝⚖️
//!
//! Écoute le topic dédié `shinobi.jutsu.swarm` et fait siéger le Tribunal
//! (Sannin, Oracle, Ronin) de manière asynchrone.
//!
//! ## Architecture
//! ```text
//! create_mr / cross-repo / Sync Hook / finalize (after_stages) / Kage Bunshin (Q4)
//!   → publish_swarm_requested()
//!     → Kafka topic `shinobi.jutsu.swarm`
//!       → SwarmConsumer (ce fichier)
//!         → SwarmReviewUseCase::execute()
//!           → 3 MrReview signées + swarm_runs + commit status `jutsu/swarm`
//! ```
//!
//! ## Pattern (calqué sur le `KageBunshinConsumer`)
//! - File **dédiée** : 3 inférences LLM ne bloquent ni le runner Jutsu ni le
//!   Kage Bunshin.
//! - `auto.offset.reset = earliest` + commit manuel ; les replays sont
//!   neutralisés par le claim CAS `(mr_id, commit_sha)` du use case.
//! - Watchdog séparé ([`run_watchdog`]) : expire les runs bloqués et publie
//!   `error` sur `jutsu/swarm`.
//! - **Frontière hermétique** : le Swarm juge, il ne répare jamais — aucune
//!   issue ne publie de demande Kage Bunshin (Tweak 2).

use std::sync::Arc;
use std::time::Duration;

use rdkafka::config::ClientConfig;
use rdkafka::consumer::{CommitMode, Consumer, StreamConsumer};
use rdkafka::message::Message;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

use application::use_cases::finalize_pipeline::CommitStatusReporter;
use application::use_cases::swarm_review::{
    expire_stale_swarm_runs, SwarmOutcome, SwarmReviewUseCase,
};
use domain::entities::poll_interval::{
    channel_buffer_size, clamp_poll_interval_ms, effective_worker_count,
    DEFAULT_SESSION_TIMEOUT_MS,
};
use domain::entities::swarm::SwarmRequest;
use domain::ports::swarm_repository::SwarmRepository;

/// Période de scrutation du watchdog Swarm.
pub const SWARM_WATCHDOG_INTERVAL: Duration = Duration::from_secs(60);

/// Consumer Kafka dédié au Tribunal.
pub struct SwarmConsumer {
    consumer: StreamConsumer,
    cancel_token: CancellationToken,
}

impl SwarmConsumer {
    /// Crée un nouveau SwarmConsumer abonné au topic `topic`.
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
            // Topic auto-créé au 1er publish : `latest` sauterait les premières
            // demandes. Les replays sont neutralisés par le claim CAS.
            .set("auto.offset.reset", "earliest")
            .set("enable.auto.commit", "false")
            // Phase D7 — session timeout uniforme + max.poll.interval dynamique
            // (couvre la sérialisation Ollama et le sizing SWARM_WORKER_COUNT).
            .set("session.timeout.ms", DEFAULT_SESSION_TIMEOUT_MS.to_string())
            .set("max.poll.interval.ms", max_poll_interval_ms.to_string())
            .create()
            .map_err(|e| {
                domain::errors::DomainError::Internal(format!(
                    "Swarm Kafka consumer creation failed: {e}"
                ))
            })?;

        consumer.subscribe(&[topic]).map_err(|e| {
            domain::errors::DomainError::Internal(format!("Swarm Kafka subscribe failed: {e}"))
        })?;

        info!(
            brokers = %brokers,
            topic = %topic,
            group = %group,
            max_poll_interval_ms,
            "🐝 SwarmConsumer initialisé (file dédiée)"
        );

        Ok(Self { consumer, cancel_token })
    }

    /// Lance la boucle de consommation avec un pool de workers.
    pub async fn run(self, swarm_uc: Arc<SwarmReviewUseCase>, worker_count: usize) {
        let workers = effective_worker_count(worker_count);
        let buffer_size = channel_buffer_size(16, workers);
        let (tx, rx) = tokio::sync::mpsc::channel::<SwarmRequest>(buffer_size);
        let rx = Arc::new(tokio::sync::Mutex::new(rx));

        for worker_id in 0..workers {
            let rx = rx.clone();
            let swarm_uc = swarm_uc.clone();
            tokio::spawn(async move {
                loop {
                    let request = {
                        let mut guard = rx.lock().await;
                        guard.recv().await
                    };
                    let Some(request) = request else {
                        info!(worker_id, "🐝 Swarm Worker arrêté (channel fermé)");
                        break;
                    };
                    Self::process_request(worker_id, &request, &swarm_uc).await;
                }
            });
        }

        info!(workers, buffer_size, "🐝 Swarm Worker Pool démarré");

        use futures::StreamExt;
        let mut stream = self.consumer.stream();

        loop {
            tokio::select! {
                _ = self.cancel_token.cancelled() => {
                    info!("🐝 SwarmConsumer — shutdown gracieux");
                    break;
                }
                message = stream.next() => {
                    match message {
                        Some(Ok(msg)) => {
                            if let Some(payload) = msg.payload() {
                                match serde_json::from_slice::<SwarmRequest>(payload) {
                                    Ok(request) => {
                                        if tx.send(request).await.is_err() {
                                            warn!("⚠️ SwarmConsumer — worker channel fermé");
                                            break;
                                        }
                                    }
                                    Err(e) => {
                                        warn!(error = %e, "⚠️ SwarmConsumer — message invalide (ignoré)");
                                    }
                                }
                            }
                            if let Err(e) = self.consumer.commit_message(&msg, CommitMode::Async) {
                                warn!(error = %e, "⚠️ SwarmConsumer — commit offset échoué");
                            }
                        }
                        Some(Err(e)) => {
                            warn!(error = %e, "⚠️ SwarmConsumer — erreur Kafka");
                        }
                        None => {
                            info!("🐝 SwarmConsumer — stream terminé");
                            break;
                        }
                    }
                }
            }
        }
    }

    /// Traite une demande de jugement (log de chaque issue).
    async fn process_request(worker_id: usize, request: &SwarmRequest, swarm_uc: &SwarmReviewUseCase) {
        info!(
            worker_id,
            repository_id = %request.repository_id,
            trigger = request.trigger.as_str(),
            mr_id = ?request.mr_id,
            commit = ?request.commit_sha,
            branch = ?request.source_branch,
            force = request.force,
            "🐝 Swarm Worker — demande de jugement"
        );

        match swarm_uc.execute(request).await {
            Ok(outcomes) => {
                for outcome in outcomes {
                    match outcome {
                        SwarmOutcome::Judged { mr_id, run_id, verdict } => info!(
                            worker_id, %mr_id, %run_id, %verdict,
                            "🐝⚖️ Tribunal — verdict rendu"
                        ),
                        SwarmOutcome::Skipped { mr_id, run_id, reason } => info!(
                            worker_id, %mr_id, %run_id, %reason,
                            "🐝⏭️ Tribunal — run ignoré"
                        ),
                        SwarmOutcome::Failed { mr_id, run_id, error } => warn!(
                            worker_id, %mr_id, %run_id, %error,
                            "🐝❌ Tribunal — run en échec"
                        ),
                        other => info!(worker_id, outcome = ?other, "🐝 Tribunal — rien à juger"),
                    }
                }
            }
            Err(e) => error!(
                worker_id,
                repository_id = %request.repository_id,
                error = %e,
                "❌ SwarmConsumer — erreur inattendue"
            ),
        }
    }
}

/// Watchdog du Tribunal (à lancer via `tokio::spawn`).
///
/// Premier tick après un intervalle complet, pour laisser le consumer
/// revendiquer les demandes rejouées au démarrage.
pub async fn run_watchdog(
    swarm_repo: Arc<dyn SwarmRepository>,
    reporter: Arc<dyn CommitStatusReporter>,
    run_timeout: Duration,
    cancel_token: CancellationToken,
) {
    info!(
        timeout_secs = run_timeout.as_secs(),
        interval_secs = SWARM_WATCHDOG_INTERVAL.as_secs(),
        "⏰🐝 Swarm Watchdog démarré"
    );

    let start = tokio::time::Instant::now() + SWARM_WATCHDOG_INTERVAL;
    let mut ticker = tokio::time::interval_at(start, SWARM_WATCHDOG_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            _ = cancel_token.cancelled() => {
                info!("⏰🐝 Swarm Watchdog — shutdown gracieux");
                break;
            }
            _ = ticker.tick() => {
                match expire_stale_swarm_runs(&*swarm_repo, &*reporter, run_timeout).await {
                    Ok(0) => {}
                    Ok(n) => warn!(expired = n, "⏰🐝 Swarm Watchdog — {n} run(s) expiré(s)"),
                    Err(e) => warn!(error = %e, "⚠️ Swarm Watchdog — scrutation échouée (nouvel essai au prochain tick)"),
                }
            }
        }
    }
}
