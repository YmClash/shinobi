//! Nettoyage des branches shadow & cycle de vie des MR Kage Bunshin — Phase 42-pre-Fix / Session 8 Ch3 🧹
//!
//! Regroupe la gestion du cycle de vie des MR auto-heal Kage Bunshin :
//! - Résolution sûre de la branche cible (`parent.ref_name` vérifiée, jamais tag/SHA/shadow) ;
//! - Auto-fermeture best-effort des MR `kage-bunshin/*` obsolètes lors d'un nouveau heal
//!   ou d'une mise à jour / suppression de la branche cible ;
//! - Suppression non fatale des branches `kage-bunshin/*` (MR mergée, fermée, auto-fermée
//!   ou orpheline après échec de création de MR). Les branches humaines ne sont jamais touchées.

use chrono::Utc;
use tracing::{info, warn};
use uuid::Uuid;

use domain::entities::merge_request::{MergeRequest, MrEvent, MrEventType, MrStatus};
use domain::entities::pipeline::{is_shadow_branch, normalize_branch};
use domain::ports::mr_repository::MrRepository;
use domain::ports::vcs_engine::{RefKind, VcsEngine};

/// Préfixe réservé aux branches shadow créées par le Kage Bunshin.
/// Phase D1 — la source unique vit désormais dans le domaine (anti-boucle).
pub use domain::entities::pipeline::SHADOW_BRANCH_PREFIX;

