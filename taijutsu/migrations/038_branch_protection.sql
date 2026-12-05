-- Phase D2 — Protection de branche au push 🔒 + journal d'audit 📒
--
-- Les Merge Guards (036) ne protégeaient que le merge d'une MR : un push direct
-- sur `main` les contournait. Règles par dépôt (owner-only, page Settings) :
-- - `protected_branches`       : motifs protégés (`main`, `release/*`), sans `refs/heads/` ;
-- - `protected_owner_can_push` : l'owner peut pousser directement (contournement tracé).
-- Suppression d'une branche protégée : toujours refusée ; agents IA : jamais de contournement.
-- Limite V1 : avant réception du PACK, le graphe est inconnu → l'owner autorisé peut
-- aussi forcer (non fast-forward) ; c'est détecté APRÈS coup et tracé (`forced`).
--
-- Défaut : aucune branche protégée → aucun changement de comportement.

ALTER TABLE repositories
    ADD COLUMN IF NOT EXISTS protected_branches       TEXT[]  NOT NULL DEFAULT '{}',
    ADD COLUMN IF NOT EXISTS protected_owner_can_push BOOLEAN NOT NULL DEFAULT TRUE;

-- Journal d'audit générique : event_type + payload JSONB.
-- Premier usage : `branch_protection_bypass` (payload : ref_name, old_sha, new_sha,
-- kind, forced). Écrit UNIQUEMENT après succès du backend Git (pas de trace fantôme).
-- Prévu pour accueillir plus tard `guards_bypassed` (Merge Guards) sans migration.
CREATE TABLE IF NOT EXISTS repo_audit_events (
    id            UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    repository_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    actor_id      UUID NOT NULL REFERENCES actors(id),
    event_type    VARCHAR(50) NOT NULL,
    payload       JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_repo_audit_events_repo
    ON repo_audit_events (repository_id, created_at DESC);
