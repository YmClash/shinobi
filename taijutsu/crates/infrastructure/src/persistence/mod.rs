//! Fūinjutsu — Adaptateurs de persistence.

pub mod anbu_repo;
pub mod postgres_actor_repo;
pub mod postgres_chunk_repo;
pub mod postgres_federation_repo;
pub mod postgres_issue_repo;
pub mod postgres_mr_repo;
pub mod postgres_notification_repo;
pub mod postgres_repo;
pub mod postgres_repo_repo;
pub mod postgres_repo_audit; // Phase D2 — repo_audit_events
pub mod postgres_review_repo;
pub mod postgres_webhook_repo;
pub mod postgres_commit_status_repo;
pub mod postgres_pipeline_repo;
pub mod postgres_swarm_repo;
