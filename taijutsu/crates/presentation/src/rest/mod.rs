//! Adaptateur REST — Serveur HTTP via Axum.

pub mod auth_middleware;
pub mod auth_routes;
pub mod federation;
pub mod git_http;
pub mod git_receive_report; // Phase D2 — refus de push au format Git natif
pub mod routes;
pub mod webhook_routes;
pub mod commit_status_routes;
pub mod pipeline_routes;
pub mod repo_settings_routes;
pub mod merge_guard_routes; // Phase 43-D — Merge Guards 🛡️
pub mod swarm_routes; // Phase 43 — Tribunal de Revue Multi-Agents
