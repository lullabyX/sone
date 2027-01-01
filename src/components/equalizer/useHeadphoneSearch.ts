import { useCallback, useMemo, useRef, useState } from "react";
import {
  eqErrorText,
  eqLoadLists,
  eqSearch,
  type ModelHit,
} from "../../api/equalizer";

export type HeadphoneSearch = ReturnType<typeof useHeadphoneSearch>;

/** The search box and what it finds. The lists are loaded with the first
 *  letter, and after an error only when asked. */
export function useHeadphoneSearch() {
  const [query, setQuery] = useState("");
  const [isLoading, setIsLoading] = useState(false);
  const [isIncomplete, setIsIncomplete] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [found, setFound] = useState<{
    query: string;
    hits: ModelHit[];
  } | null>(null);
  // Letters can arrive before the next render.
  const listsRef = useRef<"none" | "loading" | "ready" | "failed">("none");
  const queryRef = useRef("");
  const newestRef = useRef(0);

  const fail = useCallback((err: unknown) => {
    listsRef.current = "failed";
    setError(eqErrorText(err));
  }, []);

  const search = useCallback(async () => {
    const number = ++newestRef.current;
    const wanted = queryRef.current.trim();
    if (!wanted) return setFound(null);
    try {
      const hits = await eqSearch(wanted);
      if (newestRef.current === number) setFound({ query: wanted, hits });
    } catch (err) {
      if (newestRef.current === number) fail(err);
    }
  }, [fail]);

  const load = useCallback(
    async (retry: boolean) => {
      // While the missing part is loaded, the rest can be searched.
      if (listsRef.current !== "ready") listsRef.current = "loading";
      setError(null);
      setIsLoading(true);
      try {
        const { incomplete } = await eqLoadLists(retry);
        listsRef.current = "ready";
        await search();
        setIsIncomplete(incomplete);
      } catch (err) {
        fail(err);
      }
      setIsLoading(false);
    },
    [search, fail],
  );

  const type = useCallback(
    (text: string) => {
      setQuery(text);
      queryRef.current = text;
      if (listsRef.current === "ready") void search();
      else if (listsRef.current === "none" && text.trim()) void load(false);
    },
    [search, load],
  );

  const retry = useCallback(() => load(true), [load]);

  const wanted = query.trim();
  return useMemo(
    () => ({
      query,
      type,
      retry,
      error,
      isLoading,
      /** Headphones may be missing from the lists. */
      isIncomplete,
      /** Of an older text for as long as the newest is being looked up. */
      hits: wanted && found ? found.hits : null,
      isCurrent: found?.query === wanted,
    }),
    [query, wanted, type, retry, error, isLoading, isIncomplete, found],
  );
}
