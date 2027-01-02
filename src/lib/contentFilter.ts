import type { createStore } from "jotai";
import { allowAiAtom, allowExplicitAtom, blockedAtom } from "../atoms/playback";
import i18n from "../i18n";

type Store = ReturnType<typeof createStore>;
type BlockReason = "ai" | "explicit" | "user";
type Flagged = { explicit?: boolean; ai?: boolean } | null | undefined;
type Blocked = { tracks: number[]; artists: number[] };

export type ContentPrefs = {
  allowExplicit: boolean;
  allowAi: boolean;
  blocked?: Blocked;
};

function isUserBlocked(item: object, blocked: Blocked): boolean {
  const { id, album, artist, artists } = item as {
    id?: number;
    album?: unknown;
    artist?: { id?: number };
    artists?: { id?: number }[];
  };
  // Album ids can equal track ids; only a track carries its album.
  if (album && blocked.tracks.includes(id!)) return true;
  return [artist, ...(artists ?? [])].some((a) =>
    blocked.artists.includes(a?.id ?? -1),
  );
}

export function contentBlockReason(
  item: Flagged,
  prefs: ContentPrefs,
): BlockReason | null {
  if (!item) return null;
  if (prefs.blocked && isUserBlocked(item, prefs.blocked)) return "user";
  if (!prefs.allowAi && item.ai === true) return "ai";
  if (!prefs.allowExplicit && item.explicit === true) return "explicit";
  return null;
}

export function isContentBlocked(item: Flagged, prefs: ContentPrefs): boolean {
  return contentBlockReason(item, prefs) !== null;
}

export function filterSnapshotTracks<
  T extends { explicit?: boolean; ai?: boolean },
>(list: T[], prefs: ContentPrefs): T[] {
  return list.filter((t) => !isContentBlocked(t, prefs));
}

export function blockedMessage(reason: BlockReason): string {
  return i18n.t(`browse:contentOff.${reason}`);
}

export function readContentPrefs(store: Store): ContentPrefs {
  return {
    allowExplicit: store.get(allowExplicitAtom),
    allowAi: store.get(allowAiAtom),
    blocked: store.get(blockedAtom),
  };
}
