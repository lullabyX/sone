import { useCallback } from "react";
import { useAtom } from "jotai";
import { saveForLaterKeysAtom } from "../atoms/saveForLater";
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
  const [keys, setKeys] = useAtom(saveForLaterKeysAtom);

  const isSaved = useCallback(
    (ref: SaveForLaterRef) => keys?.has(saveForLaterKey(ref)) ?? false,
    [keys],
  );

  const mutate = useCallback(
    async (ref: SaveForLaterRef, present: boolean) => {
      const key = saveForLaterKey(ref);
      let changed = false;
      setKeys((prev) => {
        const next = withKey(prev, key, present);
        changed = next !== prev;
        return next;
      });
      try {
        await (present ? addToSaveForLater(ref) : removeFromSaveForLater(ref));
      } catch (err) {
        if (changed) setKeys((prev) => withKey(prev, key, !present));
        throw err;
      }
    },
    [setKeys],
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
