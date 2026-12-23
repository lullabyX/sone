import { useCallback, useLayoutEffect, useRef, useState } from "react";
import i18n from "../../i18n";
import { safeErrorMessage } from "../../lib/errorUtils";

export type TvPage<T> = {
  items: T[];
  hasMore: boolean;
  cursor?: string | null;
  /** Where the next page starts, for pagers that step by the window they
   *  request (the server counts positions it leaves out of `items`). */
  nextOffset?: number;
};

type FetchPage<T> = (
  offset: number,
  cursor: string | null,
) => Promise<TvPage<T>>;

type PagedState<T> = {
  items: T[];
  offset: number;
  cursor: string | null;
  hasMore: boolean;
  loading: boolean;
  loadingMore: boolean;
  error: string | null;
  moreError: boolean;
};

/** One key's loading run; a new key ends it so its late pages are dropped. */
type Run = { live: boolean; inFlight: Promise<void> | null };

function startState<T>(
  seed: TvPage<T> | null | undefined,
  hasFetcher: boolean,
): PagedState<T> {
  const base: PagedState<T> = {
    items: [],
    offset: 0,
    cursor: null,
    hasMore: false,
    loading: false,
    loadingMore: false,
    error: null,
    moreError: false,
  };
  if (seed === null) return { ...base, loading: true };
  if (seed === undefined) return { ...base, loading: hasFetcher };
  return {
    ...base,
    items: seed.items.slice(),
    offset: seed.nextOffset ?? seed.items.length,
    cursor: seed.cursor ?? null,
    hasMore: hasFetcher && seed.hasMore,
  };
}

const nextOffsetOf = <T>(page: TvPage<T>, offset: number) =>
  page.nextOffset ?? offset + page.items.length;

// A page that claims more without moving the offset would make loadAll spin
// forever. An empty window from a pager that steps by window still moves it.
const hasMorePages = <T>(page: TvPage<T>, offset: number) =>
  page.hasMore && nextOffsetOf(page, offset) > offset;

/** A list that loads page by page and keeps the rows it has when a later
 *  page fails. Without a `seed` page 0 is fetched; a `null` seed waits; a
 *  seed object is the first page (or the whole list when `fetchPage` is
 *  null). A new `key` or seed content (its `items` array, `hasMore`,
 *  `cursor`) starts over; the wrapper may be rebuilt each render.
 *  `fetchPage` must not filter within a page: offsets count `items`, unless
 *  the page gives its `nextOffset`. */
