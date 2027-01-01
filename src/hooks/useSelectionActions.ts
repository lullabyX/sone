import { useCallback, useMemo } from "react";
import { useAtomValue, useStore } from "jotai";
import type { Track } from "../types";
import { favoriteTrackIdsAtom, favoriteVideoIdsAtom } from "../atoms/favorites";
import { userPlaylistsAtom } from "../atoms/playlists";
import { useToast } from "../contexts/ToastContext";
import {
  useTrackSelection,
  type SelectionScopeOptions,
} from "../contexts/TrackSelectionContext";
import i18n from "../i18n";
import { isContentBlocked, readContentPrefs } from "../lib/contentFilter";
import { isLocalId, isLocalTrack } from "../lib/localTracks";
import { useFavorites } from "./useFavorites";
import { usePlaybackActions } from "./usePlaybackActions";
import {
  PlaylistEditError,
  usePlaylists,
  type RemovedEntry,
} from "./usePlaylists";

const isVideo = (t: Track) => t.itemType === "video";

export function trackSource(track: Track) {
  const { album } = track;
  // A local song with a cover but no album has album id 0.
  if (!album || (isLocalTrack(track) && !album.id)) return undefined;
  return {
    type: isLocalId(album.id) ? "local-album" : "album",
    id: album.id,
    name: album.title,
    image: album.cover,
  };
}

/** Each item once (two copies of one song are one favorite / one add). */
export function uniqueItems(tracks: Track[]): Track[] {
  const seen = new Set<string>();
  return tracks.filter((t) => {
    const k = `${isVideo(t) ? "v" : "t"}${t.id}`;
    if (seen.has(k)) return false;
    seen.add(k);
    return true;
  });
}

function removedMessage(count: number, gone: number, playlist?: string) {
  if (playlist) {
    return gone > 0
      ? i18n.t("menus:selection.removedSomeGone", {
          count,
          playlist,
          alreadyGone: i18n.t("menus:selection.alreadyGone", { count: gone }),
        })
      : i18n.t("menus:selection.removedFrom", { count, playlist });
  }
  return gone > 0
    ? i18n.t("menus:selection.removedSomeGoneUnnamed", { count, gone })
    : i18n.t("menus:selection.removedFromUnnamed", { count });
}

const LOVE_CONCURRENCY = 4;

export async function runAll(
  items: Track[],
  run: (t: Track) => Promise<void>,
): Promise<number> {
  let next = 0;
  let failed = 0;
  const worker = async () => {
    while (next < items.length) {
      const t = items[next++];
      try {
        await run(t);
      } catch {
        failed++;
      }
    }
  };
  await Promise.all(
    Array.from({ length: Math.min(LOVE_CONCURRENCY, items.length) }, worker),
  );
  return failed;
}

