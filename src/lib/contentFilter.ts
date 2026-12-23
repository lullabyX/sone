import type { createStore } from "jotai";
import { allowAiAtom, allowExplicitAtom } from "../atoms/playback";
import i18n from "../i18n";

type Store = ReturnType<typeof createStore>;
type BlockReason = "ai" | "explicit";
type Flagged = { explicit?: boolean; ai?: boolean } | null | undefined;

export type ContentPrefs = { allowExplicit: boolean; allowAi: boolean };

export function contentBlockReason(
  item: Flagged,
  prefs: ContentPrefs,
): BlockReason | null {
  if (!item) return null;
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
  return reason === "ai"
    ? i18n.t("browse:contentOff.ai")
    : i18n.t("browse:contentOff.explicit");
}

export function readContentPrefs(store: Store): ContentPrefs {
  return {
    allowExplicit: store.get(allowExplicitAtom),
    allowAi: store.get(allowAiAtom),
  };
}