export function useTvPaged<T>(
  fetchPage: FetchPage<T> | null,
  key: string,
  seed?: TvPage<T> | null,
) {
  const hasFetcher = fetchPage !== null;
  const [state, setState] = useState(() => startState(seed, hasFetcher));
  const seedKind =
    seed === undefined ? "none" : seed === null ? "wait" : "page";
  const seedItems = seed?.items;
  const seedHasMore = seed?.hasMore;
  const seedCursor = seed?.cursor ?? null;
  const next = {
    key,
    seedKind,
    seedItems,
    seedHasMore,
    seedCursor,
    hasFetcher,
  };
  const [inputs, setInputs] = useState(next);
  if (
    (Object.keys(next) as (keyof typeof next)[]).some(
      (k) => inputs[k] !== next[k],
    )
  ) {
    setInputs(next);
    setState(startState(seed, hasFetcher));
  }

  const stateRef = useRef(state);
  const fetchRef = useRef(fetchPage);
  const runRef = useRef<Run>({ live: true, inFlight: null });
  useLayoutEffect(() => {
    stateRef.current = state;
    fetchRef.current = fetchPage;
  });

  const commit = useCallback((next: PagedState<T>) => {
    stateRef.current = next;
    setState(next);
  }, []);

  const track = useCallback((run: Run, work: Promise<void>) => {
    const p = work.finally(() => {
      if (run.inFlight === p) run.inFlight = null;
    });
    run.inFlight = p;
    return p;
  }, []);

  const fetchFirst = useCallback(() => {
    const fp = fetchRef.current;
    const run = runRef.current;
    if (!fp) return;
    void track(
      run,
      (async () => {
        try {
          const page = await fp(0, null);
          if (!run.live) return;
          commit({
            ...startState<T>(undefined, false),
            items: page.items.slice(),
            offset: nextOffsetOf(page, 0),
            cursor: page.cursor ?? null,
            hasMore: hasMorePages(page, 0),
          });
        } catch (e) {
          if (!run.live) return;
          commit({
            ...stateRef.current,
            loading: false,
            error: safeErrorMessage(e, i18n.t("tv:list.loadFailed")),
          });
        }
      })(),
    );
  }, [commit, track]);

  useLayoutEffect(() => {
    const run: Run = { live: true, inFlight: null };
    runRef.current = run;
    if (seedKind === "none") fetchFirst();
    return () => {
      run.live = false;
    };
  }, [
    key,
    seedKind,
    seedItems,
    seedHasMore,
    seedCursor,
    hasFetcher,
    fetchFirst,
  ]);

  const loadMore = useCallback(async () => {
    const s = stateRef.current;
    const fp = fetchRef.current;
    const run = runRef.current;
    if (!run.live || run.inFlight || !fp) return;
    if (s.loading || s.error || !s.hasMore || s.moreError) return;
    commit({ ...s, loadingMore: true });
    await track(
      run,
      (async () => {
        try {
          const page = await fp(s.offset, s.cursor);
          if (!run.live) return;
          const cur = stateRef.current;
          commit({
            ...cur,
            items: cur.items.concat(page.items),
            offset: cur.offset + nextOffsetOf(page, s.offset) - s.offset,
            cursor: page.cursor ?? null,
            hasMore: hasMorePages(page, s.offset),
            loadingMore: false,
          });
        } catch {
          if (!run.live) return;
          commit({ ...stateRef.current, loadingMore: false, moreError: true });
        }
      })(),
    );
  }, [commit, track]);

  const loadAll = useCallback(async () => {
    const run = runRef.current;
    while (run.live) {
      if (run.inFlight) {
        await run.inFlight;
        continue;
      }
      const s = stateRef.current;
      if (s.loading || s.error || !s.hasMore || s.moreError) return;
      await loadMore();
    }
  }, [loadMore]);

  const retry = useCallback(() => {
    const s = stateRef.current;
    if (s.error) {
      if (runRef.current.inFlight) return;
      commit({ ...s, loading: true, error: null });
      fetchFirst();
    } else if (s.moreError) {
      commit({ ...s, moreError: false });
      void loadMore();
    }
  }, [commit, fetchFirst, loadMore]);

  const remove = useCallback(
    (item: T) => {
      const s = stateRef.current;
      const i = s.items.indexOf(item);
      if (i < 0) return -1;
      const items = s.items.slice();
      items.splice(i, 1);
      commit({ ...s, items, offset: s.offset - 1 });
      return i;
    },
    [commit],
  );

  const insert = useCallback(
    (index: number, item: T) => {
      const s = stateRef.current;
      const items = s.items.slice();
      items.splice(index, 0, item);
      commit({ ...s, items, offset: s.offset + 1 });
    },
    [commit],
  );

  /** Moves where the next page starts, e.g. when an item before it left
   *  the server's list while its row stays loaded. */
  const shift = useCallback(
    (delta: number) => {
      const s = stateRef.current;
      commit({ ...s, offset: s.offset + delta });
    },
    [commit],
  );

  /** The same items in another order; paging goes on as before. */
  const reorder = useCallback(
    (items: T[]) => commit({ ...stateRef.current, items }),
    [commit],
  );

  /** The state as last changed, before React renders it. */
  const latest = useCallback(() => stateRef.current, []);

  return {
    ...state,
    loadMore,
    loadAll,
    retry,
    remove,
    insert,
    shift,
    reorder,
    latest,
  };
}
