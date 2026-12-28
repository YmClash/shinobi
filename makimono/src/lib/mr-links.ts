// ═══════════════════════════════════════════════════════════════
// SHINOBI — Makimono MR Cross-Repo Link & Presentation Helpers (Phase P3)
// Résolution pure (sans dépendance DOM/React) des liens & libellés MR :
// - Distingue MR locale, cross-repo entrante (parent) et sortante (fork)
// - Jamais désactivée sur le seul booléen `cross_repo`
// - Anti-collision `#N` sur un fork (`target_owner/target_repo#N`)
// - Tolère `null` sur cible ou source (dépôt privé inaccessible / corbeille)
// ═══════════════════════════════════════════════════════════════

export interface MrLinkInput {
  number: number;
  repository_id?: string;
  source_repository_id?: string | null;
  cross_repo?: boolean;
  source_branch: string;
  target_branch: string;
  target_owner?: string | null;
  target_repo?: string | null;
  source_owner?: string | null;
  source_repo?: string | null;
}

export interface ResolvedMrPresentation {
  /** URL vers la MR cible, ou `null` si MR sortante dont le dépôt cible est indisponible. */
  href: string | null;
  /** `true` si la MR vit sur un autre dépôt que celui consulté (sortante depuis un fork). */
  isOutgoing: boolean;
  /** `true` si la MR est une MR cross-repo reçue sur le dépôt consulté (parent). */
  isIncomingCrossRepo: boolean;
  /** `true` si la MR est cross-repo (entrante ou sortante). */
  isCrossRepo: boolean;
  /** Numéro affiché (`#16` en local, `naruto/kunai-calc#16` en sortant). */
  numberLabel: string;
  /** Slug `owner/repo` du dépôt cible si visible (`null` sinon). */
  targetRepoSlug: string | null;
  /** Slug `owner/repo` du fork source si visible (`null` si intra-repo ou masqué). */
  sourceRepoSlug: string | null;
  /** Libellé branche source (`feat/x` ou `ymclash/kunai-calc:feat/x`). */
  sourceBranchLabel: string;
  /** Libellé branche cible (`main` ou `naruto/kunai-calc:main`). */
  targetBranchLabel: string;
  /** `true` si la cible d'une MR sortante est masquée (privée inaccessible / corbeille). */
  targetUnavailable: boolean;
  /** `true` si le fork source d'une MR entrante est masqué (privé inaccessible / corbeille). */
  sourceUnavailable: boolean;
}

function cleanSegment(value?: string | null): string | null {
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : null;
}

function formatSlug(owner: string | null, repo: string | null): string | null {
  if (!owner || !repo) return null;
  return `${owner}/${repo}`;
}

function sameRepoSlug(
  ownerA: string,
  repoA: string,
  ownerB: string,
  repoB: string,
): boolean {
  return (
    ownerA.toLowerCase() === ownerB.toLowerCase() &&
    repoA.toLowerCase() === repoB.toLowerCase()
  );
}

/**
 * Calcule l'URL de destination et les libellés d'affichage d'une MR
 * dans le contexte d'un dépôt consulté (`currentOwner`/`currentRepo`).
 */
export function resolveMrPresentation(
  mr: MrLinkInput,
  currentOwner: string,
  currentRepo: string,
  currentRepoId?: string,
): ResolvedMrPresentation {
  const targetOwner = cleanSegment(mr.target_owner);
  const targetRepo = cleanSegment(mr.target_repo);
  const sourceOwner = cleanSegment(mr.source_owner);
  const sourceRepo = cleanSegment(mr.source_repo);

  const targetRepoSlug = formatSlug(targetOwner, targetRepo);
  const sourceRepoSlug = formatSlug(sourceOwner, sourceRepo);
  const isCrossRepo = Boolean(mr.cross_repo || mr.source_repository_id);

  // Distinguer MR locale/entrante vs sortante sans jamais se baser sur `cross_repo` seul.
  let isOutgoing: boolean;
  if (currentRepoId && mr.repository_id) {
    isOutgoing = mr.repository_id !== currentRepoId;
  } else if (targetOwner && targetRepo) {
    isOutgoing = !sameRepoSlug(targetOwner, targetRepo, currentOwner, currentRepo);
  } else if (mr.target_owner === null || mr.target_repo === null) {
    // Le backend pré-remplit toujours le dépôt courant : un `null` explicite
    // sur `target_*` signifie une cible externe masquée ou supprimée.
    isOutgoing = true;
  } else {
    isOutgoing = false;
  }

  const isIncomingCrossRepo = isCrossRepo && !isOutgoing;

  let href: string | null;
  let targetUnavailable = false;
  if (isOutgoing) {
    if (targetOwner && targetRepo) {
      href = `/${encodeURIComponent(targetOwner)}/${encodeURIComponent(targetRepo)}/mrs/${mr.number}`;
    } else {
      href = null;
      targetUnavailable = true;
    }
  } else {
    const linkOwner = targetOwner ?? currentOwner;
    const linkRepo = targetRepo ?? currentRepo;
    href = `/${encodeURIComponent(linkOwner)}/${encodeURIComponent(linkRepo)}/mrs/${mr.number}`;
  }

  const sourceUnavailable =
    isIncomingCrossRepo && (mr.source_owner === null || mr.source_repo === null);

  const numberLabel =
    isOutgoing && targetRepoSlug ? `${targetRepoSlug}#${mr.number}` : `#${mr.number}`;

  const sourceBranchLabel =
    isIncomingCrossRepo && sourceRepoSlug
      ? `${sourceRepoSlug}:${mr.source_branch}`
      : mr.source_branch;

  const targetBranchLabel =
    isOutgoing && targetRepoSlug
      ? `${targetRepoSlug}:${mr.target_branch}`
      : mr.target_branch;

  return {
    href,
    isOutgoing,
    isIncomingCrossRepo,
    isCrossRepo,
    numberLabel,
    targetRepoSlug,
    sourceRepoSlug,
    sourceBranchLabel,
    targetBranchLabel,
    targetUnavailable,
    sourceUnavailable,
  };
}

