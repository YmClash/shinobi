//! Use Case: ReviewMr — Soumission d'une review sur une MR.

use std::sync::Arc;

use tracing::{info, instrument};
use uuid::Uuid;

use domain::entities::merge_request::{MrEvent, MrEventType, MrReview, MrVerdict};
use domain::errors::DomainError;
use domain::ports::mr_repository::MrRepository;
use domain::ports::repo_repository::RepoRepository;

/// Commande de review d'une MR.
#[derive(Debug)]
pub struct ReviewMrCommand {
    /// UUID du reviewer.
    pub reviewer_id: Uuid,
    /// UUID du dépôt.
    pub repository_id: Uuid,
    /// Numéro de la MR.
    pub mr_number: i32,
    /// Verdict.
    pub verdict: MrVerdict,
    /// Corps de la review (Markdown).
    pub body: Option<String>,
}

pub struct ReviewMrUseCase {
    mr_repo: Arc<dyn MrRepository>,
    repo_repo: Arc<dyn RepoRepository>,
}

impl ReviewMrUseCase {
    pub fn new(
        mr_repo: Arc<dyn MrRepository>,
        repo_repo: Arc<dyn RepoRepository>,
    ) -> Self {
        Self { mr_repo, repo_repo }
    }

    #[instrument(skip(self), fields(reviewer = %cmd.reviewer_id, repo = %cmd.repository_id, mr = cmd.mr_number))]
    pub async fn execute(&self, cmd: ReviewMrCommand) -> Result<MrReview, DomainError> {
        // 1. RBAC — vérifier que le reviewer est collaborateur
        let is_collab = self
            .repo_repo
            .is_collaborator(&cmd.reviewer_id, &cmd.repository_id)
            .await?;
        if !is_collab {
            return Err(DomainError::Forbidden(
                "Seuls les collaborateurs peuvent reviewer une MR".to_string(),
            ));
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
                "Impossible de reviewer une MR qui n'est pas ouverte".to_string(),
            ));
        }

        // 3bis. Anti-spam (post-E2E Phase 43) - pas deux fois le meme verdict
        let existing = self.mr_repo.list_reviews(&mr.id).await?;
        ensure_not_duplicate_verdict(&existing, &cmd.reviewer_id, cmd.verdict)?;

        // 4. Créer la review
        let review = MrReview::new(mr.id, cmd.reviewer_id, cmd.verdict, cmd.body);
        self.mr_repo.save_review(&review).await?;

        // 5. Événement timeline
        let event_type = match cmd.verdict {
            MrVerdict::Approve => MrEventType::Approved,
            MrVerdict::ChangesRequested => MrEventType::ChangesRequested,
            MrVerdict::Comment => MrEventType::Reviewed,
        };
        let event = MrEvent::new(
            mr.id,
            cmd.reviewer_id,
            event_type,
            serde_json::json!({"verdict": cmd.verdict.as_sql_str()}),
        );
        self.mr_repo.save_event(&event).await?;

        info!(
            mr_id = %mr.id,
            mr_number = mr.number,
            verdict = %cmd.verdict.as_sql_str(),
            "✅ Review soumise sur MR #{}",
            mr.number
        );

        Ok(review)
    }
}

/// Refuse un verdict décisif (approve / changes_requested) identique au
/// dernier verdict décisif du même reviewer humain sur la MR (anti-spam).
///
/// - Les commentaires (`Comment`) restent toujours permis.
/// - Changer d'avis (approve ↔ changes_requested) reste permis (modèle GitHub).
/// - Les reviews du Swarm (`swarm_run_id` renseigné) sont ignorées : elles
///   sont gérées par run (purge / recréation).
fn ensure_not_duplicate_verdict(
    reviews: &[MrReview],
    reviewer_id: &Uuid,
    verdict: MrVerdict,
) -> Result<(), DomainError> {
    if verdict == MrVerdict::Comment {
        return Ok(());
    }
    let last_decisive = reviews
        .iter()
        .filter(|r| {
            r.reviewer_id == *reviewer_id
                && r.swarm_run_id.is_none()
                && r.verdict != MrVerdict::Comment
        })
        .max_by_key(|r| r.created_at);
    match last_decisive {
        Some(r) if r.verdict == verdict => Err(DomainError::Conflict(match verdict {
            MrVerdict::Approve => "Vous avez déjà approuvé cette MR".to_string(),
            _ => "Vous avez déjà demandé des changements sur cette MR".to_string(),
        })),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn review(reviewer: Uuid, verdict: MrVerdict, swarm: bool) -> MrReview {
        let mut r = MrReview::new(Uuid::new_v4(), reviewer, verdict, None);
        if swarm {
            r.swarm_run_id = Some(Uuid::new_v4());
        }
        r
    }

    #[test]
    fn first_approval_is_allowed() {
        assert!(ensure_not_duplicate_verdict(&[], &Uuid::new_v4(), MrVerdict::Approve).is_ok());
    }

    #[test]
    fn double_approval_is_rejected() {
        let me = Uuid::new_v4();
        let reviews = vec![review(me, MrVerdict::Approve, false)];
        let err = ensure_not_duplicate_verdict(&reviews, &me, MrVerdict::Approve).unwrap_err();
        assert!(matches!(err, DomainError::Conflict(_)));
    }

    #[test]
    fn changing_mind_is_allowed() {
        let me = Uuid::new_v4();
        let mut first = review(me, MrVerdict::Approve, false);
        first.created_at -= chrono::Duration::seconds(10);
        let reviews = vec![first.clone(), review(me, MrVerdict::ChangesRequested, false)];
        assert!(ensure_not_duplicate_verdict(&reviews, &me, MrVerdict::Approve).is_ok());
        assert!(ensure_not_duplicate_verdict(&[first], &me, MrVerdict::ChangesRequested).is_ok());
    }

    #[test]
    fn comments_are_never_blocked_nor_reset_the_verdict() {
        let me = Uuid::new_v4();
        let mut approve = review(me, MrVerdict::Approve, false);
        approve.created_at -= chrono::Duration::seconds(10);
        let reviews = vec![approve, review(me, MrVerdict::Comment, false)];
        assert!(ensure_not_duplicate_verdict(&reviews, &me, MrVerdict::Comment).is_ok());
        // Un commentaire intermédiaire n'efface pas l'approbation précédente.
        assert!(ensure_not_duplicate_verdict(&reviews, &me, MrVerdict::Approve).is_err());
    }

    #[test]
    fn other_reviewers_and_swarm_bots_are_ignored() {
        let me = Uuid::new_v4();
        let reviews = vec![
            review(Uuid::new_v4(), MrVerdict::Approve, false),
            review(me, MrVerdict::Approve, true),
        ];
        assert!(ensure_not_duplicate_verdict(&reviews, &me, MrVerdict::Approve).is_ok());
    }
}
