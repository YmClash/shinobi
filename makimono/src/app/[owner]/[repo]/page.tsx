// ═══════════════════════════════════════════════════════════════
// /[owner]/[repo] — Redirection vers l'explorateur
// Redirige vers /[owner]/[repo]/tree/{default_branch}
// ═══════════════════════════════════════════════════════════════

import { redirect } from "next/navigation";
import { cookies } from "next/headers";
import { getRepository, SHINOBI_JWT_KEY } from "@/lib/api";
import { buildTreeUrl } from "@/lib/explorer-api";
import type { Metadata } from "next";

interface PageProps {
  params: Promise<{ owner: string; repo: string }>;
}

export async function generateMetadata({
  params,
}: PageProps): Promise<Metadata> {
  const { owner, repo } = await params;
  return {
    title: `${owner}/${repo} — SHINOBI`,
  };
}

export default async function RepoHomePage({ params }: PageProps) {
  const { owner, repo } = await params;
  const token = (await cookies()).get(SHINOBI_JWT_KEY)?.value ?? null;

  // Récupérer la branche par défaut depuis l'API
  let defaultBranch = "main";
  try {
    const repoMeta = await getRepository(owner, repo, token);
    defaultBranch = repoMeta.default_branch || "main";
  } catch {
    // Pas de méta → on tente "main" directement
  }

  redirect(buildTreeUrl(owner, repo, defaultBranch));
}
