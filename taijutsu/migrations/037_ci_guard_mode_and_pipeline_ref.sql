-- Phase D1 — CI des MR auto-fix (Kage Bunshin) 🥷🛡️
--
-- 1. Mode de protection CI par dépôt : enum métier qui remplace le booléen
--    `require_ci_green` (évite l'état incohérent « CI obligatoire mais pas verte »).
--      off              : aucune protection CI ;
--      green_if_present : la CI publiée doit être verte, un statut absent passe
--                         (= ancien require_ci_green = TRUE) ;
--      green_required   : la CI doit être publiée ET verte (statut absent = bloquant).
--    Backfill depuis require_ci_green, puis suppression de l'ancienne colonne
--    (source unique). L'API accepte/expose encore `require_ci_green` (déprécié).
--
-- 2. Pipelines : branche déclenchante (`ref_name`) + nouveau déclencheur
--    `kage_bunshin` (pipeline lancé sur le commit de tête de la branche shadow).
--    Double garde anti-boucle côté code : aucun auto-heal si trigger = kage_bunshin
--    OU si ref_name commence par `kage-bunshin/`.
--    L'index d'idempotence 032 (repo, commit, trigger) WHERE trigger <> 'manual'
--    garantit un seul pipeline kage_bunshin par commit shadow.

-- ── 1. ci_guard_mode ─────────────────────────────────────────────────
ALTER TABLE repositories
    ADD COLUMN IF NOT EXISTS ci_guard_mode VARCHAR(20) NOT NULL DEFAULT 'off';

ALTER TABLE repositories
    DROP CONSTRAINT IF EXISTS repositories_ci_guard_mode_check;
ALTER TABLE repositories
    ADD CONSTRAINT repositories_ci_guard_mode_check
    CHECK (ci_guard_mode IN ('off', 'green_if_present', 'green_required'));

UPDATE repositories
    SET ci_guard_mode = 'green_if_present'
    WHERE require_ci_green = TRUE;

ALTER TABLE repositories
    DROP COLUMN IF EXISTS require_ci_green;

-- ── 2. Pipelines : ref_name + trigger kage_bunshin ───────────────────
ALTER TABLE pipelines
    ADD COLUMN IF NOT EXISTS ref_name TEXT;

ALTER TABLE pipelines
    DROP CONSTRAINT IF EXISTS pipelines_trigger_event_check;
ALTER TABLE pipelines
    ADD CONSTRAINT pipelines_trigger_event_check
    CHECK (trigger_event IN ('push', 'mr_created', 'tag', 'manual', 'kage_bunshin'));

