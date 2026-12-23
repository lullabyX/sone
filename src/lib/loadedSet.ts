import type { PrimitiveAtom, createStore } from "jotai";

type Store = ReturnType<typeof createStore>;

/** For a set whose first load is still running: records what the user adds and
 *  removes meanwhile, so the loaded values don't undo it. */
export function loadedSet<T>(store: Store, target: PrimitiveAtom<Set<T>>) {
  const edits = new Map<T, boolean>();
  let prev = store.get(target);
  let waiting = true;
  const unsub = store.sub(target, () => {
    const next = store.get(target);
    for (const v of next) if (!prev.has(v)) edits.set(v, true);
    for (const v of prev) if (!next.has(v)) edits.set(v, false);
    prev = next;
  });
  const cancel = () => {
    waiting = false;
    unsub();
  };
  return {
    cancel,
    /** Does nothing once cancelled. */
    arrive(values: Iterable<T>) {
      if (!waiting) return;
      cancel();
      const next = new Set(values);
      for (const [v, present] of edits) {
        if (present) next.add(v);
        else next.delete(v);
      }
      store.set(target, next);
    },
  };
}
