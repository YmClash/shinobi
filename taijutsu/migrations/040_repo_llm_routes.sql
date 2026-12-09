-- Phase 42-pre V2 — Surcharge du routage LLM par dépôt.
--
-- Objet JSONB optionnel : { "default"?, "oracle"?, "sensei"?, "kage_bunshin"?,
-- "sannin"?, "ronin"? } avec valeurs logiques (ollama|gemini|openai|deepseek|vllm|auto).
-- `{}` (défaut) = hérite intégralement des routes globales du serveur (LLM_ROUTE_*).
-- Privacy by Design : `allow_external_llm` prime toujours sur `llm_routes`.

ALTER TABLE repositories
    ADD COLUMN IF NOT EXISTS llm_routes JSONB NOT NULL DEFAULT '{}'::jsonb;

