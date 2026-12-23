import { useCallback } from "react";
import { useAtom, useAtomValue, useSetAtom } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import {
  userPlaylistsAtom,
  deletedPlaylistIdsAtom,
  addedToFolderAtom,
  updatedPlaylistsAtom,
  allPlaylistsAtom,
} from "../atoms/playlists";
import { authTokensAtom } from "../atoms/auth";
import {
  invalidateCache,
  getPlaylistFolders,
  normalizePlaylistFolders,
  setPlaylistCover,
} from "../api/tidal";
import type { Playlist, PlaylistOrFolder, Track } from "../types";
import { queuePlaylistEdit } from "../lib/playlistEdits";

export type OnDupes = "FAIL" | "SKIP" | "ADD";

/** A removed playlist entry, as much as is needed to put it back. */
export interface RemovedEntry {
  trackId: number;
  itemType?: string | null;
  addedAt?: string | null;
  index: number;
}

interface RemoveOutcome {
  removed: RemovedEntry[];
  skipped: number;
  error: unknown;
}

interface RestoreOutcome {
  restored: number;
  error: unknown;
}

interface MoveOutcome {
  moved: number;
  error: unknown;
}

/** Entries to move together, in order, before the entry `before` (an
 *  itemUuid) or to the end when null. */
interface PlaylistMoveStep {
  tracks: Track[];
  before: string | null;
}

/** A bulk playlist edit that failed; `removed` is what landed before it did.
 *  `cause` is the raw SoneError — never render it directly. */
export class PlaylistEditError extends Error {
  constructor(
    readonly removed: RemovedEntry[],
    readonly cause: unknown,
  ) {
    super("Playlist edit failed");
  }
}

/** Playlists last added to, newest first; "Add to playlist" lists them
 *  first (desktop and TV). */
const RECENT_PLAYLISTS_KEY = "sone.recent-playlists.v1";
export const MAX_RECENT_PLAYLISTS = 8;

export function getRecentPlaylistIds(): string[] {
  try {
    const raw = localStorage.getItem(RECENT_PLAYLISTS_KEY);
    if (raw) return JSON.parse(raw);
  } catch {}
  return [];
}

export function pushRecentPlaylistId(playlistId: string) {
  const ids = getRecentPlaylistIds().filter((id) => id !== playlistId);
  ids.unshift(playlistId);
  if (ids.length > MAX_RECENT_PLAYLISTS) ids.length = MAX_RECENT_PLAYLISTS;
  try {
    localStorage.setItem(RECENT_PLAYLISTS_KEY, JSON.stringify(ids));
  } catch {}
}

