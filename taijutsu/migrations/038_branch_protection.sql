-- Phase D2 — Protection de branche au push 🔒
--
-- Les Merge Guards (036) ne protégeaient que le merge d'une MR : un push direct
-- sur `main` les contournait. Règles par dépôt (owner-only, page Settings) :
-- - `protected_branches`       : motifs protégés (`main`, `release/*`), sans `refs/heads/` ;
-- - `protected_owner_can_push` : l'owner peut pousser directement (contournement tracé).
-- Suppression d'une branche protégée : toujours refusée ; agents IA : jamais de contournement.
--
-- Défaut : aucune branche protégée → aucun changement de comportement.

ALTER TABLE repositories
    ADD COLUMN IF NOT EXISTS protected_branches       TEXT[]  NOT NULL DEFAULT '{}',
    ADD COLUMN IF NOT EXISTS protected_owner_can_push BOOLEAN NOT NULL DEFAULT TRUE;

-- Traçabilité : un enregistrement par ref effectivement poussée en contournement.
-- `forced` : TRUE = non fast-forward détecté après réception, NULL = indéterminé.
CREATE TABLE IF NOT EXISTS branch_protection_bypasses (
    id            UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    repository_id UUID NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    actor_id      UUID NOT NULL REFERENCES actors(id),
    ref_name      TEXT NOT NULL,
    old_sha       VARCHAR(64) NOT NULL,
    new_sha       VARCHAR(64) NOT NULL,
    kind          VARCHAR(10) NOT NULL CHECK (kind IN ('create', 'update', 'delete')),
    forced        BOOLEAN,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_branch_protection_bypasses_repo
    ON branch_protection_bypasses (repository_id, created_at DESC);

