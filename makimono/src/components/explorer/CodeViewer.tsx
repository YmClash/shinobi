"use client";

// ═══════════════════════════════════════════════════════════════
// CodeViewer — Vue fichier style GitHub × SHINOBI
// Header : nom + langage + taille + boutons Copy/Raw/Tensai
// Corps  : numéros de ligne + Shiki (lazy) ou fallback plain
// Phase D8-fix : fichiers Markdown (README.md…) affichés en APERÇU par défaut
//   via <SafeMarkdown /> (aucun HTML brut), bascule « Code » pour la source.
// Phase D8 (Q1/Q2) : formules KaTeX dans l'aperçu ; images chargées seulement
//   sur opt-in `allowMarkdownImages` (fichiers du dépôt, ExplorerFileClient).
// Phase P5 : réécriture anti-traversal des images relatives Markdown vers la
//   route sécurisée `raw`, aperçu direct des images raster via `<img>`, et
//   bascule Aperçu/Code sécurisée pour `.svg` (jamais d'injection SVG inline).
// ═══════════════════════════════════════════════════════════════

import React, { useEffect, useMemo, useState } from "react";
import {
  Copy,
  Check,
  Binary,
  FileCode,
  Sparkles,
  Code,
  Eye,
  Download,
  ImageOff,
} from "lucide-react";
import { decodeBase64 } from "@/lib/explorer-api";
import {
  buildRepoRawUrl,
  isRasterImagePath,
  isSvgPath,
  resolveRepoRawImageUrl,
} from "@/lib/repo-raw-url";
import { SafeMarkdown } from "@/components/ui/safe-markdown";
import "katex/dist/katex.min.css";

/** Fichier Markdown (aperçu rendu disponible). */
function isMarkdownFile(path: string, language: string | null): boolean {
  return language === "markdown" || /\.(md|markdown|mdx)$/i.test(path);
}

interface CodeViewerProps {
  path: string;
  contentB64: string;
  language: string | null;
  isText: boolean;
  size: number;
  /** Callback pour ouvrir le panneau Tensai (Phase 14). */
  onTensaiClick?: () => void;
  /**
   * Phase D8 (Q2) : charger les images de l'aperçu Markdown (`lazy` +
   * `no-referrer`). Défaut : non. À n'activer que pour du contenu d'auteur
   * humain (fichiers du dépôt), jamais pour du contenu généré par un LLM.
   */
  allowMarkdownImages?: boolean;
  /**
   * Phase P5 : contexte du dépôt (owner/repo/revision) pour résoudre les
   * images relatives Markdown et l'aperçu fichier via la route `raw`.
   * Fourni uniquement par `ExplorerFileClient`, jamais sur contenus LLM.
   */
  repoContext?: {
    owner: string;
    repo: string;
    revision: string;
  };
}

