import { atom } from "jotai";
import { atomWithStorage } from "jotai/utils";

export const drawerOpenAtom = atom(false);
export const drawerTabAtom = atom<string>("queue");
export const maximizedPlayerAtom = atom(false);
/** The drawer stays mounted while closed; this says whether anyone can see it. */
export const drawerShowingAtom = atom(
  (get) => get(drawerOpenAtom) && !get(maximizedPlayerAtom),
);
export const maximizedLyricsAtom = atom(false);
export const sidebarCollapsedAtom = atom(false);
export const miniplayerOpenAtom = atom(false);

/** Unread activity-feed count, from `stats.totalNotSeenActivities`. Drives the
 *  sidebar Feed dot. Zeroed optimistically when the Feed page is opened. */
export const feedUnseenCountAtom = atom(0);

// `true` = native OS chrome (escape hatch), `false` = custom React titlebar
// (default after migration). Hydrated from Rust `get_decorations` on app boot.
export const decorationsAtom = atom<boolean>(false);

// `true` = hide title bar entirely (no SONE bar, no system bar). Overrides
// `decorationsAtom` when on. Frontend-only preference (localStorage).
export const hideTitleBarAtom = atomWithStorage("sone.hideTitleBar.v1", false);

/** The miniplayer's shadow and the transparent margin it is drawn in. */
export const miniplayerShadowAtom = atomWithStorage(
  "sone.miniplayerShadow.v1",
  true,
  undefined,
  { getOnInit: true },
);

// `true` = play animated album covers (Tidal videoCover mp4s) on the large
// now-playing art; falls back to static art when off or unavailable. Default ON.
// Frontend-only preference (localStorage).
export const videoCoversAtom = atomWithStorage("sone.videoCovers.v1", true);

/** Selection pills on screen; toasts lift above them while any is. */
export const selectionPillsAtom = atom(0);

/** Songs are being dragged to a new place in a list. */
export const rowDragActiveAtom = atom(false);
