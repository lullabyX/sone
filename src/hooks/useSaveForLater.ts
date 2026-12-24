import { useCallback } from "react";
import { useAtom, useStore } from "jotai";
import {
  saveForLaterEditsAtom,
  saveForLaterKeysAtom,
  saveForLaterServerKeysAtom,
} from "../atoms/saveForLater";
import { saveForLaterKey, type SaveForLaterRef } from "../lib/saveForLater";
import { addToSaveForLater, removeFromSaveForLater } from "../api/tidal";

function withKey(keys: Set<string> | null, key: string, present: boolean) {
  if (!keys || keys.has(key) === present) return keys;
  const next = new Set(keys);
  if (present) next.add(key);
  else next.delete(key);
  return next;
}

export function useSaveForLater() {
  const store = useStore();
  const [keys, setKeys] = useAtom(saveForLaterKeysAtom);

  const isSaved = useCallback(
    (ref: SaveForLaterRef) => keys?.has(saveForLaterKey(ref)) ?? false,
    [keys],
  );

  const mutate = useCallback(
    async (ref: SaveForLaterRef, present: boolean) => {
      const key = saveForLaterKey(ref);
      const edited = store.get(saveForLaterEditsAtom).get(key);
      const recordEdit = (saved: boolean | undefined) =>
        store.set(saveForLaterEditsAtom, (prev) => {
          const next = new Map(prev);
          if (saved === undefined) next.delete(key);
          else next.set(key, saved);
          return next;
        });
      recordEdit(present);
      const loading = store.get(saveForLaterKeysAtom) === null;
      let changed = false;
      setKeys((prev) => {
        const next = withKey(prev, key, present);
        changed = next !== prev;
        return next;
      });
      try {
        await (present ? addToSaveForLater(ref) : removeFromSaveForLater(ref));
      } catch (err) {
        recordEdit(edited);
        const before = loading
          ? (edited ?? store.get(saveForLaterServerKeysAtom).has(key))
          : !present;
        if (changed || loading) setKeys((prev) => withKey(prev, key, before));
        throw err;
      }
    },
    [setKeys, store],
  );

  const save = useCallback(
    (ref: SaveForLaterRef) => mutate(ref, true),
    [mutate],
  );
  const unsave = useCallback(
    (ref: SaveForLaterRef) => mutate(ref, false),
    [mutate],
  );

  return { keys, count: keys?.size ?? 0, isSaved, save, unsave };
}