export default function CodeViewer({
  path,
  contentB64,
  language,
  isText,
  size,
  onTensaiClick,
  allowMarkdownImages = false,
  repoContext,
}: CodeViewerProps) {
  const [highlightedHtml, setHighlightedHtml] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [rawMode, setRawMode] = useState(false);
  const [showSource, setShowSource] = useState(false);
  // Phase P5 : `.svg` affiché en source par défaut (jamais d'injection SVG inline)
  const [showSvgPreview, setShowSvgPreview] = useState(false);
  // Mémorise l'URL qui a échoué → reset automatique si le fichier/révision change
  const [failedImageUrl, setFailedImageUrl] = useState<string | null>(null);

  const isMarkdown = isMarkdownFile(path, language);
  const isRasterImage = !isText && isRasterImagePath(path);
  const isSvgImage = isText && isSvgPath(path);
  const repoOwner = repoContext?.owner;
  const repoName = repoContext?.repo;
  const repoRevision = repoContext?.revision;

  const rawFileUrl = useMemo(() => {
    if (!repoOwner || !repoName || !repoRevision) return "";
    return buildRepoRawUrl(repoOwner, repoName, repoRevision, path);
  }, [repoOwner, repoName, repoRevision, path]);

  const resolveMarkdownImageUrl = useMemo(() => {
    if (!allowMarkdownImages || !repoOwner || !repoName || !repoRevision) {
      return undefined;
    }
    const ctx = {
      owner: repoOwner,
      repo: repoName,
      revision: repoRevision,
      currentFilePath: path,
    };
    return (src: string) => resolveRepoRawImageUrl(src, ctx);
  }, [allowMarkdownImages, repoOwner, repoName, repoRevision, path]);

  const previewing = isMarkdown && !showSource;
  const previewingSvg = isSvgImage && showSvgPreview && Boolean(rawFileUrl);
  const imageLoadError = Boolean(rawFileUrl) && failedImageUrl === rawFileUrl;

  const content = isText ? decodeBase64(contentB64) : null;
  const filename = path.split("/").pop() ?? path;
  const lines = content?.split("\n") ?? [];

  // ── Shiki lazy-load (dual-theme via CSS variables) ────────────
  useEffect(() => {
    if (!content || !isText || rawMode || previewing || previewingSvg) return;
    let cancelled = false;
    (async () => {
      try {
        const { highlightCode } = await import("@/lib/shiki");
        const html = await highlightCode(content, language ?? "text");
        if (!cancelled) setHighlightedHtml(html);
      } catch {
        if (!cancelled) setHighlightedHtml(null);
      }
    })();
    return () => { cancelled = true; };
  }, [content, language, isText, rawMode, previewing, previewingSvg]);

  // ── Helpers ──────────────────────────────────────────────────
  const formatSize = (b: number) => {
    if (b < 1024) return `${b} B`;
    if (b < 1048576) return `${(b / 1024).toFixed(1)} KB`;
    return `${(b / 1048576).toFixed(1)} MB`;
  };

  const handleCopy = async () => {
    if (!content) return;
    await navigator.clipboard.writeText(content);
    setCopied(true);
    setTimeout(() => setCopied(false), 2000);
  };

  // ── Binaire (dont aperçu images raster via route `raw`) ──────
  if (!isText) {
    return (
      <div className="cv-root">
        <div className="cv-header">
          <div className="cv-header-left">
            <FileCode size={16} className="cv-filename-icon" />
            <span className="cv-filename">{filename}</span>
            <span className="cv-separator">|</span>
            <span className="cv-meta">{formatSize(size)}</span>
          </div>
          {rawFileUrl && (
            <div className="cv-actions">
              <a
                href={rawFileUrl}
                target="_blank"
                rel="noopener noreferrer"
                className="cv-btn cv-btn-link"
                title="Ouvrir ou télécharger le fichier brut"
              >
                <Download size={14} />
                <span>Ouvrir / Télécharger</span>
              </a>
            </div>
          )}
        </div>
        {isRasterImage && rawFileUrl ? (
          imageLoadError ? (
            <div className="cv-binary">
              <ImageOff size={48} className="cv-binary-icon" />
              <p className="cv-binary-label">Impossible de charger l&apos;aperçu de l&apos;image</p>
              <p className="cv-binary-hint">
                Fichier supérieur à 10 Mo, format non pris en charge ou accès refusé.
              </p>
            </div>
          ) : (
            <div className="cv-image-stage">
              {/* eslint-disable-next-line @next/next/no-img-element -- Phase P5 : image du dépôt servie via route raw sécurisée */}
              <img
                src={rawFileUrl}
                alt={filename}
                className="cv-image-preview"
                loading="lazy"
                referrerPolicy="no-referrer"
                onError={() => setFailedImageUrl(rawFileUrl)}
              />
            </div>
          )
        ) : (
          <div className="cv-binary">
            <Binary size={52} className="cv-binary-icon" />
            <p className="cv-binary-label">Fichier binaire — {formatSize(size)}</p>
            <p className="cv-binary-hint">Contenu non-texte, affichage impossible</p>
          </div>
        )}
      </div>
    );
  }

  return (
    <div className="cv-root">
      {/* ── Header ─────────────────────────────────── */}
      <div className="cv-header">
        <div className="cv-header-left">
          <FileCode size={16} className="cv-filename-icon" />
          <span className="cv-filename">{filename}</span>
          <span className="cv-separator">|</span>
          {language && <span className="cv-lang-badge">{language}</span>}
          <span className="cv-meta">
            {lines.length} lignes · {formatSize(size)}
          </span>
        </div>
        <div className="cv-actions">
          {/* Copier */}
          <button
            className="cv-btn-icon"
            onClick={handleCopy}
            title="Copier le contenu"
          >
            {copied ? <Check size={15} /> : <Copy size={15} />}
          </button>

          {/* Aperçu / Code (Markdown uniquement) */}
          {isMarkdown && (
            <button
              className={`cv-btn ${previewing ? "cv-btn-active" : ""}`}
              onClick={() => setShowSource((s) => !s)}
              title={previewing ? "Afficher la source" : "Afficher l'aperçu"}
            >
              {previewing ? <Code size={14} /> : <Eye size={14} />}
              <span>{previewing ? "Code" : "Aperçu"}</span>
            </button>
          )}

          {/* Aperçu / Code (SVG : rendu isolé via <img>, jamais SVG inline) */}
          {isSvgImage && rawFileUrl && (
            <>
              <button
                className={`cv-btn ${previewingSvg ? "cv-btn-active" : ""}`}
                onClick={() => setShowSvgPreview((s) => !s)}
                title={previewingSvg ? "Afficher la source SVG" : "Afficher l'aperçu SVG sécurisé"}
              >
                {previewingSvg ? <Code size={14} /> : <Eye size={14} />}
                <span>{previewingSvg ? "Code" : "Aperçu"}</span>
              </button>
              <a
                href={rawFileUrl}
                target="_blank"
                rel="noopener noreferrer"
                className="cv-btn cv-btn-link"
                title="Ouvrir ou télécharger le fichier SVG"
              >
                <Download size={14} />
                <span>Ouvrir / Télécharger</span>
              </a>
            </>
          )}

          {/* Raw / Highlighted toggle */}
          {!previewing && !previewingSvg && (
            <button
              className={`cv-btn cv-btn-raw ${rawMode ? "cv-btn-active" : ""}`}
              onClick={() => setRawMode((r) => !r)}
              title="Affichage brut"
            >
              <Code size={14} />
              <span>Raw</span>
            </button>
          )}

          {/* Tensai IA */}
          <button
            className="cv-btn cv-btn-tensai"
            title="Analyser avec Tensai"
            onClick={onTensaiClick}
          >
            <Sparkles size={14} />
            <span>Demander à Sensai</span>
          </button>
        </div>
      </div>

      {/* ── Corps du code ──────────────────────────── */}
      <div className="cv-body">
        {previewing ? (
          // Aperçu Markdown sécurisé (formules KaTeX). Images : chargées seulement si
          // `allowMarkdownImages` (fichiers du dépôt) ; chemins relatifs réécrits vers
          // la route sécurisée `raw` via `resolveMarkdownImageUrl` (Phase P5).
          <SafeMarkdown
            text={content ?? ""}
            className="cv-markdown"
            allowImages={allowMarkdownImages}
            resolveImageUrl={resolveMarkdownImageUrl}
            math
          />
        ) : previewingSvg ? (
          imageLoadError ? (
            <div className="cv-binary">
              <ImageOff size={48} className="cv-binary-icon" />
              <p className="cv-binary-label">Impossible de charger l&apos;aperçu SVG</p>
              <p className="cv-binary-hint">
                Vérifiez la validité du fichier SVG ou téléchargez-le pour l&apos;inspecter.
              </p>
            </div>
          ) : (
            <div className="cv-image-stage">
              {/* eslint-disable-next-line @next/next/no-img-element -- Phase P5 : rendu SVG isolé dans <img> (CSP sandbox, zéro script exécuté) */}
              <img
                src={rawFileUrl}
                alt={filename}
                className="cv-image-preview"
                loading="lazy"
                referrerPolicy="no-referrer"
                onError={() => setFailedImageUrl(rawFileUrl)}
              />
            </div>
          )
        ) : !rawMode && highlightedHtml ? (
          // Shiki rendu
          <div
            className="cv-shiki"
            // eslint-disable-next-line react/no-danger -- Phase D8 : HTML généré par Shiki `codeToHtml` (code échappé, aucun transformer), jamais issu de Markdown ni d'un LLM
            dangerouslySetInnerHTML={{ __html: highlightedHtml }}
          />
        ) : (
          // Fallback plain (ou raw forcé)
          <div className="cv-plain">
            {/* Numéros de ligne */}
            <div className="cv-gutter" aria-hidden="true">
              {lines.map((_, i) => (
                <span key={i} className="cv-ln">
                  {i + 1}
                </span>
              ))}
            </div>
            {/* Code */}
            <pre className="cv-pre">
              <code>{content}</code>
            </pre>
          </div>
        )}
      </div>
    </div>
  );
}
