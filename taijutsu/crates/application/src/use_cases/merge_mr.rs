//! Use Case: MergeMr — Fusion d'une Merge Request.
//!
//! Orchestre le merge complet :
//! 1. RBAC (Maintainer ou Owner requis)
//! 2. **Phase 37E** — Si cross-repo : fetch des refs du fork dans le parent
//! 3. Vérification fast-forward possible
//! 4. Exécution du merge VCS
//! 5. Transition d'état + événement timeline
//! 6. **Phase 37E** — Cleanup du remote temporaire (finally-style)
//!
//! **Phase 43-D** — Merge Guards 🛡️ : avant tout effet de bord, les
//! protections du dépôt (CI verte, veto du Swarm) sont vérifiées ; l'owner
//! peut les contourner (`bypass_guards`), contournement tracé dans
//! l'événement `merged` et le webhook `MrMerged` (`guards_bypassed`).

use std::sync::Arc;

use chrono::Utc;
use tracing::{info, instrument, warn};
use uuid::Uuid;

use domain::entities::merge_guard::GuardKind;
use domain::entities::merge_request::{MergeStrategy, MrEvent, MrEventType, MrStatus};
use domain::errors::DomainError;
use domain::ports::event_publisher::EventPublisher;
use domain::ports::mr_repository::MrRepository;
use domain::ports::repo_repository::RepoRepository;
use domain::ports::repository::OperationRepository;
use domain::ports::vcs_engine::VcsEngine;

use crate::use_cases::merge_guard::{authorize_merge, EvaluateMergeGuardsUseCase};
use crate::use_cases::merged_operations::record_merged_operations;
use crate::use_cases::shadow_branch_cleanup::cleanup_shadow_branch;
use crate::use_cases::webhook_emit;

/// Commande de merge d'une MR.
#[derive(Debug)]
pub struct MergeMrCommand {
    /// UUID de l'acteur effectuant le merge.
    pub actor_id: Uuid,
    /// UUID du dépôt.
    pub repository_id: Uuid,
    /// Numéro de la MR.
    pub mr_number: i32,
    /// Stratégie de merge.
    pub strategy: MergeStrategy,
    /// Phase 43-D — Contourner les protections (owner uniquement).
    pub bypass_guards: bool,
}

/// Résultat du merge.
#[derive(Debug)]
pub struct MergeResult {
    /// SHA du commit résultant du merge.
    pub merge_commit_id: String,
}

pub struct MergeMrUseCase {
    mr_repo: Arc<dyn MrRepository>,
    repo_repo: Arc<dyn RepoRepository>,
    vcs: Arc<dyn VcsEngine>,
    /// Phase 34-V2 — Émission webhook (optionnel si Chakra désactivé).
    event_publisher: Option<Arc<dyn EventPublisher>>,
    /// Phase 42-pre-Fix — Persistance des commits fusionnés (page Commits).
    operation_repo: Option<Arc<dyn OperationRepository>>,
    /// Phase 43-D — Merge Guards (optionnel : sans lui, aucune protection).
    merge_guards: Option<Arc<EvaluateMergeGuardsUseCase>>,
}

impl MergeMrUseCase {
    pub fn new(
        mr_repo: Arc<dyn MrRepository>,
        repo_repo: Arc<dyn RepoRepository>,
        vcs: Arc<dyn VcsEngine>,
        event_publisher: Option<Arc<dyn EventPublisher>>,
    ) -> Self {
        Self {
            mr_repo,
            repo_repo,
            vcs,
            event_publisher,
            operation_repo: None,
            merge_guards: None,
        }
    }

    /// Phase 42-pre-Fix — Active la création des `Operation` pour les
    /// commits fusionnés (le merge serveur ne passe pas par le Sync Hook).
    pub fn with_operation_repo(mut self, operation_repo: Arc<dyn OperationRepository>) -> Self {
        self.operation_repo = Some(operation_repo);
        self
    }

