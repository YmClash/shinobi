//! Entités métier du domaine SHINOBI.

pub mod actor;
pub mod anbu_checkpoint;
pub mod content_id;
pub mod operation;
pub mod repository;
pub mod merge_request;
pub mod federation;
pub mod issue;
pub mod mention;
pub mod notification;
pub mod session;
pub mod webhook;
pub mod commit_status;
pub mod pipeline;
pub mod jutsu_config;
pub mod kage_bunshin;
pub mod swarm;
pub mod merge_guard;
pub mod branch_protection; // Phase D2 — Protection de branche au push
pub mod repo_audit; // Phase D2 — Journal d'audit générique par dépôt
pub mod poll_interval; // Phase D7 — Calcul max.poll.interval.ms & sizing workers Kafka
pub mod llm_routing; // Phase 42-pre V2 — Surcharge du routage LLM par dépôt
