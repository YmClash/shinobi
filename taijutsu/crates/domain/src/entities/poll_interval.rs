//! Calcul du budget Kafka `max.poll.interval.ms` & sizing des workers (Phase D7) ⚙️⏱️
//!
//! Fonctionnement de `rdkafka::consumer::StreamConsumer` :
//! `max.poll.interval.ms` n'est réinitialisé que lorsque `stream.next()` est
//! appelé. Lorsque le canal `mpsc` borné est saturé, `tx.send(req).await`
//! bloque la boucle consumer jusqu'à ce qu'au moins **un** worker se libère.
//! Si ce délai dépasse `max.poll.interval.ms`, Kafka expulse le consumer
//! (`PollExceeded`) et déclenche un rebalance en boucle.
//!
//! Ce module pur calcule une valeur sûre et bornée dans les limites de
//! librdkafka (`[300_000, 86_400_000]` ms) pour les 3 consumers longs :
//! - **Swarm** : prend en compte la sérialisation Ollama (`Semaphore(1)` partagé
//!   entre les `W` workers, pire cas par principe des tiroirs pour 3 juges =
//!   `(2 * W + 1) * agent_timeout`), ou `run_timeout` en tout-distant ;
//! - **Jutsu** : `pipeline_timeout + 300 s` ;
//! - **Kage Bunshin** : `heal_timeout + 300 s`.
//!
//! Une surcharge globale `KAFKA_MAX_POLL_INTERVAL_MS` prime sur le calcul
//! automatique, tout en restant bornée aux limites librdkafka.

/// Plancher `max.poll.interval.ms` (5 min — défaut librdkafka).
pub const MIN_POLL_INTERVAL_MS: u64 = 300_000;

/// Plafond `max.poll.interval.ms` (24 h — limite dure librdkafka).
pub const MAX_POLL_INTERVAL_MS: u64 = 86_400_000;

/// Marge de sécurité ajoutée au pire temps métier (5 min) pour couvrir
/// VCS, Docker pull, BDD et gigue réseau.
pub const POLL_SAFETY_MARGIN_SECS: u64 = 300;

/// `session.timeout.ms` uniforme sur les consumers longs (30 s).
pub const DEFAULT_SESSION_TIMEOUT_MS: u64 = 30_000;

/// Borne une valeur en millisecondes dans `[MIN_POLL_INTERVAL_MS, MAX_POLL_INTERVAL_MS]`.
pub fn clamp_poll_interval_ms(ms: u64) -> u64 {
    ms.clamp(MIN_POLL_INTERVAL_MS, MAX_POLL_INTERVAL_MS)
}

/// Garantit au moins 1 worker (un `0` en env ne doit jamais bloquer le consumer).
pub fn effective_worker_count(worker_count: usize) -> usize {
    worker_count.max(1)
}

/// Taille du buffer `mpsc` proportionnelle au nombre de workers (`base.max(w * 4)`).
pub fn channel_buffer_size(base: usize, worker_count: usize) -> usize {
    let w = effective_worker_count(worker_count);
    base.max(w.saturating_mul(4))
}

/// Calcule `max.poll.interval.ms` pour le **SwarmConsumer**.
///
/// - Si `override_ms` est défini (`KAFKA_MAX_POLL_INTERVAL_MS`), retourne la
///   valeur surchargée bornée à `[300_000, 86_400_000]`.
/// - Sinon, si au moins un juge passe par Ollama (route directe ou repli local),
///   tous les appels Ollama de tous les workers partagent un `Semaphore(1)` :
///   dans le pire entrelacement pour 3 juges, `2 * W` appels peuvent terminer
///   sans libérer aucun worker, le `(2 * W + 1)`-ième libère forcément un slot.
/// - Sinon (tout distant, juges parallèles), la borne est `run_timeout_secs`
///   (et au moins `agent_timeout_secs`).
/// - Ajoute `POLL_SAFETY_MARGIN_SECS` (+300 s) et borne au domaine librdkafka.
pub fn swarm_max_poll_interval_ms(
    run_timeout_secs: u64,
    agent_timeout_secs: u64,
    worker_count: usize,
    has_local_bottleneck: bool,
    override_ms: Option<u64>,
) -> u64 {
    if let Some(ms) = override_ms {
        return clamp_poll_interval_ms(ms);
    }

    let base_secs = if has_local_bottleneck {
        let w = effective_worker_count(worker_count) as u64;
        let local_worst_secs = w
            .saturating_mul(2)
            .saturating_add(1)
            .saturating_mul(agent_timeout_secs);
        run_timeout_secs.max(local_worst_secs)
    } else {
        run_timeout_secs.max(agent_timeout_secs)
    };

    secs_with_margin_to_ms(base_secs)
}

/// Calcule `max.poll.interval.ms` pour le **JutsuConsumer** (`pipeline_timeout + 300 s`).
pub fn jutsu_max_poll_interval_ms(pipeline_timeout_secs: u64, override_ms: Option<u64>) -> u64 {
    if let Some(ms) = override_ms {
        return clamp_poll_interval_ms(ms);
    }
    secs_with_margin_to_ms(pipeline_timeout_secs)
}