export function usePlaylists() {
  const [userPlaylists, setUserPlaylists] = useAtom(userPlaylistsAtom);
  const setDeletedPlaylistIds = useSetAtom(deletedPlaylistIdsAtom);
  const setAddedToFolder = useSetAtom(addedToFolderAtom);
  const setUpdatedPlaylists = useSetAtom(updatedPlaylistsAtom);
  const setAllPlaylists = useSetAtom(allPlaylistsAtom);
  const authTokens = useAtomValue(authTokensAtom);

  const createPlaylist = useCallback(
    async (
      title: string,
      description: string = "",
      accessType: string = "UNLISTED",
    ): Promise<Playlist> => {
      if (!authTokens?.user_id) throw new Error("Not authenticated");
      try {
        const playlist = await invoke<Playlist>("create_playlist", {
          title,
          description,
          accessType,
        });
        setUserPlaylists((prev) => [playlist, ...prev]);
        invalidateCache("user-playlists");
        return playlist;
      } catch (error: any) {
        console.error("Failed to create playlist:", error);
        throw error;
      }
    },
    [authTokens?.user_id, setUserPlaylists],
  );

  const updatePlaylist = useCallback(
    async (
      playlistId: string,
      title: string,
      description: string,
      accessType: string,
    ): Promise<Playlist> => {
      try {
        // Behind the playlist's other writes; its tracks stay as they are.
        let updated!: Playlist;
        await queuePlaylistEdit(
          playlistId,
          async () => {
            updated = await invoke<Playlist>("update_playlist", {
              playlistId,
              title,
              description,
              accessType,
            });
          },
          { details: true },
        );
        // Merge only defined fields from the response to avoid overwriting
        // existing data (image, numberOfTracks) with undefined from 204 response
        const merged = { ...updated };
        Object.keys(merged).forEach((k) => {
          if ((merged as any)[k] === undefined || (merged as any)[k] === null) {
            delete (merged as any)[k];
          }
        });
        setUserPlaylists((prev) =>
          prev.map((p) => (p.uuid === playlistId ? { ...p, ...merged } : p)),
        );
        // Update optimistic sidebar atom so infinite-scroll items reflect the change
        setUpdatedPlaylists((prev) => {
          const next = new Map(prev);
          next.set(playlistId, { ...next.get(playlistId), title, description });
          return next;
        });
        invalidateCache("user-playlists");
        return updated;
      } catch (error: any) {
        console.error("Failed to update playlist:", error);
        throw error;
      }
    },
    [setUserPlaylists, setUpdatedPlaylists],
  );

  // Background re-fetch user playlists to pick up server-side changes (image, exact count)
  const refreshUserPlaylists = useCallback(() => {
    getPlaylistFolders("root", 0, 50)
      .then((res) => {
        const normalized = normalizePlaylistFolders(res);
        const freshPlaylists = normalized.items
          .filter(
            (i): i is Extract<PlaylistOrFolder, { kind: "playlist" }> =>
              i.kind === "playlist",
          )
          .map((i) => i.data);
        if (!freshPlaylists.length) return;
        setUserPlaylists((prev) => {
          if (prev.length === 0) return freshPlaylists;
          const freshUuids = new Set(freshPlaylists.map((p) => p.uuid));
          const retained = prev.filter((p) => !freshUuids.has(p.uuid));
          return [...freshPlaylists, ...retained];
        });
        // Also update optimistic sidebar entries with fresh data (image, count)
        const freshMap = new Map(freshPlaylists.map((p) => [p.uuid, p]));
        setUpdatedPlaylists((prev) => {
          let next = prev;
          for (const [uuid, edited] of prev) {
            const image = freshMap.get(uuid)?.image;
            if (!edited.image || !image || image === edited.image) continue;
            if (next === prev) next = new Map(prev);
            next.set(uuid, { ...edited, image });
          }
          return next;
        });
        setAddedToFolder((prev) => {
          const rootList = prev.get("root");
          if (!rootList?.length) return prev;
          let changed = false;
          const updated = rootList.map((entry) => {
            if (entry.kind !== "playlist") return entry;
            const fresh = freshMap.get(entry.data.uuid);
            if (
              fresh &&
              (fresh.image !== entry.data.image ||
                fresh.numberOfTracks !== entry.data.numberOfTracks)
            ) {
              changed = true;
              return { ...entry, data: { ...entry.data, ...fresh } };
            }
            return entry;
          });
          if (!changed) return prev;
          const next = new Map(prev);
          next.set("root", updated);
          return next;
        });
      })
      .catch(() => {});
  }, [setUserPlaylists, setAddedToFolder, setUpdatedPlaylists]);

  /** Uploads a new cover, or goes back to the automatic one on null. */
  const updatePlaylistCover = useCallback(
    async (playlistId: string, imageB64: string | null): Promise<void> => {
      let image: string | null = null;
      try {
        await queuePlaylistEdit(
          playlistId,
          async () => {
            image = await setPlaylistCover(playlistId, imageB64);
          },
          { details: true },
        );
      } catch (error) {
        console.error("Failed to update playlist cover:", error);
        throw error;
      } finally {
        invalidateCache("user-playlists");
      }
      if (!image) {
        // Saved, but the new cover wasn't being served yet.
        setTimeout(refreshUserPlaylists, 3000);
        return;
      }
      const cover: string = image;
      const withCover = (prev: Playlist[]) =>
        prev.map((p) =>
          p.uuid === playlistId
            ? { ...p, image: cover, squareImage: cover }
            : p,
        );
      setUserPlaylists(withCover);
      setAllPlaylists(withCover);
      setUpdatedPlaylists((prev) =>
        new Map(prev).set(playlistId, {
          ...prev.get(playlistId),
          image: cover,
        }),
      );
    },
    [
      refreshUserPlaylists,
      setAllPlaylists,
      setUpdatedPlaylists,
      setUserPlaylists,
    ],
  );

  const updatePlaylistTrackCount = useCallback(
    (playlistId: string, delta: number) => {
      setUserPlaylists((prev) =>
        prev.map((p) =>
          p.uuid === playlistId
            ? {
                ...p,
                numberOfTracks: Math.max(0, (p.numberOfTracks ?? 0) + delta),
              }
            : p,
        ),
      );
      invalidateCache("user-playlists");
    },
    [setUserPlaylists],
  );

  const addTrackToPlaylist = useCallback(
    async (playlistId: string, trackId: number): Promise<void> => {
      updatePlaylistTrackCount(playlistId, 1);
      try {
        await queuePlaylistEdit(playlistId, async () => {
          await invoke("add_track_to_playlist", { playlistId, trackId });
        });
        invalidateCache(`playlist:${playlistId}`);
        invalidateCache(`playlist-page:${playlistId}`);
        refreshUserPlaylists();
      } catch (error: any) {
        updatePlaylistTrackCount(playlistId, -1);
        console.error("Failed to add track to playlist:", error);
        throw error;
      }
    },
    [updatePlaylistTrackCount, refreshUserPlaylists],
  );

  /** Queued behind the playlist's other writes. Resolves false when a
   *  `positional` removal was dropped because an earlier write failed. */
  const removeTrackFromPlaylist = useCallback(
    async (
      playlistId: string,
      track: Track,
      opts: { positional?: boolean } = {},
    ): Promise<boolean> => {
      // By the entry's own id, so sorting, filtering or a second copy of the
      // same song can't point it at another entry.
      if (!track.itemUuid) throw new Error("Playlist entry has no id");
      const itemId = track.itemUuid;
      updatePlaylistTrackCount(playlistId, -1);
      let sent = false;
      try {
        sent = await queuePlaylistEdit(
          playlistId,
          async () => {
            await invoke("remove_track_from_playlist", {
              playlistId,
              entry: { trackId: track.id, itemId, itemType: track.itemType },
            });
          },
          opts,
        );
      } catch (error: any) {
        console.error("Failed to remove track from playlist:", error);
        throw error;
      } finally {
        if (!sent) updatePlaylistTrackCount(playlistId, 1);
      }
      if (sent) {
        invalidateCache(`playlist:${playlistId}`);
        invalidateCache(`playlist-page:${playlistId}`);
        refreshUserPlaylists();
      }
      return sent;
    },
    [updatePlaylistTrackCount, refreshUserPlaylists],
  );

  /** Removes the entries by their own ids, in one queued write. Resolves with
   *  what was removed; throws a PlaylistEditError (with what landed) when the
   *  server stopped part-way or refused. */
  const removePlaylistEntries = useCallback(
    async (playlistId: string, tracks: Track[]): Promise<RemovedEntry[]> => {
      // Positions are left to the backend, which finds them in one snapshot
      // and skips entries that are gone.
      const entries = tracks.map((t) => {
        if (!t.itemUuid) throw new Error("Playlist entry has no id");
        return {
          trackId: t.id,
          itemId: t.itemUuid,
          itemType: t.itemType,
          addedAt: t.dateAdded,
        };
      });
      updatePlaylistTrackCount(playlistId, -entries.length);
      let removed: RemovedEntry[] = [];
      try {
        await queuePlaylistEdit(playlistId, async () => {
          const outcome = await invoke<RemoveOutcome>(
            "remove_playlist_entries",
            { playlistId, entries },
          );
          removed = outcome.removed;
          if (outcome.error)
            throw new PlaylistEditError(removed, outcome.error);
        });
      } catch (error) {
        console.error("Failed to remove playlist entries:", error);
        throw error instanceof PlaylistEditError
          ? error
          : new PlaylistEditError(removed, error);
      } finally {
        if (removed.length !== entries.length) {
          updatePlaylistTrackCount(playlistId, entries.length - removed.length);
        }
        invalidateCache(`playlist:${playlistId}`);
        invalidateCache(`playlist-page:${playlistId}`);
        refreshUserPlaylists();
      }
      return removed;
    },
    [updatePlaylistTrackCount, refreshUserPlaylists],
  );

  /** Puts removed entries back at their old positions, in one queued write. */
  const restorePlaylistEntries = useCallback(
    async (playlistId: string, removed: RemovedEntry[]): Promise<void> => {
      if (removed.length === 0) return;
      let restored = 0;
      try {
        await queuePlaylistEdit(playlistId, async () => {
          const outcome = await invoke<RestoreOutcome>(
            "restore_playlist_entries",
            { playlistId, removed },
          );
          restored = outcome.restored;
          if (outcome.error) throw new PlaylistEditError([], outcome.error);
        });
      } catch (error) {
        console.error("Failed to restore playlist entries:", error);
        throw error;
      } finally {
        if (restored > 0) updatePlaylistTrackCount(playlistId, restored);
        invalidateCache(`playlist:${playlistId}`);
        invalidateCache(`playlist-page:${playlistId}`);
        refreshUserPlaylists();
      }
    },
    [updatePlaylistTrackCount, refreshUserPlaylists],
  );

  /** Moves entries by their own ids, step by step, in one queued write.
   *  Throws a PlaylistEditError when the server refused part-way or the
   *  write was dropped because an earlier one failed. */
  const movePlaylistEntries = useCallback(
    async (playlistId: string, steps: PlaylistMoveStep[]): Promise<void> => {
      // Each entry moves once, with the first step that names it.
      const seen = new Set<string>();
      const payload = steps
        .map((step) => ({
          entries: step.tracks.flatMap((t) => {
            if (!t.itemUuid) throw new Error("Playlist entry has no id");
            if (seen.has(t.itemUuid)) return [];
            seen.add(t.itemUuid);
            return [
              { trackId: t.id, itemId: t.itemUuid, itemType: t.itemType },
            ];
          }),
          positionBefore: step.before,
        }))
        .filter((step) => step.entries.length > 0);
      try {
        const sent = await queuePlaylistEdit(
          playlistId,
          async () => {
            const outcome = await invoke<MoveOutcome>("move_playlist_entries", {
              playlistId,
              steps: payload,
            });
            if (outcome.error) throw new PlaylistEditError([], outcome.error);
          },
          { positional: true },
        );
        if (!sent) throw new PlaylistEditError([], "dropped");
      } catch (error) {
        console.error("Failed to move playlist entries:", error);
        throw error instanceof PlaylistEditError
          ? error
          : new PlaylistEditError([], error);
      } finally {
        invalidateCache(`playlist:${playlistId}`);
        invalidateCache(`playlist-page:${playlistId}`);
      }
    },
    [],
  );

  const deletePlaylist = useCallback(
    async (playlistId: string): Promise<void> => {
      if (!authTokens?.user_id) throw new Error("Not authenticated");
      let removed: Playlist | undefined;
      setUserPlaylists((prev) => {
        removed = prev.find((p) => p.uuid === playlistId);
        return prev.filter((p) => p.uuid !== playlistId);
      });
      setDeletedPlaylistIds((prev: Set<string>) =>
        new Set(prev).add(playlistId),
      );
      try {
        await invoke("delete_playlist", {
          userId: authTokens.user_id,
          playlistId,
        });
        invalidateCache(`playlist:${playlistId}`);
        invalidateCache(`playlist-page:${playlistId}`);
        invalidateCache("user-playlists");
      } catch (error: any) {
        if (removed) {
          setUserPlaylists((prev) => [removed!, ...prev]);
        }
        setDeletedPlaylistIds((prev: Set<string>) => {
          const next = new Set(prev);
          next.delete(playlistId);
          return next;
        });
        console.error("Failed to delete playlist:", error);
        throw error;
      }
    },
    [authTokens?.user_id, setUserPlaylists, setDeletedPlaylistIds],
  );

  /** Resolves with the ids actually added (under "SKIP", duplicates are left out). */
  const addTracksToPlaylist = useCallback(
    async (
      playlistId: string,
      trackIds: number[],
      onDupes: OnDupes = "SKIP",
    ): Promise<number[]> => {
      try {
        let added: number[] = [];
        await queuePlaylistEdit(playlistId, async () => {
          added = await invoke<number[]>("add_tracks_to_playlist", {
            playlistId,
            trackIds,
            onDupes,
          });
        });
        if (added.length > 0) {
          updatePlaylistTrackCount(playlistId, added.length);
        }
        invalidateCache(`playlist:${playlistId}`);
        invalidateCache(`playlist-page:${playlistId}`);
        invalidateCache("user-playlists");
        refreshUserPlaylists();
        // Delayed refresh to pick up cover art generated server-side
        setTimeout(() => {
          invalidateCache("user-playlists");
          refreshUserPlaylists();
        }, 3000);
        return added;
      } catch (error: any) {
        console.error("Failed to add tracks to playlist:", error);
        throw error;
      }
    },
    [updatePlaylistTrackCount, refreshUserPlaylists],
  );

  return {
    userPlaylists,
    createPlaylist,
    updatePlaylist,
    updatePlaylistCover,
    deletePlaylist,
    addTrackToPlaylist,
    removeTrackFromPlaylist,
    removePlaylistEntries,
    restorePlaylistEntries,
    movePlaylistEntries,
    addTracksToPlaylist,
  };
}
