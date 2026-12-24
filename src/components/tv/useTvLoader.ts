import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { tvErrorText } from "./tvErrorText";

/** Load a screen's data once (and again on `retry`). `load` must be stable,
 *  i.e. wrapped in useCallback by the caller. */
export function useTvLoader<T>(load: () => Promise<T>, failure: string) {
  const [state, setState] = useState<{ data: T | null; error: string | null }>({
    data: null,
    error: null,
  });
  const [attempt, setAttempt] = useState(0);

  // In a ref, so a change of language doesn't load the screen again.
  const failureRef = useRef(failure);
  useLayoutEffect(() => {
    failureRef.current = failure;
  });

  useEffect(() => {
    let cancelled = false;
    load().then(
      (data) => {
        if (!cancelled) setState({ data, error: null });
      },
      (e) => {
        if (!cancelled)
          setState({ data: null, error: tvErrorText(e, failureRef.current) });
      },
    );
    return () => {
      cancelled = true;
    };
  }, [load, attempt]);

  const retry = useCallback(() => {
    setState({ data: null, error: null });
    setAttempt((a) => a + 1);
  }, []);

  /** Load again in the background, keeping what is shown (and focused)
   *  until the new data arrives. */
  const refresh = useCallback(() => {
    load().then(
      (data) => setState({ data, error: null }),
      () => {},
    );
  }, [load]);

  /** Change the loaded data in place (after removing a row, say). */
  const update = useCallback((change: (data: T) => T) => {
    setState((s) => (s.data === null ? s : { ...s, data: change(s.data) }));
  }, []);

  return { ...state, retry, update, refresh };
}