    /// Phase 43-D — Active les protections du merge (CI verte, veto Swarm).
    pub fn with_merge_guards(mut self, guards: Arc<EvaluateMergeGuardsUseCase>) -> Self {
        self.merge_guards = Some(guards);
        self
    }

    /// Phase 43-D — Vérifie les protections ; retourne les familles
    /// contournées par l'owner (vide si rien n'était bloquant).
    async fn enforce_guards(
        &self,
        cmd: &MergeMrCommand,
        role: &str,
        mr: &domain::entities::merge_request::MergeRequest,
    ) -> Result<Vec<GuardKind>, DomainError> {
        let Some(guards) = &self.merge_guards else {
            return Ok(Vec::new());
        };
        let repo = self
            .repo_repo
            .find_by_id(&mr.repository_id)
            .await?
            .ok_or(DomainError::NotFound { entity_type: "Repository", id: mr.repository_id })?;
        let report = guards.evaluate(repo.merge_guards, mr).await?;
        let bypassed = authorize_merge(&report, cmd.bypass_guards, role).map_err(|e| {
            info!(mr = mr.number, reasons = %report.summary(), "🛡️ Merge refusé par les protections");
            e
        })?;
        if !bypassed.is_empty() {
            warn!(
                mr = mr.number,
                actor = %cmd.actor_id,
                reasons = %report.summary(),
                "⚠️ Protections du merge contournées par l'owner"
            );
        }
        Ok(bypassed)
    }

    #[instrument(skip(self), fields(actor = %cmd.actor_id, repo = %cmd.repository_id, mr = cmd.mr_number))]
    pub async fn execute(&self, cmd: MergeMrCommand) -> Result<MergeResult, DomainError> {
        // 1. RBAC — Maintainer ou Owner requis
        let role = self
            .repo_repo
            .get_role(&cmd.actor_id, &cmd.repository_id)
            .await?
            .ok_or_else(|| {
                DomainError::Forbidden(
                    "Seuls les collaborateurs Maintainer ou Owner peuvent merger une MR"
                        .to_string(),
                )
            })?;

        if role != "owner" && role != "maintainer" {
            return Err(DomainError::Forbidden(format!(
                "Rôle '{role}' insuffisant — Maintainer ou Owner requis pour merger"
            )));
        }

        // 2. Trouver la MR
        let mr = self
            .mr_repo
            .find_by_repo_and_number(&cmd.repository_id, cmd.mr_number)
            .await?
            .ok_or_else(|| DomainError::NotFound {
                entity_type: "MergeRequest",
                id: cmd.repository_id,
            })?;

        // 3. Vérifier que la MR est ouverte
        if !mr.is_open() {
            return Err(DomainError::BusinessRule(
                "Impossible de merger une MR qui n'est pas ouverte".to_string(),
            ));
        }

        // ── Phase 43-D — Merge Guards 🛡️ (avant tout effet de bord) ──
        let bypassed = self.enforce_guards(&cmd, &role, &mr).await?;

        // ── Phase 37E — Cross-Repo : Trou de Ver ────────────────────
        //
        // Si la MR est cross-repo, on doit :
        // 1. Fetch les refs du fork dans le parent (re-fetch pour les derniers commits)
        // 2. Utiliser la ref du remote temporaire comme source_ref
        // 3. Cleanup le remote dans un finally-style (même si le merge échoue)

        let is_cross_repo = mr.is_cross_repo();
        let source_repo_id = mr.source_repository_id;

        // La ref source effective : pour les MR cross-repo, c'est la ref du remote
        let effective_source_ref = if let Some(src_id) = source_repo_id {
            // Phase D6-fix2 : s'assurer que les deux workspaces sont chargés en
            // mémoire avant `fetch_fork_refs` (évite une 500 après redémarrage).
            if let Ok(Some(parent_repo)) = self.repo_repo.find_by_id(&mr.repository_id).await {
                self.vcs.init_workspace(&parent_repo.owner_id, &parent_repo.id).await?;
            }
            if let Ok(Some(fork_repo)) = self.repo_repo.find_by_id(&src_id).await {
                self.vcs.init_workspace(&fork_repo.owner_id, &fork_repo.id).await?;
            }
            // Phase 37E — Fetch des objets Git du fork dans le parent
            self.vcs.fetch_fork_refs(&mr.repository_id, &src_id).await?;

            // La branche source est accessible via le remote temporaire
            format!("fork-{}/{}", src_id, mr.source_branch)
        } else {
            if let Ok(Some(parent_repo)) = self.repo_repo.find_by_id(&mr.repository_id).await {
                self.vcs.init_workspace(&parent_repo.owner_id, &parent_repo.id).await?;
            }
            mr.source_branch.clone()
        };

        // Exécuter le merge (avec cleanup finally-style pour cross-repo)
        let merge_result = self
            .execute_merge_inner(&cmd, &mr, &effective_source_ref, &bypassed)
            .await;

        // ── Cleanup (finally-style) — toujours exécuté pour cross-repo ──
        if is_cross_repo {
            if let Some(src_id) = source_repo_id {
                if let Err(e) = self
                    .vcs
                    .cleanup_fork_remote(&mr.repository_id, &src_id)
                    .await
                {
                    // Ne pas propager l'erreur de cleanup — le merge a réussi ou échoué
                    // indépendamment. Un remote orphelin sera nettoyé au prochain merge/close.
                    warn!(
                        mr_id = %mr.id,
                        source_repo = %src_id,
                        error = %e,
                        "⚠️ Cleanup fork remote échoué (non-fatal) — sera retentée"
                    );
                }
            }
        }

        merge_result
    }

