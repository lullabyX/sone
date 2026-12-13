import type { Track } from "../types";
import { isContentBlocked, type ContentPrefs } from "./contentFilter";
import { isTrackUnavailable } from "./trackAvailability";

export type Selection = {
  /** Selected keys in the order they were selected. */
  order: string[];
  byKey: Map<string, Track>;
  anchor: string | null;
};

export type CanSelect = (track: Track) => boolean;

const always: CanSelect = () => true;

/** Pass `listId` when a scope holds several lists so the same song in two
 *  of them keys apart; playlist entry ids are unique already. */
export function rowKeys(tracks: Track[], listId?: string): string[] {
  const seen = new Map<number, number>();
  const prefix = listId === undefined ? "" : `${listId}:`;
  return tracks.map((t) => {
    if (t.itemUuid) return t.itemUuid;
    const n = seen.get(t.id) ?? 0;
    seen.set(t.id, n + 1);
    return n === 0 ? `${prefix}t${t.id}` : `${prefix}t${t.id}#${n}`;
  });
}

export function isSelectable(track: Track, prefs: ContentPrefs): boolean {
  return !isContentBlocked(track, prefs) && !isTrackUnavailable(track);
}

export function clear(): Selection {
  return { order: [], byKey: new Map(), anchor: null };
}

export function toggle(
  sel: Selection,
  key: string,
  track: Track,
  canSelect: CanSelect = always,
): Selection {
  if (sel.byKey.has(key)) {
    const byKey = new Map(sel.byKey);
    byKey.delete(key);
    return { order: sel.order.filter((k) => k !== key), byKey, anchor: key };
  }
  if (!canSelect(track)) return sel;
  const byKey = new Map(sel.byKey).set(key, track);
  return { order: [...sel.order, key], byKey, anchor: key };
}

/** Drops `keys` from the selection (songs that left the list's collection). */
export function forget(sel: Selection, keys: string[]): Selection {
  const gone = new Set(keys.filter((k) => sel.byKey.has(k)));
  if (gone.size === 0) return sel;
  const byKey = new Map(sel.byKey);
  for (const k of gone) byKey.delete(k);
  return {
    order: sel.order.filter((k) => !gone.has(k)),
    byKey,
    anchor: sel.anchor !== null && gone.has(sel.anchor) ? null : sel.anchor,
  };
}

function addAll(
  base: Selection,
  keys: string[],
  tracks: Track[],
  canSelect: CanSelect,
  anchor: string | null,
): Selection {
  const byKey = new Map(base.byKey);
  const order = [...base.order];
  keys.forEach((k, i) => {
    if (byKey.has(k) || !canSelect(tracks[i])) return;
    byKey.set(k, tracks[i]);
    order.push(k);
  });
  return { order, byKey, anchor };
}

/** Range from the anchor to `toKey` within `keys`; with no usable anchor
 *  only `toKey` is taken. The anchor stays where it was. */
export function selectRange(
  sel: Selection,
  keys: string[],
  tracks: Track[],
  toKey: string,
  additive: boolean,
  canSelect: CanSelect = always,
): Selection {
  const to = keys.indexOf(toKey);
  if (to < 0) return sel;
  const from = sel.anchor === null ? -1 : keys.indexOf(sel.anchor);
  const [lo, hi] =
    from < 0 ? [to, to] : [Math.min(from, to), Math.max(from, to)];
  const anchor = from < 0 ? toKey : sel.anchor;
  return addAll(
    additive ? sel : clear(),
    keys.slice(lo, hi + 1),
    tracks.slice(lo, hi + 1),
    canSelect,
    anchor,
  );
}

export function selectAll(
  sel: Selection,
  keys: string[],
  tracks: Track[],
  canSelect: CanSelect = always,
): Selection {
  return addAll(sel, keys, tracks, canSelect, sel.anchor);
}
