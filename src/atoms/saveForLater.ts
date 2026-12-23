import { atom } from "jotai";

/** `null` until the startup id load succeeds. */
export const saveForLaterKeysAtom = atom<Set<string> | null>(null);

/** What the user last did to each item this session: saved or removed. */
export const saveForLaterEditsAtom = atom<ReadonlyMap<string, boolean>>(
  new Map(),
);

/** The last loaded id list as it came, without the user's edits. */
export const saveForLaterServerKeysAtom = atom<ReadonlySet<string>>(
  new Set<string>(),
);

/** Takes in a loaded id list, which may be older than the user's edits. */
export const saveForLaterLoadedAtom = atom(
  null,
  (get, set, keys: Iterable<string>) => {
    const next = new Set(keys);
    set(saveForLaterServerKeysAtom, new Set(next));
    for (const [key, saved] of get(saveForLaterEditsAtom)) {
      if (saved) next.add(key);
      else next.delete(key);
    }
    set(saveForLaterKeysAtom, next);
  },
);
