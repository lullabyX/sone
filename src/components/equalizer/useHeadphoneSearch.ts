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
  const [lists, setLists] = useState<"none" | "loading" | "ready">("none");
  const [error, setError] = useState<string | null>(null);
  const [found, setFound] = useState<{
    query: string;
    hits: ModelHit[];
  } | null>(null);
  const queryRef = useRef("");
  const newestRef = useRef(0);

  const search = useCallback(async () => {
    const number = ++newestRef.current;
    const wanted = queryRef.current.trim();
    if (!wanted) return setFound(null);
    try {
      const hits = await eqSearch(wanted);
      if (newestRef.current === number) setFound({ query: wanted, hits });
    } catch (err) {
      if (newestRef.current === number) setError(eqErrorText(err));
    }
  }, []);

  const load = useCallback(async () => {
    setError(null);
    setLists("loading");
    try {
      await eqLoadLists();
      setLists("ready");
      await search();
    } catch (err) {
      setLists("ready");
      setError(eqErrorText(err));
    }
  }, [search]);

  const type = useCallback(
    (text: string) => {
      setQuery(text);
      queryRef.current = text;
      if (error !== null || lists === "loading") return;
      if (lists === "ready") void search();
      else if (text.trim()) void load();
    },
    [error, lists, search, load],
  );

  const wanted = query.trim();
  return useMemo(
    () => ({
      query,
      type,
      retry: load,
      error,
      isLoading: lists === "loading",
      /** Of an older text for as long as the newest is being looked up. */
      hits: wanted && found ? found.hits : null,
      isCurrent: found?.query === wanted,
    }),
    [query, wanted, type, load, error, lists, found],
  );
}
