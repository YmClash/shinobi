"use client";

import React, { useState } from "react";
import DeleteRepoModal from "./delete-repo-modal";
import { useAuth } from "@/hooks/use-auth";

interface DeleteRepoButtonProps {
  owner: string;
  repo: string;
  displayName: string;
  ownerId: string;
}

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
  const { user } = useAuth();

  if (!user || user.id !== ownerId) return null;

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
