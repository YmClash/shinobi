"use client";

// ═══════════════════════════════════════════════════════════════
// SenseiPanel — Agent Conversationnel IA (Phase 15 — 先生)
//
// Chat streaming en temps réel avec l'agent Sensei.
// Orchestre : Tensai (RAG) + Oracle (Reviews) + LLM (Ollama #2).
//
// Features :
//   - SSE streaming token par token (effet ChatGPT)
//   - Sources RAG affichées comme badges cliquables
//   - Badge Oracle score coloré
//   - Historique multi-tour envoyé au backend
//   - Bouton Stop pour annuler la génération
//   - Quick Actions (Expliquer, Bugs, Optimiser)
// ═══════════════════════════════════════════════════════════════

import React, { useState, useRef, useEffect, useCallback } from "react";
import { createPortal } from "react-dom";
import { SafeMarkdown, type SafeMarkdownClassNames } from "@/components/ui/safe-markdown";
import {
  X,
  Sparkles,
  Send,
  FileCode,
  Loader2,
  Search,
  Zap,
  BookOpen,
  StopCircle,
  Clock,
  Shield,
  Lock,
  Globe,
} from "lucide-react";
import {
  senseiChatStream,
  getSenseiModels,
  warmupSenseiModel,
  type SenseiMessage,
  type SenseiSource,
  type SenseiModelInfo,
  type SenseiLlmInfo,
} from "@/lib/api";
import { getToken } from "@/lib/auth";

interface SenseiPanelProps {
  isOpen: boolean;
  onClose: () => void;
  filePath: string;
  fileContent: string;
  language: string | null;
  owner: string;
  repo: string;
}

interface ChatMessage {
  id: string;
  role: "user" | "assistant" | "system";
  content: string;
  sources?: SenseiSource[];
  oracleScore?: number | null;
  oracleSummary?: string | null;
  model?: string;
  durationMs?: number;
  /** Phase 42 — LLM réellement utilisé + mode de confidentialité. */
  llm?: SenseiLlmInfo | null;
  timestamp: Date;
  isStreaming?: boolean;
}

/** Libellé + tooltip du badge de confidentialité (Phase 42 — Privacy Shield). */
function privacyBadge(llm: SenseiLlmInfo): { label: string; title: string; local: boolean } {
  switch (llm.privacyMode) {
    case "external_allowed":
      return {
        label: `${llm.provider} · ${llm.model}`,
        title: "Ce dépôt autorise l'envoi de code à un LLM externe",
        local: false,
      };
    case "local_fallback":
      return {
        label: `Repli local · ${llm.model}`,
        title: "LLM externe non autorisé pour ce dépôt — réponse générée localement, le code n'a pas quitté le serveur",
        local: true,
      };
    default:
      return {
        label: `Local · ${llm.model}`,
        title: "LLM local — le code n'a pas quitté le serveur",
        local: true,
      };
  }
}