/// Calcule `max.poll.interval.ms` pour le **KageBunshinConsumer** (`heal_timeout + 300 s`).
pub fn kage_bunshin_max_poll_interval_ms(heal_timeout_secs: u64, override_ms: Option<u64>) -> u64 {
    if let Some(ms) = override_ms {
        return clamp_poll_interval_ms(ms);
    }
    secs_with_margin_to_ms(heal_timeout_secs)
}

fn secs_with_margin_to_ms(base_secs: u64) -> u64 {
    let total_ms = base_secs
        .saturating_add(POLL_SAFETY_MARGIN_SECS)
        .saturating_mul(1_000);
    clamp_poll_interval_ms(total_ms)
}

// ── Tests ────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swarm_default_local_bottleneck_1_worker() {
        // (2*1 + 1) * 240 = 720s ; max(600, 720) + 300 = 1020s = 1_020_000 ms
        assert_eq!(swarm_max_poll_interval_ms(600, 240, 1, true, None), 1_020_000);
    }

    #[test]
    fn swarm_default_remote_only_1_worker() {
        // max(600, 240) + 300 = 900s = 900_000 ms
        assert_eq!(swarm_max_poll_interval_ms(600, 240, 1, false, None), 900_000);
    }

    #[test]
    fn swarm_scales_with_workers_when_ollama_bottleneck() {
        // W=2 : (5 * 240 + 300) * 1000 = 1_500_000
        assert_eq!(swarm_max_poll_interval_ms(600, 240, 2, true, None), 1_500_000);
        // W=3 : (7 * 240 + 300) * 1000 = 1_980_000
        assert_eq!(swarm_max_poll_interval_ms(600, 240, 3, true, None), 1_980_000);
        // W=4 : (9 * 240 + 300) * 1000 = 2_460_000
        assert_eq!(swarm_max_poll_interval_ms(600, 240, 4, true, None), 2_460_000);
    }

    #[test]
    fn swarm_remote_does_not_inflate_with_worker_count() {
        assert_eq!(swarm_max_poll_interval_ms(600, 240, 4, false, None), 900_000);
    }

    #[test]
    fn swarm_zero_workers_normalized_to_one() {
        assert_eq!(
            swarm_max_poll_interval_ms(600, 240, 0, true, None),
            swarm_max_poll_interval_ms(600, 240, 1, true, None)
        );
    }

    #[test]
    fn swarm_respects_larger_run_or_agent_timeout() {
        // run_timeout (1200) > local_worst (3*60=180) → 1200 + 300 = 1500s
        assert_eq!(swarm_max_poll_interval_ms(1200, 60, 1, true, None), 1_500_000);
        // agent_timeout (900) > run_timeout (600) en distant → 900 + 300 = 1200s
        assert_eq!(swarm_max_poll_interval_ms(600, 900, 2, false, None), 1_200_000);
    }

    #[test]
    fn swarm_override_takes_precedence_and_is_clamped() {
        assert_eq!(swarm_max_poll_interval_ms(600, 240, 4, true, Some(1_200_000)), 1_200_000);
        assert_eq!(
            swarm_max_poll_interval_ms(600, 240, 4, true, Some(10_000)),
            MIN_POLL_INTERVAL_MS
        );
        assert_eq!(
            swarm_max_poll_interval_ms(600, 240, 4, true, Some(999_999_999)),
            MAX_POLL_INTERVAL_MS
        );
    }

    #[test]
    fn overflow_and_extreme_values_clamp_safely() {
        assert_eq!(
            swarm_max_poll_interval_ms(u64::MAX, u64::MAX, usize::MAX, true, None),
            MAX_POLL_INTERVAL_MS
        );
        assert_eq!(jutsu_max_poll_interval_ms(u64::MAX, None), MAX_POLL_INTERVAL_MS);
        assert_eq!(kage_bunshin_max_poll_interval_ms(0, None), MIN_POLL_INTERVAL_MS);
    }

    #[test]
    fn jutsu_and_kage_bunshin_defaults_and_overrides() {
        // Jutsu défaut : 1800s + 300s = 2100s = 2_100_000 ms
        assert_eq!(jutsu_max_poll_interval_ms(1800, None), 2_100_000);
        assert_eq!(jutsu_max_poll_interval_ms(1800, Some(600_000)), 600_000);

        // Kage Bunshin défaut : 600s + 300s = 900s = 900_000 ms
        assert_eq!(kage_bunshin_max_poll_interval_ms(600, None), 900_000);
        assert_eq!(kage_bunshin_max_poll_interval_ms(600, Some(50_000)), MIN_POLL_INTERVAL_MS);
    }

    #[test]
    fn worker_count_and_channel_buffer_sizing() {
        assert_eq!(effective_worker_count(0), 1);
        assert_eq!(effective_worker_count(1), 1);
        assert_eq!(effective_worker_count(4), 4);

        assert_eq!(channel_buffer_size(16, 0), 16);
        assert_eq!(channel_buffer_size(16, 2), 16);
        assert_eq!(channel_buffer_size(16, 4), 16);
        assert_eq!(channel_buffer_size(16, 5), 20);
        assert_eq!(channel_buffer_size(8, 1), 8);
        assert_eq!(channel_buffer_size(8, 3), 12);
    }
}

