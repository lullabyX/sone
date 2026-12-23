import {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { useAtomValue, useSetAtom, useStore } from "jotai";
import {
  Album,
  Bookmark,
  Check,
  ChevronRight,
  FolderInput,
  FolderOpen,
  Globe,
  Heart,
  History,
  ListEnd,
  ListPlus,
  ListStart,
  Loader2,
  Lock,
  Play,
  Radio,
  Search,
  User,
  Pencil,
  Plus,
  Trash2,
  Share,
  Users,
  X,
} from "lucide-react";
import TidalImage from "../TidalImage";
import {
  fetchMediaTracks,
  getAllPlaylists,
  getPlaylistDetails,
  getTrack,
  getTrackCredits,
} from "../../api/tidal";
import { authTokensAtom } from "../../atoms/auth";
import {
  favoriteAlbumIdsAtom,
  favoriteMixIdsAtom,
  favoritePlaylistUuidsAtom,
  favoriteTrackIdsAtom,
  favoriteVideoIdsAtom,
  followedArtistIdsAtom,
} from "../../atoms/favorites";
import {
  allFoldersAtom,
  allFoldersFetchedAtom,
  allPlaylistsAtom,
} from "../../atoms/playlists";
import { saveForLaterKeysAtom } from "../../atoms/saveForLater";
import { useToast } from "../../contexts/ToastContext";
import { useFavorites } from "../../hooks/useFavorites";
import { getRecentFolderIds, useFolders } from "../../hooks/useFolders";
import { usePlaybackActions } from "../../hooks/usePlaybackActions";
import { useSaveForLater } from "../../hooks/useSaveForLater";
import {
  getRecentPlaylistIds,
  pushRecentPlaylistId,
  usePlaylists,
} from "../../hooks/usePlaylists";
import {
  refForMedia,
  refForTrack,
  saveForLaterKey,
  type SaveForLaterRef,
} from "../../lib/saveForLater";
import { focusElement, focusFirstIn } from "../../lib/spatialNav";
import type { Folder, MediaItemType, Playlist, Track } from "../../types";
import { getTidalImageUrl } from "../../types";
import {
  getShareUrl,
  getTrackArtistDisplay,
  getTrackShareUrl,
  getVideoShareUrl,
  trackCoverId,
} from "../../utils/itemHelpers";
import { fetchAllFolders, recordFolderCreated } from "./tvFolders";
import { actionForMedia, type TvView } from "./tvItems";
import {
  confirmMenu,
  TONE_DOT,
  type TvCableState,
  type TvMenuItem,
  type TvMenuSpec,
  type TvMenuTone,
  type TvMenuVerdict,
  shareMenu,
} from "./tvMenu";
import { menuLabel as label, useTvPlaylistAdd } from "./tvPlaylistAdd";
import i18n from "../../i18n";
import { playlistSettled } from "../../lib/playlistEdits";
import { radioTitle } from "../../lib/radioLabel";
import { sourceLabel } from "../../lib/sourceLabel";
import {
  runAll,
  trackSource,
  uniqueItems,
} from "../../hooks/useSelectionActions";
import type { TvPromptRequest } from "./TvPrompt";
import { TvQrCode } from "./TvQrCode";
import { useTvPlayback } from "./useTvPlayback";

export interface TvMenuHostHandle {
  open: (spec: TvMenuSpec) => void;
  isOpen: () => boolean;
  /** Back inside the menu: leaves a submenu, or closes the menu. */
  back: () => void;
  /** Closes the whole menu, submenus included. */
  close: () => void;
  trackMenu: (track: Track, extra?: TvMenuItem[]) => TvMenuSpec;
  tracksMenu: (tracks: Track[], extra?: TvMenuItem[]) => TvMenuSpec;
  mediaMenu: (
    item: MediaItemType,
    onItsPage?: boolean,
    context?: { folderId?: string; creatorId?: number },
  ) => TvMenuSpec;
}

/** What "Add to playlist" adds; each call toasts its own outcome. */
interface PlaylistTarget {
  subtitle: string;
  addTo: (p: Playlist) => Promise<void>;
  addToNew: (created: Playlist, title: string) => Promise<void>;
}

/** A playlist's visibility, to send back unchanged with an edit. */
const accessOf = (p: Playlist) =>
  p.accessType ?? (p.sharingLevel === "PUBLIC" ? "PUBLIC" : "UNLISTED");

const PLAYLISTS_PAGE = 500;
/** The slide-out in tv.css (`tv-menu-out`). */
const MENU_SLIDE_MS = 180;

/** All the user's playlists, page by page as AddToPlaylistMenu loads them. */
async function fetchAllPlaylists(userId: number): Promise<Playlist[]> {
  const first = await getAllPlaylists(userId, 0, PLAYLISTS_PAGE);
  const rest = [];
  for (
    let offset = PLAYLISTS_PAGE;
    offset < (first.totalNumberOfItems ?? 0);
    offset += PLAYLISTS_PAGE
  ) {
    rest.push(getAllPlaylists(userId, offset, PLAYLISTS_PAGE));
  }
  const pages = await Promise.all(rest);
  return first.items.concat(...pages.map((p) => p.items));
}

/** Names in folder toasts, cut at 25 characters as the desktop does. */
const shortName = (text: string) =>
  text.length > 25 ? `${text.slice(0, 23)}…` : text;

/**
 * Owns the action menu (the TV stand-in for the desktop right-click menu):
 * its builders for tracks and media cards, and the panel itself. Kept in its
 * own component so favorite changes re-render only this, not every screen.
 */
const TvMenuHost = forwardRef<
  TvMenuHostHandle,
  {
    onNavigate: (view: TvView) => void;
    onPlayed: () => void;
    /** Ask for a name with the on-screen keyboard (null: cancelled). */
    onPrompt: (request: TvPromptRequest) => Promise<string | null>;
    /** A playlist was deleted (close its page if it is open). */
    onPlaylistDeleted: (uuid: string) => void;
  }
>(function TvMenuHost(
  { onNavigate, onPlayed, onPrompt, onPlaylistDeleted },
  ref,
) {
  const store = useStore();
  const { showToast } = useToast();
  const { addToQueue, playNextInQueue } = usePlaybackActions();
  const { playMedia } = useTvPlayback(onPlayed);
  const fav = useFavorites();
  const { save, unsave } = useSaveForLater();
  const {
    createPlaylist,
    updatePlaylist,
    deletePlaylist,
    addTracksToPlaylist,
  } = usePlaylists();
  // Queued behind the playlist's other writes; its rows stay as they are.
  const editPlaylist = updatePlaylist;
  const { createFolder, movePlaylistTo } = useFolders();
  const userId = useAtomValue(authTokensAtom)?.user_id;
  const setAllPlaylists = useSetAtom(allPlaylistsAtom);

  const [stack, setStack] = useState<TvMenuSpec[]>([]);
  const [loadingFor, setLoadingFor] = useState<TvMenuSpec | null>(null);
  const stackRef = useRef(stack);
  useLayoutEffect(() => {
    stackRef.current = stack;
  }, [stack]);
  const panelRef = useRef<HTMLDivElement>(null);
  const returnFocus = useRef<HTMLElement | null>(null);

  // A closed menu stays drawn while it slides out, inert and no longer a
  // layer (keys and focus are the screen's again at once).
  const [leaving, setLeaving] = useState<TvMenuSpec | null>(null);
  const lastSpec = useRef<TvMenuSpec | null>(null);
  useLayoutEffect(() => {
    const top = stack[stack.length - 1];
    if (top) {
      lastSpec.current = top;
      setLeaving(null);
      return;
    }
    if (!lastSpec.current) return;
    setLeaving(lastSpec.current);
    lastSpec.current = null;
    const timer = window.setTimeout(() => setLeaving(null), MENU_SLIDE_MS);
    return () => window.clearTimeout(timer);
  }, [stack]);

  // Per menu on the stack, the index of its entry that opened the next one.
  const openers = useRef<number[]>([]);
  const shownDepth = useRef(0);

  const close = useCallback(() => setStack([]), []);
  const openMenu = useCallback((spec: TvMenuSpec) => {
    if (stackRef.current.length === 0) {
      const active = document.activeElement;
      returnFocus.current = active instanceof HTMLElement ? active : null;
    }
    openers.current = [];
    setStack([spec]);
  }, []);
  const { addToPlaylist, addOrOffer } = useTvPlaylistAdd(openMenu);

  // A polled menu is replaced by its next version while it is on top.
  const replacing = useRef(false);
  const top = stack[stack.length - 1];
  useEffect(() => {
    const poll = top?.poll;
    if (!poll) return;
    let live = true;
    const timer = window.setInterval(() => {
      void poll
        .next()
        .then((next) => {
          if (!live || stackRef.current[stackRef.current.length - 1] !== top)
            return;
          replacing.current = true;
          setStack((s) => [...s.slice(0, -1), next]);
        })
        .catch(() => {});
    }, poll.everyMs);
    return () => {
      live = false;
      window.clearInterval(timer);
    };
  }, [top]);

  // Focus the first entry whenever a (sub)menu opens, and the entry that
  // opened a submenu when Back leaves it; give focus back to where it was
  // when the menu closes. A polled menu's new version keeps focus as it is.
  useLayoutEffect(() => {
    if (replacing.current) {
      replacing.current = false;
      return;
    }
    const left = stack.length < shownDepth.current;
    shownDepth.current = stack.length;
    if (stack.length > 0) {
      const panel = panelRef.current;
      if (!panel) return;
      const at = left ? openers.current[stack.length - 1] : undefined;
      const entry =
        at === undefined
          ? undefined
          : panel.querySelectorAll<HTMLElement>("[role='menuitem']")[at];
      if (entry) focusElement(entry);
      // A menu with nothing to choose (the Signal path) holds focus itself,
      // so OK can't press what is behind it.
      else if (!focusFirstIn(panel)) panel.focus();
    } else if (returnFocus.current) {
      const el = returnFocus.current;
      returnFocus.current = null;
      if (el.isConnected) focusElement(el);
    }
  }, [stack]);

  const folderMenu = useCallback(
    async (
      item: Extract<MediaItemType, { type: "playlist" }>,
      sourceFolderId?: string,
    ): Promise<TvMenuSpec> => {
      let folders = store.get(allFoldersAtom);
      if (!store.get(allFoldersFetchedAtom)) {
        folders = await fetchAllFolders();
        store.set(allFoldersAtom, folders);
        store.set(allFoldersFetchedAtom, true);
      }
      const recent = getRecentFolderIds()
        .map((id) => folders.find((f) => f.id === id))
        .filter((f): f is Folder => !!f);
      const rest = folders.filter((f) => !recent.includes(f));
      const playlistLabel = shortName(item.title);
      const moveTo = (targetFolderId: string, done: string) => async () => {
        try {
          await movePlaylistTo({
            playlistUuid: item.uuid,
            targetFolderId,
            sourceFolderId,
            playlistSnapshot: {
              title: item.title,
              image: item.image,
              creatorName: item.creatorName,
            },
          });
          showToast(done);
        } catch (err) {
          console.error("[TvMenuHost] failed to move playlist:", err);
          showToast(i18n.t("menus:folderPicker.moveFailed"), "error");
        }
      };
      const items: TvMenuItem[] = [];
      if (sourceFolderId && sourceFolderId !== "root") {
        items.push({
          label: i18n.t("tv:folderPicker.topLevel"),
          icon: FolderInput,
          onSelect: moveTo(
            "root",
            i18n.t("menus:folderPicker.movedToPlaylists", {
              playlist: playlistLabel,
            }),
          ),
        });
      }
      for (const folder of [...recent, ...rest]) {
        items.push({
          label: folder.name,
          icon: FolderOpen,
          onSelect: moveTo(
            folder.id,
            i18n.t("menus:folderPicker.movedToFolder", {
              playlist: playlistLabel,
              folder: shortName(folder.name),
            }),
          ),
        });
      }
      items.push({
        label: i18n.t("tv:folderPicker.new"),
        icon: Plus,
        onSelect: async () => {
          const name = await onPrompt({
            title: i18n.t("tv:folderPicker.newTitle"),
            confirm: i18n.t("tv:folderPicker.createAndMove"),
          });
          if (!name) return;
          try {
            const result = await createFolder(
              name,
              "root",
              `trn:playlist:${item.uuid}`,
            );
            recordFolderCreated(store, {
              folderId: result?.id ?? `optimistic-${Date.now()}`,
              name,
              playlistUuid: item.uuid,
              sourceFolderId,
            });
            showToast(
              i18n.t("menus:folderPicker.movedToFolder", {
                playlist: playlistLabel,
                folder: shortName(name),
              }),
            );
          } catch (err) {
            console.error("[TvMenuHost] failed to create folder:", err);
            showToast(i18n.t("menus:folder.createFailed"), "error");
          }
        },
      });
      return {
        title: i18n.t("common:moveToFolder"),
        subtitle: item.title,
        items,
      };
    },
    [store, movePlaylistTo, createFolder, onPrompt, showToast],
  );

  // The user's playlists, for "Add to playlist" and for which playlists are
  // their own (Edit details, Delete). Loaded once; a failed load is tried
  // again the next time a menu needs them. Resolves whether they loaded.
  const playlistsLoad = useRef<{
    done: boolean;
    running: Promise<boolean> | null;
  }>({ done: false, running: null });
  const loadPlaylists = useCallback((): Promise<boolean> => {
    const s = playlistsLoad.current;
    if (s.done) return Promise.resolve(true);
    if (userId == null) return Promise.resolve(false);
    if (!s.running) {
      s.running = fetchAllPlaylists(userId)
        .then(
          (all) => {
            setAllPlaylists(all);
            s.done = true;
            return true;
          },
          () => false,
        )
        .finally(() => {
          s.running = null;
        });
    }
    return s.running;
  }, [userId, setAllPlaylists]);

  /** The user's playlists to add to; `target` adds and toasts. */
  const playlistPicker = useCallback(
    async (target: PlaylistTarget): Promise<TvMenuSpec> => {
      const loaded = await loadPlaylists();
      const playlists = store.get(allPlaylistsAtom);
      if (!loaded && playlists.length === 0) {
        throw new Error("Couldn't load your playlists");
      }
      // Only playlists the user can edit; the ones last added to (here or
      // on the desktop) first.
      const own = playlists.filter(
        (p) => p.creator?.id == null || p.creator.id === userId,
      );
      const recent = getRecentPlaylistIds()
        .map((id) => own.find((p) => p.uuid === id))
        .filter((p): p is Playlist => !!p);
      const ordered = [...recent, ...own.filter((p) => !recent.includes(p))];
      const entry = (p: Playlist): TvMenuItem => ({
        label: p.title,
        icon: recent.includes(p) ? History : ListPlus,
        onSelect: () => target.addTo(p),
      });
      const newPlaylist: TvMenuItem = {
        label: i18n.t("tv:playlistPicker.new"),
        icon: Plus,
        onSelect: async () => {
          const title = await onPrompt({
            title: i18n.t("tv:playlistPicker.newTitle"),
            confirm: i18n.t("tv:playlistPicker.continue"),
          });
          if (!title) return;
          const create = async (accessType: string) => {
            let created: Playlist;
            try {
              created = await createPlaylist(title, "", accessType);
            } catch {
              showToast(i18n.t("tv:playlistPicker.createFailed"), "error");
              return;
            }
            setAllPlaylists((prev) => [created, ...prev]);
            pushRecentPlaylistId(created.uuid);
            await target.addToNew(created, title);
          };
          // Back here cancels: nothing is created.
          openMenu({
            title: i18n.t("tv:playlistPicker.newTitle"),
            subtitle: label(title),
            items: [
              {
                label: i18n.t("tv:playlistPicker.private"),
                icon: Lock,
                onSelect: () => create("UNLISTED"),
              },
              {
                label: i18n.t("tv:playlistPicker.public"),
                icon: Globe,
                onSelect: () => create("PUBLIC"),
              },
            ],
          });
        },
      };
      const search: TvMenuItem = {
        label: i18n.t("tv:playlistPicker.search"),
        icon: Search,
        ask: {
          prompt: {
            title: i18n.t("tv:playlistPicker.searchTitle"),
            confirm: i18n.t("common:search"),
            placeholder: i18n.t("tv:playlistPicker.searchHint"),
          },
          submenu: (text) => {
            const q = text.toLowerCase();
            const found = ordered.filter((p) =>
              p.title.toLowerCase().includes(q),
            );
            return {
              title: i18n.t("tv:playlistPicker.matching", {
                query: label(text),
              }),
              subtitle: target.subtitle,
              items:
                found.length > 0
                  ? found.map(entry)
                  : [
                      {
                        label: i18n.t("tv:playlistPicker.noMatches", {
                          query: label(text),
                        }),
                      },
                    ],
            };
          },
        },
      };
      return {
        title: i18n.t("common:addToPlaylist"),
        subtitle: target.subtitle,
        items: [
          newPlaylist,
          ...(ordered.length > 0
            ? [search, ...ordered.map(entry)]
            : [{ label: i18n.t("tv:playlistPicker.empty") }]),
        ],
      };
    },
    [
      store,
      userId,
      loadPlaylists,
      setAllPlaylists,
      createPlaylist,
      onPrompt,
      openMenu,
      showToast,
    ],
  );

  const playlistMenu = useCallback(
    (track: Track) =>
      playlistPicker({
        subtitle: track.title,
        addTo: async (p) => {
          try {
            if (await addOrOffer(p, track)) {
              showToast(
                i18n.t("menus:playlistPicker.addedTo", {
                  playlist: label(p.title),
                }),
              );
            }
            pushRecentPlaylistId(p.uuid);
          } catch {
            showToast(i18n.t("tv:playlistPicker.addFailed"), "error");
          }
        },
        addToNew: async (created, title) => {
          try {
            await addToPlaylist(created.uuid, track.id);
            showToast(
              i18n.t("tv:playlistPicker.addedToNew", {
                playlist: label(title),
              }),
            );
          } catch {
            showToast(
              i18n.t("tv:playlistPicker.createdWithoutTrack", {
                playlist: label(title),
              }),
              "error",
            );
          }
        },
      }),
    [playlistPicker, addOrOffer, addToPlaylist, showToast],
  );

  /** Several songs at once: each once, and the ones already there skipped. */
  const playlistMenuForAll = useCallback(
    (tracks: Track[], subtitle: string) => {
      const ids = [...new Set(tracks.map((t) => t.id))];
      return playlistPicker({
        subtitle,
        addTo: async (p) => {
          try {
            const added = await addTracksToPlaylist(p.uuid, ids, "SKIP");
            pushRecentPlaylistId(p.uuid);
            const count = added.length;
            const skipped = ids.length - count;
            const playlist = label(p.title);
            showToast(
              count === 0
                ? i18n.t("menus:playlistPicker.alreadyIn", { playlist })
                : skipped > 0
                  ? i18n.t("tv:playlistPicker.addedSomeSongs", {
                      count,
                      playlist,
                      alreadyThere: i18n.t("tv:playlistPicker.alreadyThere", {
                        count: skipped,
                      }),
                    })
                  : i18n.t("tv:playlistPicker.addedSongs", { count, playlist }),
            );
          } catch {
            showToast(i18n.t("tv:playlistPicker.addFailed"), "error");
          }
        },
        addToNew: async (created, title) => {
          try {
            const added = await addTracksToPlaylist(created.uuid, ids, "SKIP");
            showToast(
              i18n.t("tv:playlistPicker.addedSongsToNew", {
                count: added.length,
                playlist: label(title),
              }),
            );
          } catch {
            showToast(
              i18n.t("tv:playlistPicker.createdWithoutSongs", {
                playlist: label(title),
              }),
              "error",
            );
          }
        },
      });
    },
    [playlistPicker, addTracksToPlaylist, showToast],
  );

  const saveForLaterItem = useCallback(
    (target: SaveForLaterRef, title: string): TvMenuItem => {
      const saved =
        store.get(saveForLaterKeysAtom)?.has(saveForLaterKey(target)) ?? false;
      return {
        label: saved
          ? i18n.t("common:saveForLater.remove")
          : i18n.t("common:saveForLater.add"),
        icon: Bookmark,
        checked: saved,
        onSelect: async () => {
          try {
            if (saved) {
              await unsave(target);
              showToast(
                i18n.t("common:saveForLater.removed", { title: label(title) }),
              );
            } else {
              await save(target);
              showToast(
                i18n.t("common:saveForLater.saved", { title: label(title) }),
              );
            }
          } catch {
            showToast(i18n.t("common:saveForLater.failed"), "error");
          }
        },
      };
    },
    [store, save, unsave, showToast],
  );

  const trackMenu = useCallback(
    (track: Track, extra: TvMenuItem[] = []): TvMenuSpec => {
      const isVideo = track.itemType === "video";
      const liked = store
        .get(isVideo ? favoriteVideoIdsAtom : favoriteTrackIdsAtom)
        .has(track.id);
      const source = track.album
        ? {
            type: "album" as const,
            id: track.album.id,
            name: track.album.title,
            image: track.album.cover,
          }
        : undefined;
      const artists = (
        track.artists?.length ? track.artists : [track.artist]
      ).filter(
        (a, i, all): a is NonNullable<Track["artist"]> =>
          !!a && all.findIndex((b) => b?.id === a.id) === i,
      );
      const items: TvMenuItem[] = [
        {
          label: i18n.t("common:playNext"),
          icon: ListStart,
          onSelect: () => {
            playNextInQueue(track, source);
            showToast(
              i18n.t("menus:willPlayNext", { title: label(track.title) }),
            );
          },
        },
        {
          label: i18n.t("common:addToQueue"),
          icon: ListEnd,
          onSelect: () => {
            addToQueue(track, source);
            showToast(
              i18n.t("common:addedToQueue", { title: label(track.title) }),
            );
          },
        },
      ];
      if (isVideo) {
        items.push({
          label: liked
            ? i18n.t("tv:collection.remove")
            : i18n.t("tv:collection.add"),
          icon: Heart,
          checked: liked,
          onSelect: async () => {
            try {
              if (liked) await fav.removeFavoriteVideo(track.id);
              else await fav.addFavoriteVideo(track.id);
            } catch {
              showToast(i18n.t("tv:collection.updateFailed"), "error");
            }
          },
        });
        items.push(saveForLaterItem(refForTrack(track), track.title));
      } else {
        items.push(
          {
            label: i18n.t("common:addToPlaylist"),
            icon: ListPlus,
            submenu: () => playlistMenu(track),
          },
          {
            label: liked
              ? i18n.t("common:removeFromLovedTracks")
              : i18n.t("common:addToLovedTracks"),
            icon: Heart,
            checked: liked,
            onSelect: async () => {
              try {
                if (liked) await fav.removeFavoriteTrack(track.id);
                else await fav.addFavoriteTrack(track.id, track);
              } catch {
                showToast(i18n.t("tv:lovedTracksFailed"), "error");
              }
            },
          },
          saveForLaterItem(refForTrack(track), track.title),
          {
            label: i18n.t("tv:menu.trackRadio"),
            icon: Radio,
            onSelect: async () => {
              let mixId = track.mixes?.TRACK_MIX;
              if (!mixId) {
                mixId = await getTrack(track.id)
                  .then((d) => d.mixes?.TRACK_MIX)
                  .catch(() => undefined);
              }
              if (!mixId) {
                showToast(i18n.t("menus:track.radioUnavailable"), "info");
                return;
              }
              const artist = track.artists?.[0] ?? track.artist;
              const storedName = `${track.title} Radio`;
              onNavigate({
                type: "mix",
                mixId,
                title: storedName,
                mixType: "TRACK_MIX",
                radioOf: {
                  kind: "track",
                  name: track.title,
                  artistName: artist?.name,
                },
                artist: artist
                  ? { id: artist.id, name: artist.name }
                  : undefined,
              });
            },
          },
        );
        items.push({
          label: i18n.t("common:credits"),
          icon: Users,
          submenu: async () => {
            const credits = await getTrackCredits(track.id);
            return {
              title: i18n.t("common:credits"),
              subtitle: track.title,
              wide: true,
              // One line per role, e.g. "Producer: A, B"; for reading only.
              items:
                credits.length > 0
                  ? credits.map((c) => ({
                      label: `${c.creditType}: ${c.contributors
                        .map((p) => p.name)
                        .join(", ")}`,
                      multiline: true,
                    }))
                  : [
                      {
                        label: i18n.t("player:credits.empty"),
                        multiline: true,
                      },
                    ],
            };
          },
        });
        if (track.album?.id) {
          items.push({
            label: i18n.t("tv:menu.goToAlbum"),
            icon: Album,
            onSelect: () =>
              onNavigate({
                type: "album",
                id: track.album!.id,
                title: track.album!.title,
              }),
          });
        }
        const goTo = (a: { id: number; name: string }) => () =>
          onNavigate({ type: "artist", id: a.id, name: a.name });
        if (artists.length === 1) {
          items.push({
            label: i18n.t("tv:menu.goToArtist"),
            icon: User,
            onSelect: goTo(artists[0]),
          });
        } else if (artists.length > 1) {
          items.push({
            label: i18n.t("tv:menu.goToArtist"),
            icon: User,
            submenu: () => ({
              title: i18n.t("tv:menu.goToArtist"),
              subtitle: track.title,
              items: artists.map((a) => ({
                label: a.name,
                icon: User,
                onSelect: goTo(a),
              })),
            }),
          });
        }
      }
      items.push({
        label: i18n.t("common:share"),
        icon: Share,
        submenu: () =>
          shareMenu(
            isVideo ? getVideoShareUrl(track.id) : getTrackShareUrl(track.id),
            track.title,
          ),
      });
      return {
        title: track.title,
        subtitle: getTrackArtistDisplay(track),
        image: getTidalImageUrl(trackCoverId(track), 320),
        // Actions that depend on where the track is listed (remove it from
        // the queue or from this playlist) come last, away from the entry
        // that has focus when the menu opens.
        items: [...items, ...extra],
      };
    },
    [
      store,
      fav,
      addToQueue,
      playNextInQueue,
      playlistMenu,
      saveForLaterItem,
      showToast,
      onNavigate,
    ],
  );

  const tracksMenu = useCallback(
    (tracks: Track[], extra: TvMenuItem[] = []): TvMenuSpec => {
      const subtitle =
        tracks
          .slice(0, 3)
          .map((t) => t.title)
          .join(", ") + (tracks.length > 3 ? "…" : "");
      const isVideo = (t: Track) => t.itemType === "video";
      const loved = (t: Track) =>
        store
          .get(isVideo(t) ? favoriteVideoIdsAtom : favoriteTrackIdsAtom)
          .has(t.id);
      const unique = uniqueItems(tracks);
      const unlove = unique.length > 0 && unique.every(loved);
      return {
        title: i18n.t("common:count.songs", { count: tracks.length }),
        subtitle,
        items: [
          {
            label: i18n.t("common:playNext"),
            icon: ListStart,
            onSelect: () => {
              for (const t of [...tracks].reverse()) {
                playNextInQueue(t, trackSource(t));
              }
              showToast(
                i18n.t("menus:selection.willPlayNext", {
                  count: tracks.length,
                }),
              );
            },
          },
          {
            label: i18n.t("common:addToQueue"),
            icon: ListEnd,
            onSelect: () => {
              for (const t of tracks) addToQueue(t, trackSource(t));
              showToast(
                i18n.t("menus:selection.addedToQueue", {
                  count: tracks.length,
                }),
              );
            },
          },
          {
            label: i18n.t("common:addToPlaylist"),
            icon: ListPlus,
            submenu: () => playlistMenuForAll(tracks, subtitle),
          },
          {
            label: unlove
              ? i18n.t("common:removeFromLovedTracks")
              : i18n.t("common:addToLovedTracks"),
            icon: Heart,
            checked: unlove,
            onSelect: async () => {
              const targets = unlove ? unique : unique.filter((t) => !loved(t));
              const failed = await runAll(targets, (t) => {
                if (unlove) {
                  return isVideo(t)
                    ? fav.removeFavoriteVideo(t.id)
                    : fav.removeFavoriteTrack(t.id);
                }
                return isVideo(t)
                  ? fav.addFavoriteVideo(t.id)
                  : fav.addFavoriteTrack(t.id, t);
              });
              const done = targets.length - failed;
              if (failed > 0) {
                const count = targets.length;
                showToast(
                  unlove
                    ? i18n.t("menus:selection.unlovedSome", { done, count })
                    : i18n.t("menus:selection.lovedSome", { done, count }),
                  "error",
                );
              } else if (unlove) {
                showToast(i18n.t("menus:selection.unloved", { count: done }));
              } else {
                showToast(i18n.t("menus:selection.loved", { count: done }));
              }
            },
          },
          ...extra,
        ],
      };
    },
    [store, fav, addToQueue, playNextInQueue, playlistMenuForAll, showToast],
  );

  const mediaMenu = useCallback(
    (
      item: MediaItemType,
      onItsPage = false,
      context?: { folderId?: string; creatorId?: number },
    ): TvMenuSpec => {
      const name =
        item.type === "artist"
          ? sourceLabel(item)
          : item.type === "mix" && item.radioOf
            ? radioTitle(item.radioOf)
            : item.title;
      const open = actionForMedia(item);
      const withTracks = async (fn: (tracks: Track[]) => void, msg: string) => {
        try {
          const tracks = await fetchMediaTracks(item);
          if (tracks.length === 0) return;
          fn(tracks);
          showToast(msg);
        } catch {
          showToast(i18n.t("tv:menu.tracksLoadFailed"), "error");
        }
      };
      const items: TvMenuItem[] = [
        {
          label: i18n.t("common:play"),
          icon: Play,
          onSelect: () => void playMedia(item),
        },
      ];
      if (item.type !== "video") {
        items.push(
          {
            label: i18n.t("common:playNext"),
            icon: ListStart,
            onSelect: () =>
              withTracks(
                (tracks) => {
                  // Front of the queue in reverse, so the first plays first.
                  for (let i = tracks.length - 1; i >= 0; i--) {
                    playNextInQueue(tracks[i]);
                  }
                },
                i18n.t("menus:willPlayNext", { title: label(name) }),
              ),
          },
          {
            label: i18n.t("common:addToQueue"),
            icon: ListEnd,
            onSelect: () =>
              withTracks(
                (tracks) => tracks.forEach((t) => addToQueue(t)),
                i18n.t("common:addedToQueue", { title: label(name) }),
              ),
          },
        );
      }

      if (item.type === "playlist") {
        items.push({
          label: i18n.t("common:moveToFolder"),
          icon: FolderInput,
          submenu: () => folderMenu(item, context?.folderId),
        });
      }

      const toggle = (() => {
        switch (item.type) {
          case "album": {
            const on = store.get(favoriteAlbumIdsAtom).has(item.id);
            return {
              on,
              label: on
                ? i18n.t("tv:collection.remove")
                : i18n.t("tv:collection.add"),
              run: () =>
                on
                  ? fav.removeFavoriteAlbum(item.id)
                  : fav.addFavoriteAlbum(item.id, {
                      id: item.id,
                      title: item.title,
                      cover: item.cover,
                      artist: item.artistName
                        ? { id: 0, name: item.artistName }
                        : undefined,
                    }),
            };
          }
          case "playlist": {
            const on = store.get(favoritePlaylistUuidsAtom).has(item.uuid);
            return {
              on,
              label: on
                ? i18n.t("tv:collection.remove")
                : i18n.t("tv:collection.add"),
              run: () =>
                on
                  ? fav.removeFavoritePlaylist(item.uuid)
                  : fav.addFavoritePlaylist(item.uuid, {
                      uuid: item.uuid,
                      title: item.title,
                      squareImage: item.image,
                    }),
            };
          }
          case "mix": {
            const on = store.get(favoriteMixIdsAtom).has(item.mixId);
            return {
              on,
              label: on
                ? i18n.t("tv:collection.remove")
                : i18n.t("tv:collection.add"),
              run: () =>
                on
                  ? fav.removeFavoriteMix(item.mixId)
                  : fav.addFavoriteMix(item.mixId, {
                      id: item.mixId,
                      title: item.title,
                      subTitle: item.subtitle || "",
                      images: item.image
                        ? {
                            SMALL: { url: item.image },
                            MEDIUM: { url: item.image },
                          }
                        : undefined,
                    }),
            };
          }
          case "video": {
            const on = store.get(favoriteVideoIdsAtom).has(item.id);
            return {
              on,
              label: on
                ? i18n.t("tv:collection.remove")
                : i18n.t("tv:collection.add"),
              run: () =>
                on
                  ? fav.removeFavoriteVideo(item.id)
                  : fav.addFavoriteVideo(item.id),
            };
          }
          case "artist": {
            const on = store.get(followedArtistIdsAtom).has(item.id);
            return {
              on,
              label: on ? i18n.t("tv:menu.unfollow") : i18n.t("common:follow"),
              run: () =>
                on ? fav.unfollowArtist(item.id) : fav.followArtist(item.id),
            };
          }
        }
      })();
      items.push({
        label: toggle.label,
        icon: Heart,
        checked: toggle.on,
        onSelect: async () => {
          try {
            await toggle.run();
          } catch {
            showToast(i18n.t("tv:collection.updateFailed"), "error");
          }
        },
      });
      const saveRef = refForMedia(item);
      if (saveRef) items.push(saveForLaterItem(saveRef, name));
      items.push({
        label: i18n.t("common:share"),
        icon: Share,
        submenu: () => shareMenu(getShareUrl(item), name),
      });
      // The user's own playlists can be edited and deleted (same ownership
      // rule as the desktop: they are its creator), as listed in their
      // playlists or, on its page, as its details say.
      const listed =
        item.type === "playlist"
          ? store.get(allPlaylistsAtom).find((p) => p.uuid === item.uuid)
          : undefined;
      if (item.type === "playlist") void loadPlaylists();
      const own =
        userId != null &&
        (listed?.creator?.id === userId || context?.creatorId === userId);
      if (item.type === "playlist" && own) {
        // Its name as last edited, which a card built earlier may not show.
        const current = listed?.title || item.title;
        items.push(
          {
            label: i18n.t("tv:playlistEdit.title"),
            icon: Pencil,
            submenu: () => ({
              title: i18n.t("tv:playlistEdit.title"),
              subtitle: label(current),
              items: [
                {
                  label: i18n.t("tv:playlistEdit.name"),
                  onSelect: async () => {
                    const title = await onPrompt({
                      title: i18n.t("tv:playlistEdit.nameTitle"),
                      initial: current,
                      confirm: i18n.t("common:save"),
                    });
                    if (!title || title === current) return;
                    try {
                      // Keep its description and visibility as they are.
                      const details = await getPlaylistDetails(item.uuid);
                      await editPlaylist(
                        item.uuid,
                        title,
                        details.description ?? "",
                        accessOf(details),
                      );
                      setAllPlaylists((prev) =>
                        prev.map((p) =>
                          p.uuid === item.uuid ? { ...p, title } : p,
                        ),
                      );
                      showToast(
                        i18n.t("tv:playlistEdit.renamed", {
                          name: label(title),
                        }),
                      );
                    } catch {
                      showToast(
                        i18n.t("tv:playlistEdit.renameFailed"),
                        "error",
                      );
                    }
                  },
                },
                {
                  label: i18n.t("tv:playlistEdit.description"),
                  onSelect: async () => {
                    // Asked at once from the stored description (its page
                    // refreshes it as it loads), so the prompt takes over
                    // from the menu without a pause; one not stored yet is
                    // loaded first.
                    const stored = store
                      .get(allPlaylistsAtom)
                      .find((p) => p.uuid === item.uuid)?.description;
                    let details: Playlist | undefined;
                    if (stored === undefined) {
                      try {
                        details = await getPlaylistDetails(item.uuid);
                      } catch {
                        showToast(
                          i18n.t("tv:playlistEdit.loadFailed"),
                          "error",
                        );
                        return;
                      }
                    }
                    const before =
                      (details ? details.description : stored) ?? "";
                    // Multi-line and untrimmed, so its line breaks and an
                    // untouched text come back exactly as they were.
                    const description = await onPrompt({
                      title: i18n.t("tv:playlistEdit.descriptionTitle"),
                      initial: before,
                      confirm: i18n.t("common:save"),
                      placeholder: i18n.t("tv:playlistEdit.descriptionTitle"),
                      allowEmpty: true,
                      trim: false,
                      multiline: true,
                    });
                    if (description === null || description === before) {
                      return;
                    }
                    try {
                      // Keep its name and visibility as they are.
                      details ??= await getPlaylistDetails(item.uuid);
                      await editPlaylist(
                        item.uuid,
                        details.title || current,
                        description,
                        accessOf(details),
                      );
                      setAllPlaylists((prev) =>
                        prev.map((p) =>
                          p.uuid === item.uuid ? { ...p, description } : p,
                        ),
                      );
                      showToast(i18n.t("tv:playlistEdit.descriptionSaved"));
                    } catch {
                      showToast(
                        i18n.t("tv:playlistEdit.descriptionFailed"),
                        "error",
                      );
                    }
                  },
                },
              ],
            }),
          },
          {
            label: i18n.t("common:deletePlaylist"),
            icon: Trash2,
            submenu: () =>
              confirmMenu({
                title: i18n.t("tv:playlistEdit.deleteTitle", {
                  name: label(name),
                }),
                subtitle: i18n.t("tv:playlistEdit.deleteMessage"),
                confirmLabel: i18n.t("common:delete"),
                icon: Trash2,
                onConfirm: async () => {
                  try {
                    // Its queued removals and adds would fail once it is gone.
                    await playlistSettled(item.uuid);
                    await deletePlaylist(item.uuid);
                    setAllPlaylists((prev) =>
                      prev.filter((p) => p.uuid !== item.uuid),
                    );
                    onPlaylistDeleted(item.uuid);
                    showToast(
                      i18n.t("menus:media.deleted", { title: label(name) }),
                    );
                  } catch {
                    showToast(i18n.t("tv:playlistEdit.deleteFailed"), "error");
                  }
                },
              }),
          },
        );
      }
      // On the item's own page there is nothing to open.
      if (open.kind === "open" && !onItsPage) {
        const what =
          item.type === "artist"
            ? i18n.t("tv:menu.goToArtist")
            : item.type === "album"
              ? i18n.t("tv:menu.openAlbum")
              : item.type === "playlist"
                ? i18n.t("tv:menu.openPlaylist")
                : i18n.t("tv:menu.openMix");
        items.push({
          label: what,
          icon: ChevronRight,
          onSelect: () => onNavigate(open.view),
        });
      }

      const image =
        item.type === "album"
          ? getTidalImageUrl(item.cover, 320)
          : item.type === "playlist"
            ? getTidalImageUrl(item.image, 320)
            : item.type === "mix"
              ? item.image
              : item.type === "artist"
                ? undefined
                : getTidalImageUrl(item.imageId, 320);
      return {
        title: name,
        subtitle:
          item.type === "album"
            ? item.artistName
            : item.type === "playlist"
              ? item.creatorName
              : item.type === "mix"
                ? item.subtitle
                : item.type === "video"
                  ? item.artist
                  : i18n.t("common:media.artist"),
        image,
        round: item.type === "artist",
        items,
      };
    },
    [
      store,
      fav,
      addToQueue,
      playNextInQueue,
      playMedia,
      folderMenu,
      saveForLaterItem,
      showToast,
      onNavigate,
      userId,
      onPrompt,
      loadPlaylists,
      editPlaylist,
      deletePlaylist,
      setAllPlaylists,
      onPlaylistDeleted,
    ],
  );

  // Owning a playlist is looked up in the user's playlists; load them once
  // so Edit details / Delete show up without visiting "Add to playlist" first.
  useEffect(() => {
    if (userId == null) return;
    if (store.get(allPlaylistsAtom).length > 0) {
      playlistsLoad.current.done = true;
      return;
    }
    void loadPlaylists();
  }, [userId, store, loadPlaylists]);

  useImperativeHandle(
    ref,
    () => ({
      open: openMenu,
      isOpen: () => stackRef.current.length > 0,
      back: () => setStack((s) => s.slice(0, -1)),
      close,
      trackMenu,
      tracksMenu,
      mediaMenu,
    }),
    [openMenu, close, trackMenu, tracksMenu, mediaMenu],
  );

  const openSubmenu = async (
    from: TvMenuSpec,
    index: number,
    build: () => TvMenuSpec | Promise<TvMenuSpec>,
  ) => {
    setLoadingFor(from);
    try {
      const next = await build();
      // Dropped if its menu was closed or replaced meanwhile.
      if (stackRef.current[stackRef.current.length - 1] !== from) return;
      openers.current[stackRef.current.length - 1] = index;
      setStack((s) => [...s, next]);
    } catch {
      showToast(i18n.t("tv:menu.loadFailed"), "error");
    } finally {
      setLoadingFor((cur) => (cur === from ? null : cur));
    }
  };

  const select = async (item: TvMenuItem, index: number) => {
    const from = stackRef.current[stackRef.current.length - 1];
    if (loadingFor === from || item.disabled) return;
    if (item.submenu) return openSubmenu(from, index, item.submenu);
    if (item.ask) {
      // The prompt opens over the menu, which stays for Back.
      const { prompt, submenu } = item.ask;
      const text = await onPrompt(prompt);
      if (text === null) return;
      return openSubmenu(from, index, () => submenu(text));
    }
    if (!item.onSelect) return;
    // Run with focus back on the opener, so a screen the action opens
    // remembers it for Back.
    const el = returnFocus.current;
    returnFocus.current = null;
    if (el?.isConnected) focusElement(el);
    close();
    await item.onSelect();
  };

  const spec = stack[stack.length - 1] ?? leaving;
  if (!spec) return null;
  const closing = stack.length === 0;

  return (
    <div
      className={`fixed inset-0 z-[10000] tv-overlay flex justify-end ${
        closing ? "pointer-events-none" : ""
      }`}
    >
      {!closing && (
        <div className="absolute inset-0 bg-black/55" onClick={close} />
      )}
      <div
        ref={panelRef}
        tabIndex={-1}
        data-tv-modal={closing ? undefined : true}
        data-closing={closing || undefined}
        inert={closing}
        role={closing ? undefined : "menu"}
        aria-label={spec.title}
        className={`tv-menu-panel tv-screen relative h-full outline-none ${
          spec.wide ? "w-[40rem]" : "w-[28rem]"
        } max-w-full overflow-y-auto bg-th-elevated shadow-2xl px-[1.5rem] py-[2rem]`}
      >
        <div className="flex items-center gap-[1rem] px-[0.5rem] mb-[1.4rem]">
          {spec.image !== undefined && (
            <TidalImage
              src={spec.image || undefined}
              alt=""
              type={spec.round ? "artist" : "album"}
              className={`w-[3.6rem] h-[3.6rem] shrink-0 overflow-hidden ${
                spec.round ? "rounded-full" : "rounded-[0.5rem]"
              }`}
            />
          )}
          <div className="min-w-0">
            <div className="text-[1rem] font-bold text-th-text-primary line-clamp-2">
              {spec.title}
            </div>
            {spec.subtitle && (
              <div className="text-[0.75rem] text-th-text-muted truncate">
                {spec.subtitle}
              </div>
            )}
          </div>
        </div>
        {spec.verdict && <MenuVerdict verdict={spec.verdict} />}
        {spec.qr && (
          <div className="flex justify-center mb-[1.4rem]">
            <TvQrCode
              value={spec.qr}
              label={i18n.t("tv:link.code")}
              className="w-[14rem] h-[14rem]"
            />
          </div>
        )}
        <div className="flex flex-col gap-[0.2rem]">
          {spec.items.map((item, i) => {
            const Icon = item.icon;
            const actionable =
              !item.disabled && !!(item.onSelect || item.submenu || item.ask);
            const lines = item.detail !== undefined || item.note !== undefined;
            // Read, not chosen: the path rows take no focus.
            if (item.path) {
              return (
                <div
                  key={`${item.id ?? ""}:${i}`}
                  className={`grid w-full grid-cols-[1.65rem_7rem_minmax(0,1fr)] items-center gap-x-[0.75rem] px-[0.6rem] ${
                    item.path.kind === "change"
                      ? "py-[0.3rem]"
                      : "min-h-[3.2rem] py-[0.6rem]"
                  }`}
                >
                  <PathRow item={item} />
                </div>
              );
            }
            return (
              <button
                key={`${item.id ?? ""}:${i}`}
                data-tv-focusable
                role="menuitem"
                aria-disabled={(!actionable && !item.info) || undefined}
                onClick={() => void select(item, i)}
                className={`tv-track flex ${lines ? "items-start" : "items-center"} gap-[0.9rem] w-full px-[0.9rem] py-[0.7rem] rounded-[0.6rem] text-left text-[0.85rem] font-semibold text-th-text-primary aria-disabled:text-th-text-muted aria-disabled:font-normal`}
              >
                {item.tone && (
                  <span
                    aria-hidden
                    className={`w-[0.7rem] h-[0.7rem] shrink-0 rounded-full ${TONE_DOT[item.tone]} ${
                      lines ? "mt-[0.35rem]" : ""
                    }`}
                  />
                )}
                {Icon && (
                  <Icon
                    className={`w-[1.1rem] h-[1.1rem] shrink-0 ${
                      item.checked ? "text-th-accent" : "text-th-text-secondary"
                    }`}
                    fill={
                      item.checked && Icon === Heart ? "currentColor" : "none"
                    }
                  />
                )}
                {item.avatar !== undefined && (
                  <MenuAvatar avatar={item.avatar} alt={item.label} />
                )}
                {lines ? (
                  <span className="flex-1 min-w-0 flex flex-col gap-[0.15rem]">
                    <span className="break-words">{item.label}</span>
                    {item.detail && (
                      <span className="break-words text-[0.8rem] font-normal text-th-text-secondary">
                        {item.detail}
                      </span>
                    )}
                    {item.note && (
                      <span className="break-words text-[0.75rem] font-normal text-th-text-muted">
                        {item.note}
                      </span>
                    )}
                  </span>
                ) : (
                  <span
                    className={`flex-1 min-w-0 ${
                      item.multiline
                        ? "whitespace-normal break-words"
                        : "truncate"
                    }`}
                  >
                    {item.label}
                  </span>
                )}
                {item.submenu &&
                  (loadingFor === spec ? (
                    <Loader2 className="w-[1rem] h-[1rem] animate-spin text-th-text-muted" />
                  ) : (
                    <ChevronRight className="w-[1rem] h-[1rem] text-th-text-muted" />
                  ))}
                {item.checked && Icon !== Heart && (
                  <Check className="w-[1rem] h-[1rem] text-th-accent" />
                )}
              </button>
            );
          })}
        </div>
      </div>
    </div>
  );
});

const VERDICT_TEXT: Record<TvMenuTone, string> = {
  ok: "text-green-400",
  warn: "text-amber-300",
  lossy: "text-red-400",
  neutral: "text-th-text-muted",
};

function MenuVerdict({ verdict }: { verdict: TvMenuVerdict }) {
  return (
    <div className="mb-[0.75rem] border-b border-th-border-subtle px-[0.5rem] pb-[1.1rem]">
      <div
        className={`flex items-center gap-[0.65rem] text-[1.3rem] font-extrabold tracking-[0.14em] ${VERDICT_TEXT[verdict.tone]}`}
      >
        <span
          aria-hidden
          className={`h-[0.83rem] w-[0.83rem] shrink-0 rounded-full ${TONE_DOT[verdict.tone]}`}
        />
        {verdict.word}
        {verdict.count && (
          <span className="ml-auto text-[0.75rem] font-bold tracking-[0.06em]">
            {verdict.count}
          </span>
        )}
      </div>
      <div className="mt-[0.5rem] text-[1rem] font-semibold leading-snug text-th-text-primary">
        {verdict.headline}
      </div>
      {verdict.facts && (
        <div className="mt-[0.33rem] text-[0.8rem] text-th-text-secondary">
          {verdict.facts}
        </div>
      )}
      {verdict.note && (
        <div className="mt-[0.33rem] text-[0.8rem] font-semibold text-th-error">
          {verdict.note}
        </div>
      )}
    </div>
  );
}

/** A cable segment's look: two thin green lines while untouched, one solid
 *  amber or red line after a change (as on the desktop diagram). */
const CABLE: Record<TvCableState, string> = {
  pristine: "w-[0.375rem] border-x-[0.1rem] border-green-400",
  altered: "w-[0.25rem] bg-amber-400",
  lossy: "w-[0.25rem] bg-red-400",
};

/** A Signal path row: the cable with a stage's dot or a change's cross, the
 *  label, then the values (and, for a change, why it happened). */
function PathRow({ item }: { item: TvMenuItem }) {
  const path = item.path!;
  const change = path.kind === "change";
  const lossy = item.tone === "lossy";
  return (
    <>
      <span
        aria-hidden
        className={`relative flex items-center justify-center self-stretch ${
          change ? "-my-[0.4rem]" : "-my-[0.7rem]"
        }`}
      >
        {path.above && (
          <span
            className={`absolute left-1/2 top-0 h-1/2 -translate-x-1/2 ${CABLE[path.above]}`}
          />
        )}
        {path.below && (
          <span
            className={`absolute bottom-0 left-1/2 h-1/2 -translate-x-1/2 ${CABLE[path.below]}`}
          />
        )}
        {!change && (
          <span className="relative h-[0.75rem] w-[0.75rem] rounded-full bg-th-text-secondary" />
        )}
      </span>
      {change ? (
        // A pill sitting on the cable, its cross on the line: the change and
        // the numbers it changed, nothing a stage row would show.
        <span className="relative z-10 col-span-2 -ml-[2.4rem] -mr-[0.6rem] flex min-w-0">
          <span
            className={`inline-flex min-w-0 items-center gap-[0.4rem] rounded-full py-[0.25rem] pl-[0.33rem] pr-[0.6rem] ${
              lossy ? "bg-red-400/15" : "bg-amber-400/15"
            }`}
          >
            <span
              className={`flex h-[1rem] w-[1rem] shrink-0 items-center justify-center rounded-full text-th-base ${
                lossy ? "bg-red-400" : "bg-amber-400"
              }`}
            >
              <X className="h-[0.65rem] w-[0.65rem]" strokeWidth={3.4} />
            </span>
            <span
              className={`shrink-0 text-[0.8rem] font-bold tracking-[0.05em] ${
                lossy ? "text-red-400" : "text-amber-300"
              }`}
            >
              {item.label}
            </span>
            {item.detail && (
              <span className="min-w-0 break-words text-[0.8rem] font-semibold text-th-text-primary">
                {item.detail}
              </span>
            )}
          </span>
        </span>
      ) : (
        <>
          <span className="break-words text-[0.8rem] font-bold tracking-[0.1em] text-th-text-muted">
            {item.label}
          </span>
          <span className="flex min-w-0 flex-col gap-[0.1rem]">
            {item.detail && (
              <span className="break-words text-[0.9rem] font-semibold text-th-text-primary">
                {item.detail}
              </span>
            )}
            {item.note && (
              <span className="break-words text-[0.8rem] text-th-text-muted">
                {item.note}
              </span>
            )}
          </span>
        </>
      )}
    </>
  );
}

/** A row's round avatar; a loader's picture appears once it resolves. */
function MenuAvatar({
  avatar,
  alt,
}: {
  avatar: NonNullable<TvMenuItem["avatar"]>;
  alt: string;
}) {
  const [loaded, setLoaded] = useState<string | undefined>();
  useEffect(() => {
    if (typeof avatar === "string") return;
    let live = true;
    avatar()
      .then((src) => live && setLoaded(src))
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [avatar]);
  const src = typeof avatar === "string" ? avatar : loaded;
  return (
    <TidalImage
      src={src || undefined}
      alt={alt}
      type="artist"
      className="w-[2.2rem] h-[2.2rem] shrink-0 rounded-full overflow-hidden"
    />
  );
}

export default TvMenuHost;