export default function SenseiPanel({
  isOpen,
  onClose,
  filePath,
  fileContent,
  language,
  owner,
  repo,
}: SenseiPanelProps) {
  const [query, setQuery] = useState("");
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [isStreaming, setIsStreaming] = useState(false);
  const [activeModel, setActiveModel] = useState<string | null>(null);
  const [availableModels, setAvailableModels] = useState<SenseiModelInfo[]>([]);
  const [isWarmingUp, setIsWarmingUp] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  const messagesEndRef = useRef<HTMLDivElement>(null);
  const abortControllerRef = useRef<AbortController | null>(null);
  const filename = filePath.split("/").pop() ?? filePath;
  const lineCount = fileContent.split("\n").length;

  // Auto-focus input + fetch effective Sensei models for (owner, repo) when panel opens
  useEffect(() => {
    if (!isOpen) return;
    let cancelled = false;
    setTimeout(() => inputRef.current?.focus(), 200);
    const token = getToken();
    const repoCtx = { owner, repo };
    // Charger le modèle effectif du dépôt (route par dépôt + Privacy Shield) et déclencher le warmup
    getSenseiModels(token, repoCtx)
      .then((data) => {
        if (cancelled) return;
        setAvailableModels(data.models);
        setActiveModel(data.active || null);
        if (data.active) {
          setIsWarmingUp(true);
          warmupSenseiModel(data.active, token, repoCtx)
            .catch(() => {}) // silencieux
            .finally(() => {
              if (!cancelled) setIsWarmingUp(false);
            });
        }
      })
      .catch(() => {}); // silencieux si Sensei est désactivé
    return () => {
      cancelled = true;
    };
  }, [isOpen, owner, repo]);

  // Handler pour changer de modèle
  const handleModelChange = useCallback(async (modelName: string) => {
    setActiveModel(modelName);
    setIsWarmingUp(true);
    try {
      await warmupSenseiModel(modelName, getToken(), { owner, repo });
    } catch {
      // silencieux
    } finally {
      setIsWarmingUp(false);
    }
  }, [owner, repo]);

  // Scroll to bottom on new message
  useEffect(() => {
    messagesEndRef.current?.scrollIntoView({ behavior: "smooth" });
  }, [messages]);

  // ── Quick Actions ──────────────────────────────────────────
  const quickActions = [
    {
      label: "Expliquer",
      icon: BookOpen,
      query: `Explique le fichier ${filename} et son rôle dans le projet`,
    },
    {
      label: "Bugs",
      icon: Search,
      query: `Analyse ${filename} pour trouver des bugs potentiels ou des problèmes de sécurité`,
    },
    {
      label: "Optimiser",
      icon: Zap,
      query: `Comment optimiser les performances du code dans ${filename}`,
    },
  ];

  // ── Stop Generation ───────────────────────────────────────
  const handleStop = useCallback(() => {
    if (abortControllerRef.current) {
      abortControllerRef.current.abort();
      abortControllerRef.current = null;
      setIsStreaming(false);

      // Mark last assistant message as no longer streaming
      setMessages((prev) =>
        prev.map((msg, i) =>
          i === prev.length - 1 && msg.role === "assistant"
            ? { ...msg, isStreaming: false }
            : msg,
        ),
      );
    }
  }, []);

  // ── Send Query ─────────────────────────────────────────────
  const handleSend = useCallback(
    (inputQuery?: string) => {
      const q = inputQuery ?? query;
      if (!q.trim() || isStreaming) return;

      // Build conversation history for multi-turn
      const history: SenseiMessage[] = messages
        .filter((m) => m.role === "user" || m.role === "assistant")
        .map((m) => ({
          role: m.role as "user" | "assistant",
          content: m.content,
        }));

      // Add user message
      const userMsg: ChatMessage = {
        id: crypto.randomUUID(),
        role: "user",
        content: q,
        timestamp: new Date(),
      };

      // Add placeholder assistant message for streaming
      const assistantMsgId = crypto.randomUUID();
      const assistantMsg: ChatMessage = {
        id: assistantMsgId,
        role: "assistant",
        content: "",
        timestamp: new Date(),
        isStreaming: true,
      };

      setMessages((prev) => [...prev, userMsg, assistantMsg]);
      setQuery("");
      setIsStreaming(true);

      // Phase 42 — le backend tronque selon le provider (local 12k / distant 64k).
      // Ici, simple plafond de sécurité pour limiter la taille de la requête HTTP.
      const MAX_FILE_CHARS = 64_000;
      const truncatedContent =
        fileContent.length > MAX_FILE_CHARS
          ? fileContent.slice(0, MAX_FILE_CHARS) + "\n// ... (tronqué)"
          : fileContent;

      // Start SSE stream
      const controller = senseiChatStream(
        {
          query: q,
          file_path: filePath,
          file_content: truncatedContent || undefined,
          language,
          owner,
          repo,
          history,
        },
        {
          onContext: (sources, oracleScore, oracleSummary, llm) => {
            if (llm?.model) {
              setActiveModel(llm.model);
            }
            // Update the assistant message with context metadata
            setMessages((prev) =>
              prev.map((msg) =>
                msg.id === assistantMsgId
                  ? { ...msg, sources, oracleScore, oracleSummary, llm }
                  : msg,
              ),
            );
          },
          onToken: (token) => {
            // Append token to the streaming message
            setMessages((prev) =>
              prev.map((msg) =>
                msg.id === assistantMsgId
                  ? { ...msg, content: msg.content + token }
                  : msg,
              ),
            );
          },
          onDone: (model, durationMs) => {
            setIsStreaming(false);
            setActiveModel(model);
            abortControllerRef.current = null;
            // Finalize the assistant message
            setMessages((prev) =>
              prev.map((msg) =>
                msg.id === assistantMsgId
                  ? { ...msg, isStreaming: false, model, durationMs }
                  : msg,
              ),
            );
          },
          onError: (error) => {
            setIsStreaming(false);
            abortControllerRef.current = null;
            setMessages((prev) =>
              prev.map((msg) =>
                msg.id === assistantMsgId
                  ? {
                      ...msg,
                      role: "system" as const,
                      // Refus Privacy Shield (🔒) : message explicite, pas un « bug ».
                      content: error.startsWith("🔒")
                        ? error
                        : `⚠️ Erreur Sensei : ${error}`,
                      isStreaming: false,
                    }
                  : msg,
              ),
            );
          },
        },
        getToken(),
      );

      abortControllerRef.current = controller;
    },
    [
      query,
      isStreaming,
      messages,
      filePath,
      fileContent,
      language,
      owner,
      repo,
    ],
  );

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      handleSend();
    }
  };

  if (!isOpen) return null;

  return createPortal(
    <div className="sensei-overlay" onClick={onClose}>
      <div className="sensei-panel" onClick={(e) => e.stopPropagation()}>
        {/* ── Header ──────────────────────────────────── */}
        <div className="sensei-header">
          <div className="sensei-header-left">
            <Sparkles size={18} className="sensei-icon-sparkle" />
            <span className="sensei-title">Sensei 先生</span>
            {availableModels.length > 1 ? (
              <select
                className="sensei-model-select"
                value={activeModel || ""}
                onChange={(e) => handleModelChange(e.target.value)}
                disabled={isStreaming}
                title="Sélectionner le modèle LLM"
              >
                {availableModels.map((m) => (
                  <option key={m.name} value={m.name}>
                    {m.size > 0
                      ? `${m.name} (${(m.size / 1e9).toFixed(1)} GB)`
                      : m.provider
                        ? `${m.provider} · ${m.name}`
                        : m.name}
                  </option>
                ))}
              </select>
            ) : availableModels.length === 1 ? (
              <span className="sensei-model-badge" title="Modèle effectif pour ce dépôt">
                {availableModels[0].size > 0
                  ? `${availableModels[0].name} (${(availableModels[0].size / 1e9).toFixed(1)} GB)`
                  : availableModels[0].provider
                    ? `${availableModels[0].provider} · ${availableModels[0].name}`
                    : availableModels[0].name}
              </span>
            ) : activeModel ? (
              <span className="sensei-model-badge">{activeModel}</span>
            ) : null}
            {isWarmingUp && (
              <span className="sensei-warmup-badge">
                <Loader2 size={12} className="sensei-spinner" />
                chargement…
              </span>
            )}
          </div>
          <button className="sensei-close" onClick={onClose} title="Fermer">
            <X size={18} />
          </button>
        </div>

        {/* ── File Context ────────────────────────────── */}
        <div className="sensei-context">
          <FileCode size={14} />
          <span className="sensei-context-file">{filename}</span>
          <span className="sensei-context-meta">
            {language ?? "text"} · {lineCount} lignes
          </span>
        </div>

        {/* ── Messages ────────────────────────────────── */}
        <div className="sensei-messages">
          {messages.length === 0 && (
            <div className="sensei-welcome">
              <div className="sensei-welcome-icon">🥷</div>
              <h3>Posez une question à Sensei</h3>
              <p>
                Je consulte <strong>Tensai</strong> (mémoire sémantique) et{" "}
                <strong>Oracle</strong> (qualité du code) pour vous guider.
              </p>

              {/* Quick Actions */}
              <div className="sensei-quick-actions">
                {quickActions.map((action) => (
                  <button
                    key={action.label}
                    className="sensei-quick-btn"
                    onClick={() => handleSend(action.query)}
                  >
                    <action.icon size={14} />
                    <span>{action.label}</span>
                  </button>
                ))}
              </div>
            </div>
          )}

          {messages.map((msg) => (
            <div
              key={msg.id}
              className={`sensei-msg sensei-msg-${msg.role}`}
            >
              <div className="sensei-msg-content">
                {msg.role === "user" ? (
                  <p>{msg.content}</p>
                ) : msg.role === "system" ? (
                  <p className="sensei-msg-error">{msg.content}</p>
                ) : (
                  <>
                    {/* Phase 42 — Badge de confidentialité : qui lit ce code ? */}
                    {msg.llm && (() => {
                      const badge = privacyBadge(msg.llm);
                      return (
                        <div
                          className={`sensei-privacy-badge ${
                            badge.local ? "sensei-privacy-local" : "sensei-privacy-external"
                          }`}
                          title={badge.title}
                        >
                          {badge.local ? <Lock size={11} /> : <Globe size={11} />}
                          <span>{badge.label}</span>
                        </div>
                      );
                    })()}
                    {/* Phase D8 — Markdown sécurisé (aucun HTML brut, pas d'image distante) ;
                        SafeMarkdown est mémoïsé : seule la bulle en streaming est re-parsée. */}
                    <SafeMarkdown text={msg.content} className="sensei-msg-md" classNames={SENSEI_MD_CLASSES} />
                    {msg.isStreaming && (
                      <span className="sensei-cursor" />
                    )}

                    {/* Oracle Badge */}
                    {msg.oracleScore != null && (
                      <div className="sensei-oracle-badge">
                        <Shield size={12} />
                        <span
                          className={`sensei-oracle-score ${
                            msg.oracleScore >= 80
                              ? "sensei-score-good"
                              : msg.oracleScore >= 60
                                ? "sensei-score-mid"
                                : "sensei-score-low"
                          }`}
                        >
                          Oracle: {Math.round(msg.oracleScore)}/100
                        </span>
                        {msg.oracleSummary && (
                          <span className="sensei-oracle-summary-text">
                            {msg.oracleSummary.slice(0, 80)}
                            {msg.oracleSummary.length > 80 ? "…" : ""}
                          </span>
                        )}
                      </div>
                    )}

                    {/* RAG Sources */}
                    {msg.sources && msg.sources.length > 0 && !msg.isStreaming && (
                      <div className="sensei-sources">
                        <span className="sensei-sources-label">
                          📎 Sources Tensai :
                        </span>
                        {msg.sources.map((src, i) => (
                          <span key={i} className="sensei-source-chip">
                            {src.file_path.split("/").pop()}
                            {src.name ? `:${src.name}` : ""}
                            <span className="sensei-source-sim">
                              {Math.round(src.similarity * 100)}%
                            </span>
                          </span>
                        ))}
                      </div>
                    )}
                  </>
                )}
              </div>

              {/* Timestamp + Duration */}
              <div className="sensei-msg-footer">
                {msg.durationMs && !msg.isStreaming && (
                  <span className="sensei-msg-duration">
                    <Clock size={10} />
                    {(msg.durationMs / 1000).toFixed(1)}s
                  </span>
                )}
                <span className="sensei-msg-time">
                  {msg.timestamp.toLocaleTimeString("fr-FR", {
                    hour: "2-digit",
                    minute: "2-digit",
                  })}
                </span>
              </div>
            </div>
          ))}

          {isStreaming && messages.length > 0 && messages[messages.length - 1].content === "" && (
            <div className="sensei-msg sensei-msg-assistant">
              <div className="sensei-msg-loading">
                <Loader2 size={16} className="sensei-spinner" />
                <span>Sensei réfléchit…</span>
              </div>
            </div>
          )}

          <div ref={messagesEndRef} />
        </div>

        {/* ── Input ───────────────────────────────────── */}
        <div className="sensei-input-bar">
          <input
            ref={inputRef}
            type="text"
            className="sensei-input"
            placeholder={`Poser une question sur ${filename}…`}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={handleKeyDown}
            disabled={isStreaming}
          />
          {isStreaming ? (
            <button
              className="sensei-stop"
              onClick={handleStop}
              title="Arrêter la génération"
            >
              <StopCircle size={16} />
            </button>
          ) : (
            <button
              className="sensei-send"
              onClick={() => handleSend()}
              disabled={!query.trim()}
              title="Envoyer"
            >
              <Send size={16} />
            </button>
          )}
        </div>
      </div>
    </div>,
    document.body,
  );
}

// ── Markdown des réponses (Phase D8) — constante de module (mémoïsation) ──
const SENSEI_MD_CLASSES: SafeMarkdownClassNames = {
  h2: "sensei-md-h2",
  h3: "sensei-md-h3",
  pre: "sensei-code-block",
  code: "sensei-inline-code",
};