/** Bulk actions on the selection of the enclosing TrackSelectionProvider. */
export function useSelectionActions(ctx: SelectionScopeOptions) {
  const store = useStore();
  const selection = useTrackSelection();
  const { selectedTracks, clear } = selection;
  const { showToast } = useToast();
  const { queueMany } = usePlaybackActions();
  const {
    addFavoriteTrack,
    removeFavoriteTrack,
    addFavoriteVideo,
    removeFavoriteVideo,
  } = useFavorites();
  const { removePlaylistEntries, restorePlaylistEntries } = usePlaylists();
  const favoriteTrackIds = useAtomValue(favoriteTrackIdsAtom);
  const favoriteVideoIds = useAtomValue(favoriteVideoIdsAtom);
  const userPlaylists = useAtomValue(userPlaylistsAtom);

  const isLoved = useCallback(
    (t: Track) =>
      isVideo(t) ? favoriteVideoIds.has(t.id) : favoriteTrackIds.has(t.id),
    [favoriteTrackIds, favoriteVideoIds],
  );

  const unloveAll = useMemo(() => {
    const items = [...selection.selection.byKey.values()];
    return items.length > 0 && items.every(isLoved);
  }, [selection.selection, isLoved]);

  /** Local songs can be queued and nothing else. */
  const hasLocal = useMemo(
    () => [...selection.selection.byKey.values()].some(isLocalTrack),
    [selection.selection],
  );

  const { playlistId, isUserPlaylist, onRemoved, onRestored, reorder } = ctx;
  const canRemove = !!playlistId && !!isUserPlaylist;
  const playlistName =
    ctx.playlistName ?? userPlaylists.find((p) => p.uuid === playlistId)?.title;

  const queueable = useCallback(() => {
    const prefs = readContentPrefs(store);
    return selectedTracks()
      .filter((t) => !isContentBlocked(t, prefs))
      .map((track) => ({ track, source: trackSource(track) }));
  }, [store, selectedTracks]);

  const playNext = useCallback(() => {
    const entries = queueable();
    if (entries.length === 0) return;
    queueMany(entries, "next");
    showToast(
      i18n.t("menus:selection.willPlayNext", { count: entries.length }),
    );
  }, [queueable, queueMany, showToast]);

  const addToQueue = useCallback(() => {
    const entries = queueable();
    if (entries.length === 0) return;
    queueMany(entries, "end");
    showToast(
      i18n.t("menus:selection.addedToQueue", { count: entries.length }),
    );
  }, [queueable, queueMany, showToast]);

  const love = useCallback(async () => {
    const items = uniqueItems(selectedTracks());
    if (items.length === 0) return;
    const unlove = items.every(isLoved);
    const targets = unlove ? items : items.filter((t) => !isLoved(t));
    const failed = await runAll(targets, (t) => {
      if (unlove) {
        return isVideo(t)
          ? removeFavoriteVideo(t.id)
          : removeFavoriteTrack(t.id);
      }
      return isVideo(t) ? addFavoriteVideo(t.id) : addFavoriteTrack(t.id, t);
    });
    const done = targets.length - failed;
    if (failed > 0) {
      showToast(
        unlove
          ? i18n.t("menus:selection.unlovedSome", {
              done,
              count: targets.length,
            })
          : i18n.t("menus:selection.lovedSome", {
              done,
              count: targets.length,
            }),
        "error",
      );
    } else if (unlove) {
      showToast(i18n.t("menus:selection.unloved", { count: done }));
    } else {
      showToast(i18n.t("menus:selection.loved", { count: done }));
    }
  }, [
    selectedTracks,
    isLoved,
    addFavoriteTrack,
    removeFavoriteTrack,
    addFavoriteVideo,
    removeFavoriteVideo,
    showToast,
  ]);

  /** Song ids for "Add to playlist": two copies of one song go once. */
  const playlistTrackIds = useCallback(
    () => [...new Set(selectedTracks().map((t) => t.id))],
    [selectedTracks],
  );

  const remove = useCallback(async () => {
    if (!canRemove || !playlistId) return;
    const tracks = selectedTracks().filter((t) => t.itemUuid);
    if (tracks.length === 0) return;
    clear();
    // A pending move goes out before the removal, in the order made.
    if (reorder) await reorder.flush();
    const n = tracks.length;
    onRemoved?.(tracks);

    const undo = (removed: RemovedEntry[]) => ({
      label: i18n.t("menus:selection.undo"),
      onClick: () => {
        restorePlaylistEntries(playlistId, removed)
          .catch(() =>
            showToast(
              playlistName
                ? i18n.t("menus:selection.undoFailed", {
                    playlist: playlistName,
                  })
                : i18n.t("menus:selection.undoFailedUnnamed"),
              "error",
            ),
          )
          .finally(() => onRestored?.());
      },
    });

    try {
      const removed = await removePlaylistEntries(playlistId, tracks);
      // Entry ids are unique, so whatever didn't land was already gone.
      const gone = n - removed.length;
      showToast(
        removedMessage(removed.length, gone, playlistName),
        "info",
        8000,
        removed.length > 0 ? undo(removed) : undefined,
      );
    } catch (err) {
      onRestored?.();
      const landed = err instanceof PlaylistEditError ? err.removed : [];
      if (landed.length > 0) {
        showToast(
          i18n.t("menus:selection.removedSome", {
            done: landed.length,
            count: n,
          }),
          "error",
          8000,
          undo(landed),
        );
      } else {
        showToast(
          playlistName
            ? i18n.t("menus:selection.removeFailed", {
                count: n,
                playlist: playlistName,
              })
            : i18n.t("menus:selection.removeFailedUnnamed", { count: n }),
          "error",
        );
      }
    }
  }, [
    canRemove,
    playlistId,
    playlistName,
    selectedTracks,
    onRemoved,
    onRestored,
    reorder,
    clear,
    removePlaylistEntries,
    restorePlaylistEntries,
    showToast,
  ]);

  return {
    playNext,
    addToQueue,
    love,
    unloveAll,
    remove,
    canRemove,
    playlistTrackIds,
    hasLocal,
  };
}
