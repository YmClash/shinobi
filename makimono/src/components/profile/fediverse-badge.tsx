"use client";

// ═══════════════════════════════════════════════════════════════
// FediverseBadge — Session 8 Ch3 (Garde-fou #1 anti-Cloudflare) 🌐
//
// Reçoit UNIQUEMENT `handle` et `domain` séparés (jamais la chaîne
// `@handle@domain` dans les props ni dans les attributs HTML SSR).
// Le séparateur `@` devant le domaine est peint via CSS `::before`
// (`.fedi-domain::before { content: "@"; }`), rendant toute réécriture
// Cloudflare Email Address Obfuscation impossible (zéro mismatch React 19).
// ═══════════════════════════════════════════════════════════════

import { useState } from "react";
import { formatFediverseAddress } from "@/lib/fediverse-address";

interface FediverseBadgeProps {
  handle: string;
  domain: string | null;
}

export function FediverseBadge({ handle, domain }: FediverseBadgeProps) {
  const [copied, setCopied] = useState(false);

  const handleCopy = async () => {
    const full = formatFediverseAddress(handle, domain);
    try {
      await navigator.clipboard.writeText(full);
      setCopied(true);
      setTimeout(() => setCopied(false), 1800);
    } catch {
      // Clipboard indisponible (HTTP non sécurisé / permission refusée)
    }
  };

  return (
    <span className="inline-flex items-center gap-1.5 font-mono text-primary/80 bg-primary/5 px-2 py-0.5 rounded-md">
      <span aria-hidden="true">🌐</span>
      <span className="fedi-addr">
        <span>@{handle}</span>
        {domain && <span className="fedi-domain">{domain}</span>}
      </span>
      <button
        type="button"
        onClick={() => void handleCopy()}
        title={copied ? "Copié !" : "Copier l'adresse Fediverse"}
        aria-label={copied ? "Adresse Fediverse copiée" : "Copier l'adresse Fediverse"}
        className="opacity-65 hover:opacity-100 transition-opacity cursor-pointer"
      >
        {copied ? "✓" : "📋"}
      </button>
    </span>
  );
}

