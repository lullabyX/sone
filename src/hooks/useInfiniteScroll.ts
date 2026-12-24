import { useRef, useEffect, useCallback, useState } from "react";

interface UseInfiniteScrollOptions<T> {
  fetchPage: (
    offset: number,
    limit: number,
    /** From the page before; `null` for the first. */
    cursor: string | null,
  ) => Promise<{
    items: T[];
    totalNumberOfItems: number;
    cursor?: string | null;
  }>;
  pageSize?: number;
  enabled?: boolean;
  resetKey?: string;
}

interface UseInfiniteScrollResult<T> {
  items: T[];
  isInitialLoading: boolean;
  isLoadingMore: boolean;
  hasMore: boolean;
  sentinelRef: React.RefObject<HTMLDivElement | null>;
  reset: () => void;
}

export function useInfiniteScroll<T>({
  fetchPage,
  pageSize = 20,
  enabled = true,
  resetKey,
}: UseInfiniteScrollOptions<T>): UseInfiniteScrollResult<T> {
  const [items, setItems] = useState<T[]>([]);
  const [hasMore, setHasMore] = useState(true);
  const [isInitialLoading, setIsInitialLoading] = useState(false);
  const [isLoadingMore, setIsLoadingMore] = useState(false);
  const sentinelRef = useRef<HTMLDivElement | null>(null);
  const loadingRef = useRef(false);
  const offsetRef = useRef(0);
  const cursorRef = useRef<string | null>(null);
  // Goes up whenever the list starts over: older loads no longer count.
  const generationRef = useRef(0);
  const hasMoreRef = useRef(true);
  const enabledPrevRef = useRef(false);
  const prevResetKeyRef = useRef(resetKey);

  const loadPage = useCallback(
    async (currentOffset: number, isInitial: boolean) => {
      if (loadingRef.current) return;
      const generation = generationRef.current;
      loadingRef.current = true;
      if (isInitial) setIsInitialLoading(true);
      else setIsLoadingMore(true);

      try {
        const result = await fetchPage(
          currentOffset,
          pageSize,
          currentOffset === 0 ? null : cursorRef.current,
        );
        if (generationRef.current !== generation) return;
        cursorRef.current = result.cursor ?? null;
        setItems((prev) =>
          currentOffset === 0 ? result.items : [...prev, ...result.items],
        );
        const newOffset = currentOffset + result.items.length;
        offsetRef.current = newOffset;
        const more =
          newOffset < result.totalNumberOfItems && result.items.length > 0;
        hasMoreRef.current = more;
        setHasMore(more);
      } catch (err) {
        if (generationRef.current !== generation) return;
        console.error("Failed to load page:", err);
        hasMoreRef.current = false;
        setHasMore(false);
      } finally {
        if (generationRef.current === generation) {
          if (isInitial) setIsInitialLoading(false);
          else setIsLoadingMore(false);
          loadingRef.current = false;
        }
      }
    },
    [fetchPage, pageSize],
  );

  const reset = useCallback(() => {
    generationRef.current++;
    setItems([]);
    offsetRef.current = 0;
    hasMoreRef.current = true;
    setHasMore(true);
    setIsLoadingMore(false);
    loadingRef.current = false;
    loadPage(0, true);
  }, [loadPage]);

  // Reset when resetKey changes (e.g. sort order changed)
  useEffect(() => {
    if (!enabled) return;
    if (resetKey !== undefined && resetKey !== prevResetKeyRef.current) {
      prevResetKeyRef.current = resetKey;
      reset();
    }
  }, [resetKey, enabled, reset]);

  // Initial load when enabled changes to true
  useEffect(() => {
    if (!enabled) {
      if (enabledPrevRef.current) generationRef.current++;
      enabledPrevRef.current = false;
      return;
    }
    // Only trigger load when enabled transitions to true
    if (enabledPrevRef.current) return;
    enabledPrevRef.current = true;

    reset();
  }, [enabled, reset]);

  // IntersectionObserver for sentinel — no state deps, uses refs
  useEffect(() => {
    if (!enabled) return;
    const sentinel = sentinelRef.current;
    if (!sentinel) return;

    const observer = new IntersectionObserver(
      (entries) => {
        if (
          entries[0]?.isIntersecting &&
          !loadingRef.current &&
          hasMoreRef.current
        ) {
          loadPage(offsetRef.current, false);
        }
      },
      { rootMargin: "200px" },
    );
    observer.observe(sentinel);
    return () => observer.disconnect();
  }, [enabled, items, hasMore, loadPage]);

  return {
    items,
    isInitialLoading,
    isLoadingMore,
    hasMore,
    sentinelRef,
    reset,
  };
}
