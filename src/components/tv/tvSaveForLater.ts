import type { createStore } from "jotai";
import { getSaveForLaterIds, getSaveForLaterPage } from "../../api/tidal";
import {
  saveForLaterKeysAtom,
  saveForLaterLoadedAtom,
} from "../../atoms/saveForLater";
import i18n from "../../i18n";
import {
  KIND_LABEL_KEYS,
  parseSaveForLaterPage,
  saveForLaterKey,
  type SavedItem,
} from "../../lib/saveForLater";
import type { Track } from "../../types";
import { sectionEntries, type TvEntry } from "./tvItems";

type Store = ReturnType<typeof createStore>;

const storedName = "Save for Later";

/** The queue a saved track starts, as the desktop page names it. */
export const SAVE_FOR_LATER_QUEUE = {
  type: "save-for-later",
  id: "save-for-later",
  name: storedName,
};

/** A page of saved items, newest first. Its keys join the saved set, which
 *  is loaded here when the startup load left it empty. */
export async function fetchSavedPage(
  store: Store,
  cursor: string | null,
): Promise<{ items: SavedItem[]; nextCursor: string | null }> {
  const loadIds = cursor === null && store.get(saveForLaterKeysAtom) === null;
  const [raw, ids] = await Promise.all([
    getSaveForLaterPage(cursor),
    loadIds ? getSaveForLaterIds().catch(() => null) : null,
  ]);
  const page = parseSaveForLaterPage(raw);
  const pageKeys = page.items.map((i) => i.key);
  const known = store.get(saveForLaterKeysAtom);
  if (known) store.set(saveForLaterKeysAtom, new Set([...known, ...pageKeys]));
  else if (ids)
    store.set(saveForLaterLoadedAtom, [
      ...ids.map(saveForLaterKey),
      ...pageKeys,
    ]);
  return page;
}

/** Saved items still in the saved set (a removal hides its card at once),
 *  as cards labelled with their kind, plus the tracks among them for the
 *  queue. */
export function savedEntries(
  items: SavedItem[],
  keys: Set<string> | null,
): { entries: TvEntry[]; tracks: Track[] } {
  const entries: TvEntry[] = [];
  const tracks: Track[] = [];
  const seen = new Set<string>();
  for (const item of items) {
    if (keys !== null && !keys.has(item.key)) continue;
    const one = sectionEntries([item.raw]);
    const entry = one.entries[0];
    if (!entry || seen.has(entry.key)) continue;
    seen.add(entry.key);
    entries.push({ ...entry, eyebrow: i18n.t(KIND_LABEL_KEYS[item.kind]) });
    tracks.push(...one.tracks);
  }
  return { entries, tracks };
}
