"use client";

// ═══════════════════════════════════════════════════════════════
// Audit Settings — Session 8 Ch3 (Journal d'audit par dépôt) 📒
// /[owner]/[repo]/settings/audit
// ═══════════════════════════════════════════════════════════════

import { useParams } from "next/navigation";
import { AuditLogCard } from "@/components/settings/audit-log-card";

export default function AuditSettingsPage() {
  const params = useParams<{ owner: string; repo: string }>();

  return (
    <div className="st-page">
      <div className="st-page-header">
        <h1 className="st-page-title">📒 Audit Log</h1>
      </div>
      <AuditLogCard owner={params.owner} repo={params.repo} />
    </div>
  );
}

