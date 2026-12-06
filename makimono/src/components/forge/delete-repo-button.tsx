"use client";

import React, { useState, useSyncExternalStore } from "react";
import DeleteRepoModal from "./delete-repo-modal";
import { getToken } from "@/lib/auth";

interface DeleteRepoButtonProps {
  owner: string;
  repo: string;
  displayName: string;
  ownerId: string;
}

/** Le JWT stocké (localStorage) appartient-il à l'owner ? */
function tokenBelongsTo(ownerId: string): boolean {
  try {
    const token = getToken();
    if (!token) return false;

    const parts = token.split(".");
    if (parts.length !== 3) return false;
    const payload = JSON.parse(atob(parts[1]));
    const actorId = payload.sub || payload.actor_id;
    return actorId === ownerId;
  } catch {
    // Invalid token — ignore
    return false;
  }
}

const noopSubscribe = () => () => {};

/**
 * Bouton "Supprimer" visible uniquement si l'utilisateur connecté
 * est le propriétaire du dépôt. Affiche la modale de confirmation.
 */
export default function DeleteRepoButton({
  owner,
  repo,
  displayName,
  ownerId,
}: DeleteRepoButtonProps) {
  const [showModal, setShowModal] = useState(false);

  // Check if the logged-in user is the owner — Phase D3 : lecture client
  // (false au rendu serveur et à l'hydratation), sans setState en effet.
  const isOwner = useSyncExternalStore(noopSubscribe, () => tokenBelongsTo(ownerId), () => false);

  if (!isOwner) return null;

  return (
    <>
      <button
        className="ex-btn ex-btn-danger"
        onClick={() => setShowModal(true)}
        title="Supprimer ce dépôt"
      >
        <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2">
          <path d="M3 6h18M8 6V4a2 2 0 012-2h4a2 2 0 012 2v2m3 0v14a2 2 0 01-2 2H7a2 2 0 01-2-2V6h14z" />
        </svg>
        <span>Supprimer</span>
      </button>

      {/* Montée uniquement à l'ouverture → état neuf à chaque fois (Phase D3). */}
      {showModal && (
        <DeleteRepoModal
          isOpen
          onClose={() => setShowModal(false)}
          owner={owner}
          repo={repo}
          displayName={displayName}
        />
      )}
    </>
  );
}
