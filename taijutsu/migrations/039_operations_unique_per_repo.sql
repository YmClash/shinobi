-- Migration 039 : Unicité des opérations par dépôt (Phase D6-fix2)
--
-- Un même commit Git (SHA) peut exister légitimement dans plusieurs dépôts
-- (ex. fork + dépôt parent après un merge cross-repo fast-forward).
-- L'ancienne contrainte globale `uq_operations_content_id UNIQUE (content_id)`
-- empêchait `record_merged_operations` d'enregistrer les commits fusionnés
-- dans le parent (« changement silencieux »).

ALTER TABLE operations
    DROP CONSTRAINT IF EXISTS uq_operations_content_id;

ALTER TABLE operations
    ADD CONSTRAINT uq_operations_repo_content_id UNIQUE (repository_id, content_id);

