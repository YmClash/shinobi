//! Use case : CreateCheckpoint — Réception et stockage d'un checkpoint ANBU.
//!
//! Reçoit les artifacts en multipart depuis le CLI ANBU, les stocke
//! sur IPFS via `store_dag()`, et indexe les métadonnées en PostgreSQL.

use std::sync::Arc;

use chrono::Utc;
use tracing::{info, warn};
use uuid::Uuid;

use domain::entities::anbu_checkpoint::AnbuCheckpoint;
use domain::errors::DomainError;
use domain::ports::anbu_repository::AnbuRepository;
use domain::ports::content_store::ContentStore;
use domain::ports::event_publisher::EventPublisher;

use crate::use_cases::webhook_emit;

/// Commande pour créer un checkpoint ANBU côté serveur.
#[derive(Debug)]
pub struct CreateCheckpointCommand {
    /// UUID du checkpoint (provient du CLI).
    pub id: Uuid,
    /// UUID du dépôt cible (résolu depuis owner/repo).
    pub repository_id: Uuid,
    /// UUID de l'acteur authentifié (depuis le JWT/PAT).
    pub actor_id: Uuid,
    /// Agent IA source (ex: "antigravity").
    pub agent: String,
    /// Session ID de l'agent.
    pub session_id: String,
    /// Message utilisateur.
    pub message: Option<String>,
    /// Référence jj/git.
    pub commit_id: Option<String>,
    /// Fichiers artifacts : (nom, contenu binaire).
    pub artifacts: Vec<(String, Vec<u8>)>,
}

/// Use case : créer un checkpoint ANBU.
pub struct CreateCheckpointUseCase {
    anbu_repo: Arc<dyn AnbuRepository>,
    content_store: Option<Arc<dyn ContentStore>>,
    /// Phase 34-V3 — Émission webhook audit B2B (optionnel si Chakra désactivé).
    event_publisher: Option<Arc<dyn EventPublisher>>,
}

impl CreateCheckpointUseCase {
    pub fn new(
        anbu_repo: Arc<dyn AnbuRepository>,
        content_store: Option<Arc<dyn ContentStore>>,
        event_publisher: Option<Arc<dyn EventPublisher>>,
    ) -> Self {
        Self {
            anbu_repo,
            content_store,
            event_publisher,
        }
    }

