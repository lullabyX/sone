import type { createStore } from "jotai";
import { getSaveForLaterIds, getSaveForLaterPage } from "../../api/tidal";
import { saveForLaterKeysAtom } from "../../atoms/saveForLater";
import {
  parseSaveForLaterPage,
  saveForLaterKey,
  type SavedItem,
} from "../../lib/saveForLater";
import type { Track } from "../../types";
import { sectionEntries, type TvEntry } from "./tvItems";

type Store = ReturnType<typeof createStore>;

/** The queue a saved track starts, as the desktop page names it. */
export const SAVE_FOR_LATER_QUEUE = {
  type: "save-for-later",
  id: "save-for-later",
  name: "Save for Later",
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
  store.set(saveForLaterKeysAtom, (prev) => {
    if (prev) return new Set([...prev, ...pageKeys]);
    return ids ? new Set([...ids.map(saveForLaterKey), ...pageKeys]) : prev;
  });
  return page;
}

/** Saved items still in the saved set (a removal hides its card at once),
 *  as cards, plus the tracks among them for the queue. */
export function savedEntries(
  items: SavedItem[],
  keys: Set<string> | null,
): { entries: TvEntry[]; tracks: Track[] } {
  return sectionEntries(
    items.filter((i) => keys === null || keys.has(i.key)).map((i) => i.raw),
  );
}
