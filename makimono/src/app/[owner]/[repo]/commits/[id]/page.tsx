"use client";

import { useParams, useRouter } from "next/navigation";
import { useEffect, useState, useCallback, useRef } from "react";
import {
  buildRepoPrefix,
  listCheckpoints,
  type Checkpoint,
} from "@/lib/api";
import { useOperation, useCommitDiff } from "@/hooks/use-api";
import { CommitStatusBadge } from "@/components/infrastructure/commit-status-badge";
import { UnifiedDiffViewer } from "@/components/operations/unified-diff-viewer";
import {
  type Manifest,
  type ManifestFile,
  FileRenderer,
  fileIcon,
  formatSize as viewerFormatSize,
  isImageFile,
} from "@/components/viewers/artifact-viewers";

// ── Page de Détail d'un Commit — Diff + AI Context ────────────────
// Route: /[owner]/[repo]/commits/[id]

type TabKey = "diff" | "ai-context";

export default function CommitDetailPage() {
  const params = useParams<{ owner: string; repo: string; id: string }>();
  const router = useRouter();
  const { owner, repo, id } = params;
  const prefix = buildRepoPrefix(owner, repo);

  const operation = useOperation(prefix, id);
  const diff = useCommitDiff(prefix, id);

  const op = operation.data;
  const diffData = diff.data;

  // ── AI Context ──────────────────────────────────────────────
  const [activeTab, setActiveTab] = useState<TabKey>("diff");
  const [checkpoint, setCheckpoint] = useState<Checkpoint | null>(null);
  const [hasAiContext, setHasAiContext] = useState(false);

  // ── Split-View Explorer State (Phase 28F) ───────────────────
  const [manifest, setManifest] = useState<Manifest | null>(null);
  // Phase D3 — cid du manifeste chargé (succès ou échec) : `manifestLoading` dérivé.
  const [manifestFor, setManifestFor] = useState<string | null>(null);
  const manifestLoading = checkpoint !== null && manifestFor !== checkpoint.ipfs_cid;
  const [selectedArtifact, setSelectedArtifact] = useState<ManifestFile | null>(null);
  const [artifactLoading, setArtifactLoading] = useState(false);

  // Cache mémoire — évite les refetch réseau (suggestion Lab).
  // Phase D3 : le ref sert à dédoublonner (lu hors rendu) ; l'état `contents` sert au rendu.
  const contentCache = useRef<Record<string, string>>({});
  const [contents, setContents] = useState<Record<string, string>>({});

  // ── Open artifact with cache (déclaré avant les effets qui l'utilisent) ──
  const openArtifact = useCallback((file: ManifestFile) => {
    setSelectedArtifact(file);

    if (isImageFile(file.path)) {
      setArtifactLoading(false);
      return;
    }

    // Check cache first
    if (contentCache.current[file.cid] !== undefined) {
      setArtifactLoading(false);
      return;
    }

    setArtifactLoading(true);
    const store = (text: string) => {
      contentCache.current[file.cid] = text;
      setContents((prev) => ({ ...prev, [file.cid]: text }));
      setArtifactLoading(false);
    };
    fetch(`/api/ipfs/${file.cid}`)
      .then((r) => r.text())
      .then(store)
      .catch(() => store("Failed to load file from IPFS."));
  }, []);

  useEffect(() => {
    if (!op) return;
    const match = op.description.match(/AI-Checkpoint:\s*([a-f0-9-]+)/i);
    if (!match) return;
    const checkpointId = match[1];

    listCheckpoints(prefix)
      .then((data) => {
        const found = data.checkpoints.find((cp) => cp.id === checkpointId);
        if (found) {
          setCheckpoint(found);
          setHasAiContext(true);
        }
      })
      .catch(() => {});
  }, [op, prefix]);

  // ── Fetch manifest when checkpoint is available ──────────────
  useEffect(() => {
    if (!checkpoint) return;
    const cid = checkpoint.ipfs_cid;
    let cancelled = false;
    fetch(`/api/ipfs/${cid}`)
      .then((r) => {
        if (!r.ok) throw new Error(`IPFS ${r.status}`);
        return r.json();
      })
      .then((data: Manifest) => {
        if (cancelled) return;
        setManifest(data);
        setManifestFor(cid);

        // Auto-select: prefer chat files, fallback to first
        if (data.files.length > 0) {
          const chatFile = data.files.find((f) => {
            const ext = f.path.split(".").pop()?.toLowerCase() || "";
            return ext === "jsonl" || ext === "txt";
          });
          const autoFile = chatFile || data.files[0];
          openArtifact(autoFile);
        }
      })
      .catch(() => {
        if (!cancelled) setManifestFor(cid);
      });
    return () => {
      cancelled = true;
    };
  }, [checkpoint, openArtifact]);

  function shortHash(hash: string): string {
    return hash.substring(0, 7);
  }

  function formatDate(dateStr: string): string {
    const d = new Date(dateStr);
    return d.toLocaleDateString("en-US", {
      weekday: "long",
      month: "long",
      day: "numeric",
      year: "numeric",
    }) + " at " + d.toLocaleTimeString("en-US", {
      hour: "2-digit",
      minute: "2-digit",
    });
  }

  function formatSize(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  }

  return (
    <div className="commit-detail-page">
      {/* Header */}
      <div className="commit-detail-header">
        <button
          className="commits-back-btn"
          onClick={() => router.push(`/${owner}/${repo}/commits`)}
        >
          <svg width="16" height="16" viewBox="0 0 16 16" fill="currentColor">
            <path d="M7.78 12.53a.75.75 0 01-1.06 0L2.47 8.28a.75.75 0 010-1.06l4.25-4.25a.75.75 0 011.06 1.06L4.81 7h7.44a.75.75 0 010 1.5H4.81l2.97 2.97a.75.75 0 010 1.06z" />
          </svg>
          Back to commits
        </button>
      </div>

      {/* Loading */}
      {(operation.loading || diff.loading) && (
        <div className="commits-loading">
          <div className="commits-spinner" />
          <span>Loading commit details...</span>
        </div>
      )}

      {/* Error */}
      {(operation.error || diff.error) && (
        <div className="commits-error">
          {operation.error || diff.error}
        </div>
      )}

      {/* Commit Info */}
      {op && (
        <div className="commit-detail-info">
          <div className="commit-detail-message">
            {op.description || "No commit message"}
            {hasAiContext && checkpoint && (
              <span className="commit-ai-badge" title={`AI Context: ${checkpoint.agent}`}>
                <span className="commit-ai-badge-icon">🧠</span>
                <span className="commit-ai-badge-label">{checkpoint.agent}</span>
              </span>
            )}
          </div>
          <div className="commit-detail-meta">
            <div className="commit-detail-meta-left">
              <div className="commit-avatar">
                <svg width="20" height="20" viewBox="0 0 16 16" fill="currentColor">
                  <path fillRule="evenodd" d="M10.5 5a2.5 2.5 0 11-5 0 2.5 2.5 0 015 0zm.061 3.073a4 4 0 10-5.123 0 6.004 6.004 0 00-3.431 5.142.75.75 0 001.498.07 4.5 4.5 0 018.99 0 .75.75 0 101.498-.07 6.005 6.005 0 00-3.432-5.142z" />
                </svg>
              </div>
              <span className="commit-author">{op.author_id.substring(0, 8)}</span>
              <span className="commit-meta-sep">committed on</span>
              <span className="commit-date">{formatDate(op.created_at)}</span>
            </div>
            <div className="commit-detail-meta-right">
              {/* Phase 39 / D9 : badge CI/CD combiné avec label et détail par contexte */}
              <CommitStatusBadge
                owner={owner}
                repo={repo}
                commitId={op.content_id}
                showLabel
                size="md"
              />
              <div className="commit-sha-group">
                <span className="commit-sha-label">commit</span>
                <code className="commit-sha-full">{op.content_id}</code>
                <button
                  className="commit-copy-btn"
                  title="Copy full SHA"
                  onClick={() => navigator.clipboard.writeText(op.content_id)}
                >
                  <svg width="14" height="14" viewBox="0 0 16 16" fill="currentColor">
                    <path fillRule="evenodd" d="M0 6.75C0 5.784.784 5 1.75 5h1.5a.75.75 0 010 1.5h-1.5a.25.25 0 00-.25.25v7.5c0 .138.112.25.25.25h7.5a.25.25 0 00.25-.25v-1.5a.75.75 0 011.5 0v1.5A1.75 1.75 0 019.25 16h-7.5A1.75 1.75 0 010 14.25v-7.5z" />
                    <path fillRule="evenodd" d="M5 1.75C5 .784 5.784 0 6.75 0h7.5C15.216 0 16 .784 16 1.75v7.5A1.75 1.75 0 0114.25 11h-7.5A1.75 1.75 0 015 9.25v-7.5zm1.75-.25a.25.25 0 00-.25.25v7.5c0 .138.112.25.25.25h7.5a.25.25 0 00.25-.25v-7.5a.25.25 0 00-.25-.25h-7.5z" />
                  </svg>
                </button>
              </div>
              {op.parent_ids.length > 0 && (
                <div className="commit-parent-sha">
                  <span className="commit-sha-label">parent</span>
                  <code className="commit-sha">{shortHash(op.parent_ids[0])}</code>
                </div>
              )}
            </div>
          </div>
        </div>
      )}

      {/* Tab Bar — Diff / AI Context */}
      {op && (
        <div className="commit-detail-tabs">
          <button
            className={`commit-detail-tab ${activeTab === "diff" ? "commit-detail-tab-active" : ""}`}
            onClick={() => setActiveTab("diff")}
          >
            <span className="commit-detail-tab-icon">📝</span>
            Diff
            {diffData && (
              <span style={{ opacity: 0.6, fontSize: "0.65rem" }}>
                {diffData.stats.files_changed} file{diffData.stats.files_changed !== 1 ? "s" : ""}
              </span>
            )}
          </button>
          <button
            className={`commit-detail-tab ${activeTab === "ai-context" ? "commit-detail-tab-active" : ""}`}
            onClick={() => setActiveTab("ai-context")}
          >
            <span className="commit-detail-tab-icon">🧠</span>
            AI Context
            {hasAiContext && (
              <span style={{
                width: 6, height: 6, borderRadius: "50%",
                background: "var(--cp-agent-antigravity)", display: "inline-block",
                marginLeft: "0.25rem"
              }} />
            )}
          </button>
        </div>
      )}

      {/* Tab Content: Diff */}
      {activeTab === "diff" && diffData && (
        <UnifiedDiffViewer
          files={diffData.files}
          stats={diffData.stats}
          aiContext={checkpoint ? { agent: checkpoint.agent } : null}
        />
      )}

      {/* Tab Content: AI Context — Split View Explorer (Phase 28F) */}
      {activeTab === "ai-context" && (
        <div className="ai-context-panel">
          {checkpoint ? (
            <>
              {/* Metadata Grid */}
              <div className="ai-context-meta">
                <div className="ai-context-meta-item">
                  <span className="ai-context-meta-label">Agent</span>
                  <span className="ai-context-meta-value">
                    {checkpoint.agent === "antigravity" ? "🤖" : "🐙"} {checkpoint.agent}
                  </span>
                </div>
                <div className="ai-context-meta-item">
                  <span className="ai-context-meta-label">Session ID</span>
                  <code className="ai-context-meta-value ai-context-meta-mono">
                    {checkpoint.session_id}
                  </code>
                </div>
                <div className="ai-context-meta-item">
                  <span className="ai-context-meta-label">Checkpoint ID</span>
                  <code className="ai-context-meta-value ai-context-meta-mono">
                    {checkpoint.id}
                  </code>
                </div>
                <div className="ai-context-meta-item">
                  <span className="ai-context-meta-label">Captured</span>
                  <span className="ai-context-meta-value">
                    {new Date(checkpoint.created_at).toLocaleString()}
                  </span>
                </div>
                <div className="ai-context-meta-item">
                  <span className="ai-context-meta-label">IPFS CID</span>
                  <code className="ai-context-meta-value ai-context-meta-mono">
                    {checkpoint.ipfs_cid}
                  </code>
                </div>
                <div className="ai-context-meta-item">
                  <span className="ai-context-meta-label">Total Size</span>
                  <span className="ai-context-meta-value">
                    {formatSize(checkpoint.total_size)} · {checkpoint.artifact_count} artifact{checkpoint.artifact_count !== 1 ? "s" : ""}
                  </span>
                </div>
                {checkpoint.message && (
                  <div className="ai-context-meta-item" style={{ gridColumn: "1 / -1" }}>
                    <span className="ai-context-meta-label">Message</span>
                    <span className="ai-context-meta-value">{checkpoint.message}</span>
                  </div>
                )}
              </div>

              {/* ── Split View Artifact Explorer ──────────────── */}
              {manifestLoading ? (
                <div className="ai-explorer-loading">
                  <div className="ai-explorer-spinner" />
                  <span>Loading artifacts...</span>
                </div>
              ) : manifest ? (
                <div className="ai-explorer">
                  {/* Sidebar — File list */}
                  <aside className="ai-explorer-sidebar">
                    <div className="ai-explorer-sidebar-header">
                      <span>Files</span>
                      <span className="ai-explorer-sidebar-count">{manifest.files.length}</span>
                    </div>
                    {manifest.files.map((f) => (
                      <button
                        key={f.cid}
                        className={`ai-explorer-file-btn ${selectedArtifact?.cid === f.cid ? "active" : ""}`}
                        onClick={() => openArtifact(f)}
                      >
                        <span className="ai-explorer-file-icon">{fileIcon(f.path)}</span>
                        <div className="ai-explorer-file-info">
                          <span className="ai-explorer-file-name">{f.path}</span>
                          <span className="ai-explorer-file-size">{viewerFormatSize(f.size)}</span>
                        </div>
                      </button>
                    ))}
                    {/* Full page link */}
                    <div style={{ padding: "0.5rem 0.85rem", borderTop: "1px solid var(--border)" }}>
                      <a
                        className="ai-explorer-fullpage-link"
                        href={`/ipfs/view/${checkpoint.ipfs_cid}`}
                        target="_blank"
                        rel="noopener noreferrer"
                      >
                        ↗ Open full viewer
                      </a>
                    </div>
                  </aside>

                  {/* Content area */}
                  <main className="ai-explorer-content">
                    {!selectedArtifact ? (
                      <div className="ai-explorer-placeholder">
                        <span className="ai-explorer-placeholder-icon">👈</span>
                        <p>Select a file to view its contents</p>
                      </div>
                    ) : artifactLoading ? (
                      <div className="ai-explorer-loading">
                        <div className="ai-explorer-spinner" />
                        <p>Loading {selectedArtifact.path}...</p>
                      </div>
                    ) : (
                      <FileRenderer
                        file={selectedArtifact}
                        content={contents[selectedArtifact.cid] || ""}
                      />
                    )}
                  </main>
                </div>
              ) : (
                <div className="ai-explorer-loading">
                  <span>⚠️ Failed to load artifact manifest</span>
                </div>
              )}
            </>
          ) : (
            <div className="ai-context-empty">
              <div className="ai-context-empty-icon">🥷</div>
              <p className="ai-context-empty-text">
                No AI context associated with this commit.<br />
                Use <code>anbu checkpoint --latest</code> to capture context.
              </p>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