    /// Logique de merge interne — extraite pour permettre le pattern finally sur le cleanup.
    async fn execute_merge_inner(
        &self,
        cmd: &MergeMrCommand,
        mr: &domain::entities::merge_request::MergeRequest,
        effective_source_ref: &str,
        bypassed: &[GuardKind],
    ) -> Result<MergeResult, DomainError> {
        // 4. Vérifier fast-forward
        let can_ff = self
            .vcs
            .can_fast_forward(&mr.repository_id, effective_source_ref, &mr.target_branch)
            .await?;

        if !can_ff {
            return Err(DomainError::MergeConflict {
                source_branch: mr.source_branch.clone(),
                target_branch: mr.target_branch.clone(),
            });
        }

        // 5. Exécuter le merge VCS
        let merge_cid = match cmd.strategy {
            MergeStrategy::FastForward => {
                self.vcs
                    .merge_fast_forward(&mr.repository_id, effective_source_ref, &mr.target_branch)
                    .await?
            }
            MergeStrategy::Squash => {
                let message = format!(
                    "Merge #{}: {} (squash)\n\n{}",
                    mr.number,
                    mr.title,
                    mr.description.as_deref().unwrap_or("")
                );
                self.vcs
                    .squash_merge(
                        &mr.repository_id,
                        effective_source_ref,
                        &mr.target_branch,
                        &message,
                    )
                    .await?
            }
        };

        // 6. Transition d'état
        let now = Utc::now();
        self.mr_repo
            .update_status(
                &mr.id,
                MrStatus::Merged,
                Some(cmd.actor_id),
                Some(now),
                None,
            )
            .await?;

        // 7. Événement timeline
        let guards_bypassed: Vec<&str> = bypassed.iter().map(|k| k.as_str()).collect();
        let mut payload = serde_json::json!({
            "strategy": cmd.strategy,
            "commit_id": merge_cid.as_str(),
            "cross_repo": mr.is_cross_repo(),
        });
        if !guards_bypassed.is_empty() {
            // Phase 43-D — traçabilité du contournement (sans nouveau type SQL)
            payload["guards_bypassed"] = serde_json::json!(guards_bypassed);
        }
        let event = MrEvent::new(mr.id, cmd.actor_id, MrEventType::Merged, payload);
        self.mr_repo.save_event(&event).await?;

        // Phase 42-pre-Fix — Nettoyage de la branche shadow Kage Bunshin
        // (non fatal ; fast-forward : main pointe déjà sur le commit Sensei).
        cleanup_shadow_branch(self.vcs.as_ref(), mr).await;

        // Phase 42-pre-Fix — Le merge écrit directement dans le store : le
        // Sync Hook ne voit rien, donc on persiste nous-mêmes les commits
        // fusionnés (sinon le fix Sensei est absent de la page Commits).
        if let Some(op_repo) = &self.operation_repo {
            record_merged_operations(
                self.vcs.as_ref(),
                op_repo.as_ref(),
                mr.repository_id,
                cmd.actor_id,
                merge_cid.as_str(),
            )
            .await;
        }

        info!(
            mr_id = %mr.id,
            mr_number = mr.number,
            commit = %merge_cid.as_str(),
            cross_repo = mr.is_cross_repo(),
            "✅ MR #{} fusionnée avec succès{}",
            mr.number,
            if mr.is_cross_repo() { " (cross-repo 🕳️)" } else { "" }
        );

        // Phase 34-V2 — Webhook MrMerged (fire-and-forget via Kafka)
        webhook_emit::emit_webhook_fire_and_forget(
            &self.event_publisher,
            domain::entities::webhook::WebhookEventType::MrMerged,
            mr.repository_id,
            cmd.actor_id,
            serde_json::json!({
                "action": "merged",
                "number": mr.number,
                "merge_request": {
                    "id": mr.id,
                    "number": mr.number,
                    "title": &mr.title,
                    "source_branch": &mr.source_branch,
                    "target_branch": &mr.target_branch,
                    "cross_repo": mr.is_cross_repo(),
                },
                "merge_commit_id": merge_cid.as_str(),
                "strategy": format!("{:?}", cmd.strategy),
                "guards_bypassed": guards_bypassed,
                "repository": { "id": mr.repository_id },
                "sender": { "id": cmd.actor_id },
            }),
        );

        // Phase 42-pre-Fix — Déclencher Jutsu sur le commit fusionné.
        // Le merge écrit directement dans le store (pas de git-receive-pack),
        // donc le Sync Hook ne voit rien : sans ceci, merger la MR Sensei ne
        // relançait aucun pipeline (boucle Fail-Fast cassée).
        // Fire-and-forget, non-fatal, même règle que le push : jutsu.yml requis.
        if let Some(publisher) = self.event_publisher.clone() {
            let vcs = self.vcs.clone();
            let repo_id = mr.repository_id;
            let commit_sha = merge_cid.as_str().to_string();
            // Phase D1 — branche déclenchante = branche cible de la MR.
            let target_branch = mr.target_branch.clone();
            tokio::spawn(async move {
                if vcs
                    .read_blob(&repo_id, &commit_sha, "jutsu.yml")
                    .await
                    .is_err()
                {
                    return; // pas de CI configurée
                }
                match publisher
                    .publish_pipeline_requested_with_ref(repo_id, &commit_sha, "push", None, Some(&target_branch))
                    .await
                {
                    Ok(()) => info!(
                        repo_id = %repo_id,
                        commit_sha = %commit_sha,
                        "🥷 Pipeline CI/CD déclenché après merge (jutsu.yml détecté)"
                    ),
                    Err(e) => warn!(
                        repo_id = %repo_id,
                        error = %e,
                        "⚠️ Pipeline post-merge non déclenché (non-fatal)"
                    ),
                }
            });
        }

        Ok(MergeResult {
            merge_commit_id: merge_cid.to_string(),
        })
    }
}
