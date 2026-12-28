-- Phase 43 — Swarm : Tribunal de Revue Multi-Agents 🐝⚖️
--
-- 1. Verdict « comment » pour les reviews consultatives des juges.
-- 2. Les 3 juges (Service Accounts ai_agent rattachés au System Actor).
-- 3. Table `swarm_runs` : un jugement par (MR, commit).
-- 4. Lien `mr_reviews.swarm_run_id` : relance idempotente + regroupement UI.
--
-- ⚠️ `ALTER TYPE … ADD VALUE` est autorisé dans la transaction de migration
-- (PostgreSQL ≥ 12) tant que la nouvelle valeur n'est PAS utilisée dans
-- cette même transaction : aucune instruction ci-dessous n'écrit 'comment'.

-- ── 1. Verdict consultatif ─────────────────────────────────────────────
ALTER TYPE mr_verdict ADD VALUE IF NOT EXISTS 'comment';

-- ── 2. Les 3 Juges (UUID synchronisés avec domain::entities::actor) ────
-- chk_parent_id_ai_only : un ai_agent DOIT avoir un parent → System Actor.
INSERT INTO actors (id, handle, display_name, actor_type, parent_id) VALUES
    ('00000000-0000-0000-0000-00000000a001', 'shinobi-sannin-bot',
     '📜 Sannin — Architecture & Clean Code', 'ai_agent',
     '00000000-0000-0000-0000-000000000001'),
    ('00000000-0000-0000-0000-00000000a002', 'shinobi-oracle-bot',
     '🔍 Oracle — Sécurité & Robustesse', 'ai_agent',
     '00000000-0000-0000-0000-000000000001'),
    ('00000000-0000-0000-0000-00000000a003', 'shinobi-ronin-bot',
     '😈 Ronin — Tests, Chaos & Edge-Cases', 'ai_agent',
     '00000000-0000-0000-0000-000000000001')
ON CONFLICT DO NOTHING;

-- ── 3. Rapports du Tribunal ────────────────────────────────────────────
-- VARCHAR + CHECK plutôt qu'ENUM : ajout d'état sans DDL (choix Phase 39).
CREATE TABLE IF NOT EXISTS swarm_runs (
    id              UUID         PRIMARY KEY,
    repository_id   UUID         NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    mr_id           UUID         NOT NULL REFERENCES merge_requests(id) ON DELETE CASCADE,
    commit_sha      VARCHAR(64)  NOT NULL,
    trigger_event   VARCHAR(20)  NOT NULL
        CHECK (trigger_event IN ('mr_opened', 'push', 'after_stages', 'manual')),
    status          VARCHAR(20)  NOT NULL
        CHECK (status IN ('queued', 'running', 'completed', 'failed', 'skipped')),
    consensus_rule  VARCHAR(20)  NOT NULL
        CHECK (consensus_rule IN ('strict', 'majority', 'advisory')),
    final_verdict   VARCHAR(20)
        CHECK (final_verdict IN ('approved', 'changes_requested', 'commented')),
    combined_score  SMALLINT     CHECK (combined_score BETWEEN 0 AND 10),
    agent_results   JSONB        NOT NULL DEFAULT '[]',
    error           TEXT,
    started_at      TIMESTAMPTZ,
    completed_at    TIMESTAMPTZ,
    created_at      TIMESTAMPTZ  NOT NULL DEFAULT NOW(),
    updated_at      TIMESTAMPTZ  NOT NULL DEFAULT NOW()
);

-- Idempotence : un seul jugement par commit d'une MR (claim CAS).
CREATE UNIQUE INDEX IF NOT EXISTS uq_swarm_runs_mr_commit
    ON swarm_runs (mr_id, commit_sha);

-- Dernier run / historique d'une MR.
CREATE INDEX IF NOT EXISTS idx_swarm_runs_mr_created
    ON swarm_runs (mr_id, created_at DESC);

-- Watchdog : runs actifs uniquement.
CREATE INDEX IF NOT EXISTS idx_swarm_runs_active
    ON swarm_runs (updated_at)
    WHERE status IN ('queued', 'running');

COMMENT ON TABLE swarm_runs IS
    'Phase 43 — Jugements du Tribunal multi-agents (Sannin, Oracle, Ronin) sur les MR';

-- ── 4. Lien review ↔ run ───────────────────────────────────────────────
ALTER TABLE mr_reviews
    ADD COLUMN IF NOT EXISTS swarm_run_id UUID REFERENCES swarm_runs(id) ON DELETE SET NULL;

CREATE INDEX IF NOT EXISTS idx_mr_reviews_swarm_run
    ON mr_reviews (swarm_run_id)
    WHERE swarm_run_id IS NOT NULL;