    /// Exécute la création du checkpoint.
    ///
    /// ## Flux
    /// 1. Stocke les artifacts sur IPFS via `store_dag()` (si IPFS disponible)
    /// 2. Insère les métadonnées en PostgreSQL
    /// 3. Retourne le checkpoint créé
    pub async fn execute(&self, cmd: CreateCheckpointCommand) -> Result<AnbuCheckpoint, DomainError> {
        // 0. Garde anti-IDOR cross-repo AVANT tout upload IPFS ou écriture DB :
        //    empêcher l'écrasement d'un checkpoint appartenant à un autre dépôt par collision d'UUID.
        if let Some(existing) = self.anbu_repo.find_checkpoint(&cmd.id).await? {
            if existing.repository_id != cmd.repository_id {
                return Err(DomainError::Forbidden(
                    "Ce checkpoint appartient à un autre dépôt".to_string(),
                ));
            }
        }

        let artifact_count = cmd.artifacts.len() as i32;
        let total_size: i64 = cmd.artifacts.iter().map(|(_, data)| data.len() as i64).sum();

        info!(
            checkpoint_id = %cmd.id,
            agent = %cmd.agent,
            session_id = %cmd.session_id,
            artifact_count,
            total_size,
            "ANBU: Creating checkpoint"
        );

        // 1. Stocker sur IPFS si disponible
        let ipfs_cid = if let Some(ref store) = self.content_store {
            let description = cmd.message.as_deref().unwrap_or("ANBU checkpoint");
            let files: Vec<(String, Vec<u8>)> = cmd.artifacts.clone();
            let file_refs: Vec<(String, Vec<u8>)> = files;

            match store.store_dag(description, &file_refs).await {
                Ok((root_cid, manifest)) => {
                    info!(
                        cid = %root_cid,
                        file_count = manifest.files.len(),
                        "ANBU: Artifacts stored on IPFS (Genjutsu)"
                    );
                    // Pin the root CID to prevent garbage collection
                    if let Err(e) = store.pin(&root_cid).await {
                        warn!("ANBU: Failed to pin CID {root_cid}: {e}");
                    }
                    root_cid.to_string()
                }
                Err(e) => {
                    warn!("ANBU: IPFS storage failed, storing CID placeholder: {e}");
                    format!("local-{}", cmd.id)
                }
            }
        } else {
            warn!("ANBU: No IPFS available, using placeholder CID");
            format!("local-{}", cmd.id)
        };

        // 2. Construire l'entité checkpoint
        let checkpoint = AnbuCheckpoint {
            id: cmd.id,
            repository_id: cmd.repository_id,
            actor_id: cmd.actor_id,
            agent: cmd.agent,
            session_id: cmd.session_id,
            message: cmd.message,
            commit_id: cmd.commit_id,
            ipfs_cid,
            artifact_count,
            total_size,
            created_at: Utc::now(),
        };

        // 3. Persister en PostgreSQL
        self.anbu_repo.save_checkpoint(&checkpoint).await?;

        info!(
            checkpoint_id = %checkpoint.id,
            ipfs_cid = %checkpoint.ipfs_cid,
            "ANBU: Checkpoint created successfully"
        );

        // Phase 34-V3 — Webhook AnbuCheckpoint (Levier Audit B2B)
        // Chaque preuve de provenance IA est envoyée au système d'archivage du client.
        webhook_emit::emit_webhook_fire_and_forget(
            &self.event_publisher,
            domain::entities::webhook::WebhookEventType::AnbuCheckpoint,
            checkpoint.repository_id,
            checkpoint.actor_id,
            serde_json::json!({
                "action": "created",
                "checkpoint": {
                    "id": checkpoint.id,
                    "agent": &checkpoint.agent,
                    "session_id": &checkpoint.session_id,
                    "message": &checkpoint.message,
                    "commit_id": &checkpoint.commit_id,
                    "ipfs_cid": &checkpoint.ipfs_cid,
                    "artifact_count": checkpoint.artifact_count,
                    "total_size": checkpoint.total_size,
                },
                "repository": { "id": checkpoint.repository_id },
                "sender": { "id": checkpoint.actor_id },
            }),
        );

        Ok(checkpoint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::sync::Mutex;

    #[derive(Default)]
    struct MemAnbuRepo(Mutex<Vec<AnbuCheckpoint>>);

    #[async_trait]
    impl AnbuRepository for MemAnbuRepo {
        async fn save_checkpoint(&self, cp: &AnbuCheckpoint) -> Result<(), DomainError> {
            let mut guard = self.0.lock().unwrap();
            if let Some(existing) = guard.iter_mut().find(|c| c.id == cp.id) {
                if existing.repository_id != cp.repository_id {
                    return Err(DomainError::Forbidden(
                        "Ce checkpoint appartient à un autre dépôt".to_string(),
                    ));
                }
                existing.ipfs_cid = cp.ipfs_cid.clone();
                existing.artifact_count = cp.artifact_count;
                existing.total_size = cp.total_size;
            } else {
                guard.push(cp.clone());
            }
            Ok(())
        }
        async fn list_checkpoints(&self, repo_id: &Uuid, _: usize) -> Result<Vec<AnbuCheckpoint>, DomainError> {
            Ok(self.0.lock().unwrap().iter().filter(|c| c.repository_id == *repo_id).cloned().collect())
        }
        async fn find_checkpoint(&self, id: &Uuid) -> Result<Option<AnbuCheckpoint>, DomainError> {
            Ok(self.0.lock().unwrap().iter().find(|c| c.id == *id).cloned())
        }
    }

    #[tokio::test]
    async fn create_checkpoint_blocks_cross_repo_id_overwrite_but_allows_same_repo_retry() {
        let anbu_repo = Arc::new(MemAnbuRepo::default());
        let uc = CreateCheckpointUseCase::new(anbu_repo.clone(), None, None);

        let cp_id = Uuid::new_v4();
        let repo_a = Uuid::new_v4();
        let repo_b = Uuid::new_v4();
        let actor = Uuid::new_v4();

        uc.execute(CreateCheckpointCommand {
            id: cp_id,
            repository_id: repo_a,
            actor_id: actor,
            agent: "antigravity".into(),
            session_id: "s1".into(),
            message: Some("initial".into()),
            commit_id: None,
            artifacts: vec![("log.txt".into(), b"hello".to_vec())],
        })
        .await
        .expect("initial checkpoint creation");

        // Tentative d'écrasement depuis repo_b avec le même UUID → 403 Forbidden
        let err = uc
            .execute(CreateCheckpointCommand {
                id: cp_id,
                repository_id: repo_b,
                actor_id: actor,
                agent: "antigravity".into(),
                session_id: "s2".into(),
                message: Some("hijack".into()),
                commit_id: None,
                artifacts: vec![("evil.txt".into(), b"pwn".to_vec())],
            })
            .await
            .unwrap_err();
        assert!(matches!(err, DomainError::Forbidden(_)));

        // Re-upload idempotent sur le MÊME dépôt repo_a → autorisé
        let updated = uc
            .execute(CreateCheckpointCommand {
                id: cp_id,
                repository_id: repo_a,
                actor_id: actor,
                agent: "antigravity".into(),
                session_id: "s1".into(),
                message: Some("retry".into()),
                commit_id: None,
                artifacts: vec![
                    ("log.txt".into(), b"hello".to_vec()),
                    ("diff.txt".into(), b"world".to_vec()),
                ],
            })
            .await
            .expect("same-repo retry allowed");
        assert_eq!(updated.artifact_count, 2);
    }
}
