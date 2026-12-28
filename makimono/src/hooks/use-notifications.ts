"use client";

// ═══════════════════════════════════════════════════════════════
// SHINOBI — Makimono Notification Hooks (Phase 38 — Le Carillon) 🔔
// SWR cache hooks for in-app notifications with polling.
// ═══════════════════════════════════════════════════════════════

import { useCallback, useEffect, useRef, useState } from "react";
import {
  type Notification,
  type NotificationsResponse,
  fetchNotifications,
  fetchUnreadCount,
  markNotificationRead,
  markAllNotificationsRead,
} from "@/lib/notification-api";
import { CacheTTL } from "@/lib/cache";
import { useCachedResource } from "@/hooks/use-cached-resource";

// ── Unread Count Hook (polling 30s) ──────────────────────────

interface UseUnreadCount {
  count: number;
  loading: boolean;
  refetch: () => void;
}

/**
 * Polls the unread notification count every 30s.
 * Lightweight endpoint — no payload, just a counter.
 * Phase D3 : délègue à useCachedResource (pas de cache, erreurs silencieuses
 * — l'utilisateur peut ne pas être connecté).
 */
export function useUnreadCount(): UseUnreadCount {
  const { data, loading, refetch } = useCachedResource(
    "notifications:unread-count",
    () => fetchUnreadCount(),
    { ttlMs: CacheTTL.NONE, autoRefreshMs: 30_000 }, // Poll every 30s
  );
  return { count: data?.unread_count ?? 0, loading, refetch };
}

// ── Notification List Hook ──────────────────────────────────

interface UseNotifications {
  data: NotificationsResponse | null;
  loading: boolean;
  error: string | null;
  refetch: () => void;
}

/** Fetch the notification list (default: 20 latest, no auto-refresh). */
export function useNotifications(
  limit = 20,
  offset = 0
): UseNotifications {
  return useCachedResource(
    `notifications:list:${limit}:${offset}`,
    () => fetchNotifications(limit, offset),
    { ttlMs: CacheTTL.NONE },
  );
}
// ── Paginated Notifications Hook (Page /notifications) ──────

type NotifFilter = "all" | "unread";

interface UseNotificationsPage {
  notifications: Notification[];
  total: number;
  unreadCount: number;
  loading: boolean;
  loadingMore: boolean;
  error: string | null;
  hasMore: boolean;
  filter: NotifFilter;
  setFilter: (f: NotifFilter) => void;
  loadMore: () => void;
  refetch: () => void;
}

const PAGE_SIZE = 20;

/**
 * Paginated notification hook for the dedicated /notifications page.
 * Supports "all" / "unread" client-side filter and "load more" pagination.
 */
export function useNotificationsPage(): UseNotificationsPage {
  const [all, setAll] = useState<Notification[]>([]);
  const [total, setTotal] = useState(0);
  const [unreadCount, setUnreadCount] = useState(0);
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [offset, setOffset] = useState(0);
  const [hasMore, setHasMore] = useState(true);
  const [filter, setFilter] = useState<NotifFilter>("all");
  const mountedRef = useRef(true);

  // Initial fetch
  const fetchPage = useCallback(
    async (pageOffset: number, append: boolean) => {
      if (!append) setLoading(true);
      else setLoadingMore(true);
      setError(null);
      try {
        const result = await fetchNotifications(PAGE_SIZE, pageOffset);
        if (!mountedRef.current) return;
        if (append) {
          setAll((prev) => [...prev, ...result.notifications]);
        } else {
          setAll(result.notifications);
        }
        setTotal(result.total);
        setUnreadCount(result.unread_count);
        setHasMore(pageOffset + PAGE_SIZE < result.total);
      } catch (err) {
        if (mountedRef.current) {
          setError(err instanceof Error ? err.message : "Unknown error");
        }
      } finally {
        if (mountedRef.current) {
          setLoading(false);
          setLoadingMore(false);
        }
      }
    },
    []
  );

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  // Première page (montage + refetch) — setState uniquement dans les callbacks
  // asynchrones ; `cancelled` ignore une réponse arrivée après un refetch plus récent.
  const [reloadTick, setReloadTick] = useState(0);
  useEffect(() => {
    let cancelled = false;
    fetchNotifications(PAGE_SIZE, 0)
      .then((result) => {
        if (cancelled) return;
        setAll(result.notifications);
        setTotal(result.total);
        setUnreadCount(result.unread_count);
        setHasMore(PAGE_SIZE < result.total);
        setError(null);
      })
      .catch((err: unknown) => {
        if (!cancelled) setError(err instanceof Error ? err.message : "Unknown error");
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [reloadTick]);

  const loadMore = useCallback(() => {
    const nextOffset = offset + PAGE_SIZE;
    setOffset(nextOffset);
    fetchPage(nextOffset, true);
  }, [offset, fetchPage]);

  const refetch = useCallback(() => {
    setOffset(0);
    setLoading(true);
    setReloadTick((t) => t + 1);
  }, []);

  // Client-side unread filter (applied on already-fetched data)
  const filtered =
    filter === "unread" ? all.filter((n) => !n.read) : all;

  return {
    notifications: filtered,
    total,
    unreadCount,
    loading,
    loadingMore,
    error,
    hasMore: filter === "all" ? hasMore : false, // disable load-more when filtering
    filter,
    setFilter,
    loadMore,
    refetch,
  };
}

// ── Date Grouping Utility ───────────────────────────────────

/** Group notifications by relative date for GitHub-style display. */
export function groupByDate(
  notifications: Notification[]
): { label: string; items: Notification[] }[] {
  const now = new Date();
  const todayStr = now.toDateString();
  const yesterday = new Date(now);
  yesterday.setDate(yesterday.getDate() - 1);
  const yesterdayStr = yesterday.toDateString();

  const weekAgo = new Date(now);
  weekAgo.setDate(weekAgo.getDate() - 7);

  const groups: Record<string, Notification[]> = {};
  const order: string[] = [];

  for (const n of notifications) {
    const d = new Date(n.created_at);
    let label: string;
    if (d.toDateString() === todayStr) {
      label = "Aujourd'hui";
    } else if (d.toDateString() === yesterdayStr) {
      label = "Hier";
    } else if (d >= weekAgo) {
      label = "Cette semaine";
    } else {
      label = d.toLocaleDateString("fr-FR", {
        day: "numeric",
        month: "long",
        year: "numeric",
      });
    }
    if (!groups[label]) {
      groups[label] = [];
      order.push(label);
    }
    groups[label].push(n);
  }

  return order.map((label) => ({ label, items: groups[label] }));
}

// ── Mutation Helpers ────────────────────────────────────────

/** Mark a notification as read, then refetch. */
export async function handleMarkRead(
  id: string,
  refetchList?: () => void,
  refetchCount?: () => void
) {
  await markNotificationRead(id);
  refetchList?.();
  refetchCount?.();
}

/** Mark all as read, then refetch. */
export async function handleMarkAllRead(
  refetchList?: () => void,
  refetchCount?: () => void
) {
  await markAllNotificationsRead();
  refetchList?.();
  refetchCount?.();
}