/// `true` si `value` ressemble à un SHA-1 (40 hex) ou SHA-256 (64 hex) détaché.
fn is_detached_commit_sha(value: &str) -> bool {
    (value.len() == 40 || value.len() == 64) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Session 8 Ch3 (Garde-fou #2) — Détermine la branche cible candidate pour une MR
/// Kage Bunshin à partir de `parent.ref_name` et de `default_branch`.
///
/// Rejette explicitement :
/// - les valeurs vides ;
/// - les tags (`refs/tags/*`) et toute ref non-branche (`refs/*` hors `refs/heads/*`) ;
/// - `HEAD` et les SHA détachés (40 ou 64 caractères hexadécimaux) ;
/// - toute branche shadow `kage-bunshin/*` (défense anti-boucle).
pub fn resolve_heal_target_branch(parent_ref: Option<&str>, default_branch: &str) -> String {
    let fallback_raw = normalize_branch(default_branch);
    let fallback = if fallback_raw.is_empty()
        || is_shadow_branch(fallback_raw)
        || fallback_raw.starts_with("refs/")
    {
        "main"
    } else {
        fallback_raw
    };

    let Some(raw) = parent_ref else {
        return fallback.to_string();
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return fallback.to_string();
    }
    // Rejeter explicitement les tags et autres espaces `refs/*` hors `refs/heads/*`.
    if trimmed.starts_with("refs/tags/")
        || (trimmed.starts_with("refs/") && !trimmed.starts_with("refs/heads/"))
    {
        return fallback.to_string();
    }

    let branch = normalize_branch(trimmed);
    if branch.is_empty()
        || branch == "HEAD"
        || is_shadow_branch(branch)
        || is_detached_commit_sha(branch)
    {
        return fallback.to_string();
    }

    branch.to_string()
}

/// Session 8 Ch3 (Garde-fou #2) — Résout la branche cible et vérifie via
/// `vcs.list_refs()` que cette branche existe toujours dans le dépôt ; sinon
/// repli propre sur `default_branch` (ou `"main"`).
pub async fn resolve_existing_heal_target_branch(
    vcs: &dyn VcsEngine,
    repo_id: &Uuid,
    parent_ref: Option<&str>,
    default_branch: &str,
) -> String {
    let candidate = resolve_heal_target_branch(parent_ref, default_branch);
    let fallback = resolve_heal_target_branch(None, default_branch);
    if candidate == fallback {
        return candidate;
    }

    match vcs.list_refs(repo_id).await {
        Ok(refs) => {
            if refs
                .iter()
                .any(|r| r.kind == RefKind::Branch && r.name == candidate)
            {
                candidate
            } else {
                warn!(
                    repo_id = %repo_id,
                    candidate = %candidate,
                    fallback = %fallback,
                    "⚠️ Branche cible du pipeline parent introuvable — repli sur la branche par défaut"
                );
                fallback
            }
        }
        Err(e) => {
            warn!(
                repo_id = %repo_id,
                candidate = %candidate,
                fallback = %fallback,
                error = %e,
                "⚠️ Impossible de vérifier les branches via list_refs — repli sur la branche par défaut"
            );
            fallback
        }
    }
}

/// Supprime la branche source de la MR si (et seulement si) c'est une
/// branche shadow d'une MR intra-repo.
pub async fn cleanup_shadow_branch(vcs: &dyn VcsEngine, mr: &MergeRequest) {
    if mr.is_cross_repo() || !mr.source_branch.starts_with(SHADOW_BRANCH_PREFIX) {
        return;
    }

    match vcs.delete_branch(&mr.repository_id, &mr.source_branch).await {
        Ok(true) => info!(
            mr_id = %mr.id,
            branch = %mr.source_branch,
            "🧹 Branche shadow supprimée"
        ),
        Ok(false) => info!(
            mr_id = %mr.id,
            branch = %mr.source_branch,
            "🧹 Branche shadow absente — rien à supprimer"
        ),
        Err(e) => warn!(
            mr_id = %mr.id,
            branch = %mr.source_branch,
            error = %e,
            "⚠️ Suppression de la branche shadow échouée (non-fatal)"
        ),
    }
}

/// Session 8 Ch3 — Supprime une branche shadow orpheline (ex. `publish_shadow_branch`
/// réussi mais `create_heal_mr` échoué). Ne touche jamais une branche humaine.
pub async fn cleanup_orphan_shadow_branch(vcs: &dyn VcsEngine, repo_id: &Uuid, branch: &str) {
    let name = normalize_branch(branch);
    if !name.starts_with(SHADOW_BRANCH_PREFIX) {
        return;
    }

    match vcs.delete_branch(repo_id, name).await {
        Ok(true) => info!(
            repo_id = %repo_id,
            branch = %name,
            "🧹 Branche shadow orpheline supprimée"
        ),
        Ok(false) => info!(
            repo_id = %repo_id,
            branch = %name,
            "🧹 Branche shadow orpheline déjà absente"
        ),
        Err(e) => warn!(
            repo_id = %repo_id,
            branch = %name,
            error = %e,
            "⚠️ Suppression de la branche shadow orpheline échouée (non-fatal)"
        ),
    }
}

/// Session 8 Ch3 (Garde-fous #2 & #3) — Auto-ferme en best-effort les MR Kage Bunshin
/// ouvertes ciblant `target_branch` et purge leurs branches shadow associées.
///
/// - Ne touche **jamais** une MR humaine ni cross-repo ;
/// - N'échoue jamais (les erreurs BDD/VCS sont loguées en `warn!`) ;
/// - Enregistre un événement timeline `Closed` explicite (`Remplacée par #N` lors
///   d'un nouveau heal, `Branche cible mise à jour` / `Branche cible supprimée` sur push).
#[allow(clippy::too_many_arguments)]
pub async fn close_obsolete_shadow_mrs(
    mr_repo: &dyn MrRepository,
    vcs: &dyn VcsEngine,
    repo_id: &Uuid,
    target_branch: &str,
    exclude_mr_id: Option<Uuid>,
    actor_id: Uuid,
    superseded_by_mr_number: Option<i64>,
    reason: &str,
) -> usize {
    let target = normalize_branch(target_branch);
    if target.is_empty() || is_shadow_branch(target) {
        return 0;
    }

    let open_shadow_mrs = match mr_repo.list_open_shadow_mrs_by_target(repo_id, target).await {
        Ok(mrs) => mrs,
        Err(e) => {
            warn!(
                repo_id = %repo_id,
                target = %target,
                error = %e,
                "⚠️ Impossible de lister les MR Kage Bunshin obsolètes (non-fatal)"
            );
            return 0;
        }
    };

    let summary = match superseded_by_mr_number {
        Some(n) => format!("Remplacée par #{n}"),
        None if reason == "target_branch_deleted" => "Branche cible supprimée".to_string(),
        None => "Branche cible mise à jour".to_string(),
    };

    let mut closed = 0usize;
    for old_mr in open_shadow_mrs {
        if Some(old_mr.id) == exclude_mr_id {
            continue;
        }
        // Défense en profondeur : uniquement les MR intra-repo `kage-bunshin/*`.
        if old_mr.is_cross_repo() || !old_mr.source_branch.starts_with(SHADOW_BRANCH_PREFIX) {
            continue;
        }

        match mr_repo
            .update_status(&old_mr.id, MrStatus::Closed, None, None, Some(Utc::now()))
            .await
        {
            Ok(true) => {
                let event = MrEvent::new(
                    old_mr.id,
                    actor_id,
                    MrEventType::Closed,
                    serde_json::json!({
                        "auto_closed": true,
                        "reason": reason,
                        "summary": &summary,
                        "superseded_by_mr_number": superseded_by_mr_number,
                    }),
                );
                if let Err(e) = mr_repo.save_event(&event).await {
                    warn!(
                        mr_id = %old_mr.id,
                        error = %e,
                        "⚠️ Impossible d'enregistrer l'événement timeline de fermeture auto (non-fatal)"
                    );
                }

                cleanup_shadow_branch(vcs, &old_mr).await;
                info!(
                    mr_id = %old_mr.id,
                    mr_number = old_mr.number,
                    target = %target,
                    summary = %summary,
                    "🥷🧹 MR Kage Bunshin obsolète #{} auto-fermée ({})",
                    old_mr.number,
                    summary
                );
                closed += 1;
            }
            Ok(false) => {}
            Err(e) => warn!(
                mr_id = %old_mr.id,
                error = %e,
                "⚠️ Auto-fermeture de la MR Kage Bunshin obsolète échouée (non-fatal)"
            ),
        }
    }

    closed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use async_trait::async_trait;
    use chrono::DateTime;
    use domain::entities::content_id::ContentId;
    use domain::entities::merge_request::MrReview;
    use domain::errors::DomainError;
    use domain::ports::vcs_engine::{FileDiff, RefInfo, TreeEntry};

    /// Mock VCS : enregistre les `delete_branch`, retourne des `refs` configurables.
    struct RecordingVcs {
        deleted: Mutex<Vec<String>>,
        refs: Vec<RefInfo>,
        fail: bool,
    }

    impl RecordingVcs {
        fn new(fail: bool) -> Self {
            Self {
                deleted: Mutex::new(vec![]),
                refs: vec![],
                fail,
            }
        }

        fn with_refs(refs: Vec<RefInfo>) -> Self {
            Self {
                deleted: Mutex::new(vec![]),
                refs,
                fail: false,
            }
        }
    }

    #[async_trait]
    impl VcsEngine for RecordingVcs {
        async fn delete_branch(&self, _: &Uuid, branch: &str) -> Result<bool, DomainError> {
            self.deleted.lock().unwrap().push(branch.to_string());
            if self.fail {
                Err(DomainError::VcsError("boom".into()))
            } else {
                Ok(true)
            }
        }
        async fn init_workspace(&self, _: &Uuid, _: &Uuid) -> Result<(), DomainError> { Ok(()) }
        async fn create_operation(&self, _: &Uuid, _: &str, _: &[String], _: &[(String, Vec<u8>)]) -> Result<ContentId, DomainError> { Ok(ContentId::new("mock".to_string())) }
        async fn resolve_head(&self, _: &Uuid) -> Result<Option<ContentId>, DomainError> { Ok(None) }
        async fn diff_since(&self, _: &Uuid, _: &ContentId) -> Result<Vec<String>, DomainError> { Ok(vec![]) }
        async fn list_tree(&self, _: &Uuid, _: &str, _: &str) -> Result<Vec<TreeEntry>, DomainError> { Ok(vec![]) }
        async fn read_blob(&self, _: &Uuid, _: &str, _: &str) -> Result<Vec<u8>, DomainError> { Ok(vec![]) }
        async fn list_refs(&self, _: &Uuid) -> Result<Vec<RefInfo>, DomainError> {
            if self.fail {
                Err(DomainError::VcsError("list_refs fail".into()))
            } else {
                Ok(self.refs.clone())
            }
        }
        async fn diff_content(&self, _: &Uuid, _: &ContentId) -> Result<Vec<FileDiff>, DomainError> { Ok(vec![]) }
        async fn can_fast_forward(&self, _: &Uuid, _: &str, _: &str) -> Result<bool, DomainError> { Ok(true) }
        async fn merge_fast_forward(&self, _: &Uuid, _: &str, _: &str) -> Result<ContentId, DomainError> { Ok(ContentId::new("m")) }
        async fn squash_merge(&self, _: &Uuid, _: &str, _: &str, _: &str) -> Result<ContentId, DomainError> { Ok(ContentId::new("m")) }
        async fn diff_merge_base(&self, _: &Uuid, _: &str, _: &str) -> Result<Vec<FileDiff>, DomainError> { Ok(vec![]) }
        async fn clone_workspace(&self, _: &Uuid, _: &Uuid, _: &Uuid, _: &Uuid) -> Result<(), DomainError> { Ok(()) }
        async fn fetch_fork_refs(&self, _: &Uuid, _: &Uuid) -> Result<(), DomainError> { Ok(()) }
        async fn cleanup_fork_remote(&self, _: &Uuid, _: &Uuid) -> Result<(), DomainError> { Ok(()) }
    }

    struct MemMrRepo {
        mrs: Mutex<Vec<MergeRequest>>,
        events: Mutex<Vec<MrEvent>>,
    }

    impl MemMrRepo {
        fn new(mrs: Vec<MergeRequest>) -> Self {
            Self {
                mrs: Mutex::new(mrs),
                events: Mutex::new(vec![]),
            }
        }
    }

    #[async_trait]
    impl MrRepository for MemMrRepo {
        async fn save(&self, mr: &MergeRequest) -> Result<(), DomainError> {
            self.mrs.lock().unwrap().push(mr.clone());
            Ok(())
        }
        async fn find_by_id(&self, id: &Uuid) -> Result<Option<MergeRequest>, DomainError> {
            Ok(self.mrs.lock().unwrap().iter().find(|m| m.id == *id).cloned())
        }
        async fn find_by_repo_and_number(&self, _: &Uuid, _: i32) -> Result<Option<MergeRequest>, DomainError> { Ok(None) }
        async fn list_by_repo(&self, _: &Uuid, _: Option<MrStatus>, _: usize, _: usize) -> Result<Vec<MergeRequest>, DomainError> { Ok(vec![]) }
        async fn update_status(&self, id: &Uuid, status: MrStatus, _: Option<Uuid>, _: Option<DateTime<Utc>>, closed_at: Option<DateTime<Utc>>) -> Result<bool, DomainError> {
            let mut guard = self.mrs.lock().unwrap();
            if let Some(m) = guard.iter_mut().find(|m| m.id == *id) {
                m.status = status;
                m.closed_at = closed_at;
                return Ok(true);
            }
            Ok(false)
        }
        async fn next_number(&self, _: &Uuid) -> Result<i32, DomainError> { Ok(1) }
        async fn find_open_by_branches(&self, _: &Uuid, _: &str, _: &str) -> Result<Option<MergeRequest>, DomainError> { Ok(None) }
        async fn count_by_repo(&self, _: &Uuid, _: Option<MrStatus>) -> Result<i64, DomainError> { Ok(0) }
        async fn list_open_by_source(&self, _: &Uuid, _: &str) -> Result<Vec<MergeRequest>, DomainError> { Ok(vec![]) }
        async fn list_open_cross_repo_by_target(&self, _: &Uuid) -> Result<Vec<MergeRequest>, DomainError> { Ok(vec![]) }
        async fn list_open_shadow_mrs_by_target(&self, repo_id: &Uuid, target_branch: &str) -> Result<Vec<MergeRequest>, DomainError> {
            Ok(self
                .mrs
                .lock()
                .unwrap()
                .iter()
                .filter(|m| {
                    m.repository_id == *repo_id
                        && m.is_open()
                        && !m.is_cross_repo()
                        && m.target_branch == target_branch
                        && m.source_branch.starts_with(SHADOW_BRANCH_PREFIX)
                })
                .cloned()
                .collect())
        }
        async fn save_review(&self, _: &MrReview) -> Result<(), DomainError> { Ok(()) }
        async fn list_reviews(&self, _: &Uuid) -> Result<Vec<MrReview>, DomainError> { Ok(vec![]) }
        async fn delete_reviews_by_swarm_run(&self, _: &Uuid) -> Result<u64, DomainError> { Ok(0) }
        async fn save_event(&self, event: &MrEvent) -> Result<(), DomainError> {
            self.events.lock().unwrap().push(event.clone());
            Ok(())
        }
        async fn list_events(&self, _: &Uuid) -> Result<Vec<MrEvent>, DomainError> {
            Ok(self.events.lock().unwrap().clone())
        }
    }

    fn mr(source: &str) -> MergeRequest {
        MergeRequest::new(Uuid::new_v4(), Uuid::new_v4(), 1, "t".into(), None, source.into(), "main".into())
    }

    #[tokio::test]
    async fn shadow_branch_is_deleted() {
        let vcs = RecordingVcs::new(false);
        cleanup_shadow_branch(&vcs, &mr("kage-bunshin/abc-Futon_Check")).await;
        assert_eq!(*vcs.deleted.lock().unwrap(), vec!["kage-bunshin/abc-Futon_Check"]);
    }

    #[tokio::test]
    async fn human_branch_is_never_touched() {
        let vcs = RecordingVcs::new(false);
        cleanup_shadow_branch(&vcs, &mr("feature/auth")).await;
        assert!(vcs.deleted.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn cross_repo_mr_is_never_touched() {
        let vcs = RecordingVcs::new(false);
        let mut m = mr("kage-bunshin/x");
        m.source_repository_id = Some(Uuid::new_v4());
        cleanup_shadow_branch(&vcs, &m).await;
        assert!(vcs.deleted.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn delete_failure_is_swallowed() {
        let vcs = RecordingVcs::new(true);
        // Ne doit ni paniquer ni propager d'erreur (retour `()`).
        cleanup_shadow_branch(&vcs, &mr("kage-bunshin/x")).await;
        assert_eq!(vcs.deleted.lock().unwrap().len(), 1);
    }

    #[test]
    fn resolve_heal_target_branch_normalizes_and_rejects_tags_sha_and_shadow() {
        assert_eq!(resolve_heal_target_branch(Some("refs/heads/feat/auth"), "main"), "feat/auth");
        assert_eq!(resolve_heal_target_branch(Some("release/1.0"), "main"), "release/1.0");
        assert_eq!(resolve_heal_target_branch(None, "develop"), "develop");
        assert_eq!(resolve_heal_target_branch(Some("  "), ""), "main");
        // Garde-fou #2 : rejeter tags, SHA détachés, HEAD et branches shadow
        assert_eq!(resolve_heal_target_branch(Some("refs/tags/v1.0.0"), "main"), "main");
        assert_eq!(resolve_heal_target_branch(Some("refs/remotes/origin/feat"), "main"), "main");
        assert_eq!(resolve_heal_target_branch(Some(&"a".repeat(40)), "main"), "main");
        assert_eq!(resolve_heal_target_branch(Some(&"b".repeat(64)), "main"), "main");
        assert_eq!(resolve_heal_target_branch(Some("HEAD"), "main"), "main");
        assert_eq!(resolve_heal_target_branch(Some("kage-bunshin/build/1234"), "main"), "main");
    }

    #[tokio::test]
    async fn resolve_existing_heal_target_branch_checks_live_branches_and_falls_back() {
        let repo_id = Uuid::new_v4();
        let vcs = RecordingVcs::with_refs(vec![
            RefInfo { name: "main".into(), target: "1".repeat(40), kind: RefKind::Branch },
            RefInfo { name: "feat/pay".into(), target: "2".repeat(40), kind: RefKind::Branch },
            RefInfo { name: "v1.0".into(), target: "3".repeat(40), kind: RefKind::Tag },
        ]);

        // Branche existante → conservée
        assert_eq!(
            resolve_existing_heal_target_branch(&vcs, &repo_id, Some("refs/heads/feat/pay"), "main").await,
            "feat/pay"
        );
        // Branche supprimée entre-temps → repli sur default_branch
        assert_eq!(
            resolve_existing_heal_target_branch(&vcs, &repo_id, Some("feat/deleted"), "main").await,
            "main"
        );
        // Nom correspondant uniquement à un tag (RefKind::Tag) → repli sur default_branch
        assert_eq!(
            resolve_existing_heal_target_branch(&vcs, &repo_id, Some("v1.0"), "main").await,
            "main"
        );
    }

    #[tokio::test]
    async fn close_obsolete_shadow_mrs_supersedes_and_purges_without_touching_human_mrs() {
        let repo_id = Uuid::new_v4();
        let actor_id = Uuid::new_v4();

        let old_shadow = MergeRequest::new(
            repo_id, actor_id, 10, "Auto-fix #1".into(), None,
            "kage-bunshin/test/1111".into(), "feat/pay".into(),
        );
        let new_shadow = MergeRequest::new(
            repo_id, actor_id, 12, "Auto-fix #2".into(), None,
            "kage-bunshin/test/2222".into(), "feat/pay".into(),
        );
        let human_mr = MergeRequest::new(
            repo_id, actor_id, 11, "Human PR".into(), None,
            "feat/human".into(), "feat/pay".into(),
        );
        let other_branch_shadow = MergeRequest::new(
            repo_id, actor_id, 13, "Auto-fix main".into(), None,
            "kage-bunshin/test/3333".into(), "main".into(),
        );

        let mr_repo = MemMrRepo::new(vec![
            old_shadow.clone(),
            new_shadow.clone(),
            human_mr.clone(),
            other_branch_shadow.clone(),
        ]);
        let vcs = RecordingVcs::new(false);

        // 1. Nouveau heal #12 sur `feat/pay` → ferme uniquement #10 et supprime sa branche shadow
        let closed = close_obsolete_shadow_mrs(
            &mr_repo,
            &vcs,
            &repo_id,
            "refs/heads/feat/pay",
            Some(new_shadow.id),
            actor_id,
            Some(12),
            "superseded_by_new_heal",
        )
        .await;
        assert_eq!(closed, 1);
        assert_eq!(mr_repo.find_by_id(&old_shadow.id).await.unwrap().unwrap().status, MrStatus::Closed);
        assert_eq!(mr_repo.find_by_id(&new_shadow.id).await.unwrap().unwrap().status, MrStatus::Open);
        assert_eq!(mr_repo.find_by_id(&human_mr.id).await.unwrap().unwrap().status, MrStatus::Open);
        assert_eq!(mr_repo.find_by_id(&other_branch_shadow.id).await.unwrap().unwrap().status, MrStatus::Open);
        assert_eq!(*vcs.deleted.lock().unwrap(), vec!["kage-bunshin/test/1111"]);

        let events = mr_repo.events.lock().unwrap().clone();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].payload["summary"], "Remplacée par #12");
        assert_eq!(events[0].payload["superseded_by_mr_number"], 12);

        // 2. Push humain sur `feat/pay` → ferme #12 avec résumé « Branche cible mise à jour »
        let closed_push = close_obsolete_shadow_mrs(
            &mr_repo,
            &vcs,
            &repo_id,
            "feat/pay",
            None,
            actor_id,
            None,
            "target_branch_updated",
        )
        .await;
        assert_eq!(closed_push, 1);
        assert_eq!(mr_repo.find_by_id(&new_shadow.id).await.unwrap().unwrap().status, MrStatus::Closed);
        assert_eq!(mr_repo.find_by_id(&human_mr.id).await.unwrap().unwrap().status, MrStatus::Open);
        assert_eq!(mr_repo.events.lock().unwrap()[1].payload["summary"], "Branche cible mise à jour");

        // 3. Suppression branche `main` → ferme #13 avec résumé « Branche cible supprimée »
        let closed_del = close_obsolete_shadow_mrs(
            &mr_repo,
            &vcs,
            &repo_id,
            "refs/heads/main",
            None,
            actor_id,
            None,
            "target_branch_deleted",
        )
        .await;
        assert_eq!(closed_del, 1);
        assert_eq!(mr_repo.events.lock().unwrap()[2].payload["summary"], "Branche cible supprimée");
    }

    #[tokio::test]
    async fn cleanup_orphan_shadow_branch_only_deletes_shadow_prefix() {
        let repo_id = Uuid::new_v4();
        let vcs = RecordingVcs::new(false);
        cleanup_orphan_shadow_branch(&vcs, &repo_id, "main").await;
        cleanup_orphan_shadow_branch(&vcs, &repo_id, "refs/heads/kage-bunshin/lint/abcd").await;
        assert_eq!(*vcs.deleted.lock().unwrap(), vec!["kage-bunshin/lint/abcd"]);
    }
}
