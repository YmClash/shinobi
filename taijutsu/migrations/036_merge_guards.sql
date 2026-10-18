-- Phase 43-D — Merge Guards 🛡️
--
-- Protection du merge configurable par dépôt (owner-only, page Settings) :
-- - `require_ci_green`  : la CI (tous contextes hors `jutsu/swarm`) doit être verte ;
-- - `swarm_veto_blocks` : le veto du Tribunal (`jutsu/swarm = failure`) bloque.
--
-- DEFAULT FALSE : aucun changement de comportement pour les dépôts existants.
-- Stocké en base (et non dans jutsu.yml) : un push direct sur la branche
-- cible ne peut pas désactiver la protection.

ALTER TABLE repositories
    ADD COLUMN IF NOT EXISTS require_ci_green  BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS swarm_veto_blocks BOOLEAN NOT NULL DEFAULT FALSE;
