import { createContext, useContext, useEffect } from "react";
import { focusFirstIn, isShown } from "../../lib/spatialNav";
import type { MediaItemType, Track } from "../../types";
import type { usePlaybackActions } from "../../hooks/usePlaybackActions";
import type { PlayableSource } from "../../lib/trackSources";
import type { TvAction, TvView } from "./tvItems";
import type { TvMenuItem, TvMenuSpec } from "./tvMenu";
import type { TvPromptRequest } from "./TvPrompt";
import type { TabId } from "../settings/SettingsSheet";

export interface TvNav {
  /** Open a screen on top of the current one; Back returns to it. */
  push: (view: TvView) => void;
  back: () => void;
  /** Show the Now Playing layer above the current screen; a no-op while it
   *  is open. */
  openNowPlaying: () => void;
  /** Play `track` with `tracks` queued around it and show Now Playing. If
   *  it is the track already playing, it only shows Now Playing. Resolves
   *  false when nothing started (the reason is toasted). */
  playTrack: (
    track: Track,
    tracks: Track[],
    options?: Parameters<
      ReturnType<typeof usePlaybackActions>["playFromSource"]
    >[2],
  ) => Promise<boolean>;
  /** Play a whole source (from `startAt` when given) and show Now Playing
   *  once something started. */
  playSource: (
    src: PlayableSource,
    opts?: { shuffle?: boolean; startAt?: Track },
  ) => Promise<boolean>;
  /** Open the action menu (the TV's right-click menu). */
  openMenu: (spec: TvMenuSpec) => void;
  /** Action menus for a track and for an album / playlist / mix / artist.
   *  `extra` adds actions that depend on where the track is listed. */
  trackMenu: (track: Track, extra?: TvMenuItem[]) => TvMenuSpec;
  /** The action menu for several selected songs, in list order. */
  tracksMenu: (tracks: Track[], extra?: TvMenuItem[]) => TvMenuSpec;
  /** `onItsPage`: opened from the item's own page (no "Open ..." entry).
   *  `context.folderId`: the playlist folder the card is listed in.
   *  `context.creatorId`: the playlist's creator, as its page loaded it. */
  mediaMenu: (
    item: MediaItemType,
    onItsPage?: boolean,
    context?: { folderId?: string; creatorId?: number },
  ) => TvMenuSpec;
  /** Ask for a line of text with the on-screen keyboard; null if cancelled. */
  prompt: (request: TvPromptRequest) => Promise<string | null>;
  /** Open the full desktop settings sheet, navigable with the remote, on
   *  `tab` (Playback if omitted). */
  openMoreSettings: (tab?: TabId) => void;
  /** Carry out a card's action. `queue` is the row it sits in, so playing a
   *  track keeps the rest of that row queued behind it; without an `id`
   *  the queue is named after that track. */
  run: (
    action: TvAction,
    queue?: { tracks: Track[]; name: string; id?: string; type?: string },
  ) => void;
}

export const TvNavContext = createContext<TvNav | null>(null);

export function useTvNav(): TvNav {
  const nav = useContext(TvNavContext);
  if (!nav) throw new Error("useTvNav must be used inside the TV interface");
  return nav;
}

interface TvScreen {
  /** Whether this screen is the one shown: the top of the stack while Now
   *  Playing is closed, or the Now Playing layer while it is open. Screens
   *  not shown stay mounted (so Back restores their focus and scroll) but
   *  must not grab focus. */
  active: boolean;
  element: () => HTMLElement | null;
}

export const TvScreenContext = createContext<TvScreen>({
  active: true,
  element: () => null,
});

/**
 * Put focus on the screen's first item (or its `data-tv-autofocus` one) once
 * its content has loaded — unless focus is already inside it, e.g. restored
 * by Back, or the user moved it to the rail, a menu or the mini bar while it
 * loaded.
 * Checked a frame later so a restore in the same commit wins.
 */
export function useTvInitialFocus(ready: boolean) {
  const { active, element } = useContext(TvScreenContext);
  useEffect(() => {
    if (!ready || !active) return;
    const id = requestAnimationFrame(() => {
      const el = element();
      const current = document.activeElement;
      if (!el || el.contains(current)) return;
      if (
        current instanceof HTMLElement &&
        isShown(current) &&
        current.closest("[data-tv-rail], [data-tv-modal], [data-tv-dock]")
      ) {
        return;
      }
      focusFirstIn(el);
    });
    return () => cancelAnimationFrame(id);
  }, [ready, active, element]);
}
