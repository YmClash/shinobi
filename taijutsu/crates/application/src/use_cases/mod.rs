pub mod analyze_operation;
pub mod bulk_import_github;
pub mod close_mr;
pub mod shadow_branch_cleanup;
pub mod merged_operations;
pub mod update_repo_settings;
pub mod close_issue;
pub mod comment_issue;
pub mod create_checkpoint;
pub mod create_issue;
pub mod create_mr;
pub mod create_cross_repo_mr;
pub mod create_operation;
pub mod create_pat;
pub mod create_repository;
pub mod create_service_account;
pub mod delete_repository;
pub mod emit_webhook_event;
pub mod fork_repository;
pub mod get_blob;
pub mod get_ipfs_content;
pub mod get_issue;
pub mod get_mr;
pub mod get_operation;
pub mod get_operation_diff;
pub mod get_reviews;
pub mod get_score_history;
pub mod get_tree;
pub mod import_github_repo;
pub mod list_checkpoints;
pub mod list_github_repos;
pub mod list_issues;
pub mod list_mrs;
pub mod list_operations;
pub mod list_refs;
pub mod list_repositories;
pub mod login_actor;
pub mod manage_labels;
pub mod manage_webhooks;
pub mod mention_service;
pub mod merge_mr;
pub mod merge_guard; // Phase 43-D — Merge Guards 🛡️
pub mod mr_diff;
pub mod oauth_github;
pub mod purge_trash;
pub mod register_actor;
pub mod resolve_ipfs;
pub mod resolve_repo;
pub mod review_mr;
pub mod review_operation;
pub mod search_chunks;
pub mod sensei_chat;
pub mod update_issue;
pub mod webhook_emit;
pub mod manage_commit_statuses;
pub mod parse_jutsu_config;
pub mod run_pipeline;
pub mod kage_bunshin;
pub mod finalize_pipeline; // Phase 42-pre-Fix — Kage Bunshin V2
pub mod llm_privacy; // Phase 42 — Privacy Shield Global
pub mod llm_json; // Phase 43 — Parseur JSON LLM (Swarm + Kage Bunshin)
pub mod text_budget; // Phase 42 — troncature UTF-8 sûre + budget par provider
pub mod swarm_prompts; // Phase 43 — Prompts, contexte et Markdown du Tribunal
pub mod related_context; // Phase D5 — Fichiers liés partagés (Swarm + Oracle)
pub mod authorize_branch_push; // Phase D2 — Protection de branche au push
pub mod swarm_review; // Phase 43 — Swarm : Tribunal de Revue Multi-Agents


#[cfg(test)]
mod analyze_operation_test;
#[cfg(test)]
mod create_operation_test;
#[cfg(test)]
mod get_score_history_test;
#[cfg(test)]
pub(crate) mod pipeline_test_support;

