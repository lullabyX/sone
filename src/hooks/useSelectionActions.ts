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
import { isContentBlocked, readContentPrefs } from "../lib/contentFilter";
import { useFavorites } from "./useFavorites";
import { usePlaybackActions } from "./usePlaybackActions";
import {
  PlaylistEditError,
  usePlaylists,
  type RemovedEntry,
} from "./usePlaylists";

export function songs(n: number): string {
  return n === 1 ? "1 song" : `${n} songs`;
}

const isVideo = (t: Track) => t.itemType === "video";

export function trackSource(track: Track) {
  return track.album
    ? {
        type: "album" as const,
        id: track.album.id,
        name: track.album.title,
        image: track.album.cover,
      }
    : undefined;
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
  const { playNextInQueue, addToQueue: queueTrack } = usePlaybackActions();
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

  const { playlistId, isUserPlaylist, onRemoved, onRestored, indicesFor } = ctx;
  const canRemove = !!playlistId && !!isUserPlaylist;
  const playlistName =
    ctx.playlistName ??
    userPlaylists.find((p) => p.uuid === playlistId)?.title ??
    "the playlist";

  const queueable = useCallback(() => {
    const prefs = readContentPrefs(store);
    return selectedTracks().filter((t) => !isContentBlocked(t, prefs));
  }, [store, selectedTracks]);

  const playNext = useCallback(() => {
    const tracks = queueable();
    if (tracks.length === 0) return;
    for (const t of [...tracks].reverse()) playNextInQueue(t, trackSource(t));
    showToast(`${songs(tracks.length)} will play next`);
  }, [queueable, playNextInQueue, showToast]);

  const addToQueue = useCallback(() => {
    const tracks = queueable();
    if (tracks.length === 0) return;
    for (const t of tracks) queueTrack(t, trackSource(t));
    showToast(`Added ${songs(tracks.length)} to queue`);
  }, [queueable, queueTrack, showToast]);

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
        `${unlove ? "Removed" : "Loved"} ${done} of ${songs(targets.length)} — something went wrong`,
        "error",
      );
    } else if (unlove) {
      showToast(`Removed ${songs(done)} from Loved Tracks`);
    } else {
      showToast(`Loved ${songs(done)}`);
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
    const n = tracks.length;
    const indices = indicesFor?.(tracks);
    onRemoved?.(tracks);
    clear();

    const undo = (removed: RemovedEntry[]) => ({
      label: "Undo",
      onClick: () => {
        restorePlaylistEntries(playlistId, removed)
          .catch(() =>
            showToast(
              `Couldn't put the songs back in ${playlistName}`,
              "error",
            ),
          )
          .finally(() => onRestored?.());
      },
    });

    try {
      const removed = await removePlaylistEntries(playlistId, tracks, indices);
      // Entry ids are unique, so whatever didn't land was already gone.
      const gone = n - removed.length;
      showToast(
        `Removed ${songs(removed.length)} from ${playlistName}` +
          (gone > 0
            ? `; ${gone} ${gone === 1 ? "was" : "were"} already gone`
            : ""),
        "info",
        8000,
        removed.length > 0 ? undo(removed) : undefined,
      );
    } catch (err) {
      onRestored?.();
      const landed = err instanceof PlaylistEditError ? err.removed : [];
      if (landed.length > 0) {
        showToast(
          `Removed ${landed.length} of ${songs(n)} — something went wrong`,
          "error",
          8000,
          undo(landed),
        );
      } else {
        showToast(`Couldn't remove ${songs(n)} from ${playlistName}`, "error");
      }
    }
  }, [
    canRemove,
    playlistId,
    playlistName,
    selectedTracks,
    indicesFor,
    onRemoved,
    onRestored,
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
  };
}
