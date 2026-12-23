import { useCallback, useContext, useEffect, useMemo, useRef } from "react";
import { useAtomValue, useStore } from "jotai";
import { useTranslation } from "react-i18next";
import { getFavoriteVideos } from "../../api/tidal";
import { authTokensAtom } from "../../atoms/auth";
import {
  albumSortAtom,
  artistSortAtom,
  mixSortAtom,
  playlistSortAtom,
} from "../../atoms/favorites";
import {
  addedToFolderAtom,
  deletedFolderIdsAtom,
  deletedPlaylistIdsAtom,
  folderCountAdjustmentsAtom,
  movedPlaylistsAtom,
  renamedFoldersAtom,
} from "../../atoms/playlists";
import { saveForLaterKeysAtom } from "../../atoms/saveForLater";
import i18n from "../../i18n";
import {
  applyLocalPlaylistEdits,
  fetchLibraryPage,
} from "../../lib/libraryPages";
import type { SavedItem } from "../../lib/saveForLater";
import type { PlaylistOrFolder } from "../../types";
import { TvScreenContext, useTvInitialFocus } from "./TvNavContext";
import { TvError, TvRow, TvSpinner } from "./TvParts";
import {
  libraryEntries,
  SAVE_FOR_LATER_VIEW,
  sectionEntries,
  type TvEntry,
  type TvView,
} from "./tvItems";
import {
  fetchSavedPage,
  SAVE_FOR_LATER_QUEUE,
  savedEntries,
} from "./tvSaveForLater";
import { useTvLoader } from "./useTvLoader";

const ROW_LIMIT = 50;

type What = "playlists" | "albums" | "artists" | "mixes" | "videos";

interface Row<T> {
  items: T[];
  /** The row shows only a first page; more may follow. */
  more: boolean;
}

interface Rows {
  saved: Row<SavedItem>;
  playlists: Row<PlaylistOrFolder>;
  albums: Row<TvEntry>;
  artists: Row<TvEntry>;
  mixes: Row<TvEntry>;
  videos: Row<TvEntry>;
}

/** The Playlists row lists the top level, as the desktop Sidebar does. */
const ROOT_FOLDER = { folderId: "root" };

/** Cards a row shows before its "View all". */
const ROW_SHOWN = 10;

function listView(title: string, what: What): TvView {
  return { type: "list", title, source: { kind: "collection", what } };
}

/** The row's first cards, and its "View all" when there are more to see. */
function capped(
  entries: TvEntry[],
  more: boolean,
  view: TvView,
): { entries: TvEntry[]; viewAll?: TvView } {
  return entries.length > ROW_SHOWN || more
    ? { entries: entries.slice(0, ROW_SHOWN), viewAll: view }
    : { entries };
}

export default function TvCollection() {
  const { t } = useTranslation(["tv", "common"]);
  const store = useStore();
  const userId = useAtomValue(authTokensAtom)?.user_id;
  // Primitives, so a re-read of the same stored sort doesn't load again.
  const { order: playlistOrder, direction: playlistDir } =
    useAtomValue(playlistSortAtom);
  const { order: albumOrder, direction: albumDir } =
    useAtomValue(albumSortAtom);
  const { order: artistOrder, direction: artistDir } =
    useAtomValue(artistSortAtom);
  const { order: mixOrder, direction: mixDir } = useAtomValue(mixSortAtom);

  const load = useCallback(async (): Promise<Rows> => {
    if (!userId) throw new Error(i18n.t("common:notSignedIn"));
    // One failing row (e.g. no mixes endpoint access) leaves the others.
    const first = (
      type: "albums" | "artists" | "mixes",
      order: string,
      direction: string,
    ) =>
      fetchLibraryPage(type, {
        userId,
        sort: { order, direction },
        offset: 0,
        limit: ROW_LIMIT,
      }).catch(() => null);
    const [saved, playlists, albums, artists, mixes, videos] =
      await Promise.all([
        fetchSavedPage(store, null).catch(() => null),
        fetchLibraryPage("playlists", {
          folderId: "root",
          sort: { order: playlistOrder, direction: playlistDir },
          offset: 0,
          limit: ROW_LIMIT,
        }).catch(() => null),
        first("albums", albumOrder, albumDir),
        first("artists", artistOrder, artistDir),
        first("mixes", mixOrder, mixDir),
        getFavoriteVideos(userId, 0, ROW_LIMIT).catch(() => null),
      ]);
    if (!saved && !playlists && !albums && !artists && !mixes && !videos) {
      throw new Error(i18n.t("tv:collection.loadFailed"));
    }
    const more = (p: { items: unknown[]; cursor: string | null } | null) =>
      !!p && (p.cursor != null || p.items.length >= ROW_LIMIT);
    const row = (
      p: Awaited<ReturnType<typeof first>>,
      sectionType: string,
    ): Row<TvEntry> => ({
      items: sectionEntries(p?.items ?? [], sectionType).entries,
      more: more(p),
    });
    return {
      saved: { items: saved?.items ?? [], more: saved?.nextCursor != null },
      playlists: { items: playlists?.items ?? [], more: more(playlists) },
      albums: row(albums, "ALBUM_LIST"),
      artists: row(artists, "ARTIST_LIST"),
      mixes: row(mixes, "MIX_LIST"),
      videos: {
        items: sectionEntries(videos ?? [], "VIDEO_LIST").entries,
        more: (videos?.length ?? 0) >= ROW_LIMIT,
      },
    };
  }, [
    store,
    userId,
    playlistOrder,
    playlistDir,
    albumOrder,
    albumDir,
    artistOrder,
    artistDir,
    mixOrder,
    mixDir,
  ]);
  const {
    data: rows,
    error,
    retry,
    refresh,
  } = useTvLoader(load, t("collection.loadFailed"));

  const deletedPlaylistIds = useAtomValue(deletedPlaylistIdsAtom);
  const deletedFolderIds = useAtomValue(deletedFolderIdsAtom);
  const movedPlaylists = useAtomValue(movedPlaylistsAtom);
  const addedToFolder = useAtomValue(addedToFolderAtom);
  const renamedFolders = useAtomValue(renamedFoldersAtom);
  const countAdjustments = useAtomValue(folderCountAdjustmentsAtom);
  const playlistItems = rows?.playlists.items;
  // Card labels depend on the language too, hence `t`.
  const playlists = useMemo(
    () =>
      libraryEntries(
        applyLocalPlaylistEdits(playlistItems ?? [], "root", {
          deletedPlaylistIds,
          deletedFolderIds,
          movedPlaylists,
          addedToFolder,
        }),
        renamedFolders,
        countAdjustments,
      ),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [
      t,
      playlistItems,
      deletedPlaylistIds,
      deletedFolderIds,
      movedPlaylists,
      addedToFolder,
      renamedFolders,
      countAdjustments,
    ],
  );

  const savedKeys = useAtomValue(saveForLaterKeysAtom);
  const savedItems = rows?.saved.items;
  const saved = useMemo(
    () => savedEntries(savedItems ?? [], savedKeys),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [t, savedItems, savedKeys],
  );

  // Coming back to the collection (after liking an album, creating or
  // deleting a playlist elsewhere) brings it up to date in the background.
  const { active } = useContext(TvScreenContext);
  const wasActive = useRef(active);
  useEffect(() => {
    if (active && !wasActive.current) refresh();
    wasActive.current = active;
  }, [active, refresh]);

  useTvInitialFocus(rows !== null || error !== null);

  if (error) return <TvError message={error} onRetry={retry} />;
  if (!rows) return <TvSpinner screen />;

  const lovedTracks: TvEntry = {
    key: "my-tracks",
    title: t("common:lovedTracks"),
    subtitle: t("lovedTracksHint"),
    image: "",
    icon: "heart",
    action: { kind: "open", view: { type: "favorites" } },
  };

  return (
    <div className="pt-[2rem] pb-[2rem]">
      <TvRow
        title={t("common:media.playlists")}
        {...capped(
          [lovedTracks, ...playlists],
          rows.playlists.more,
          listView(t("common:media.playlists"), "playlists"),
        )}
        menuContext={ROOT_FOLDER}
      />
      <TvRow
        title={t("common:media.albums")}
        {...capped(
          rows.albums.items,
          rows.albums.more,
          listView(t("common:media.albums"), "albums"),
        )}
      />
      <TvRow
        title={t("common:media.artists")}
        {...capped(
          rows.artists.items,
          rows.artists.more,
          listView(t("common:media.artists"), "artists"),
        )}
      />
      <TvRow
        title={t("common:mixesAndRadio")}
        {...capped(
          rows.mixes.items,
          rows.mixes.more,
          listView(t("common:mixesAndRadio"), "mixes"),
        )}
      />
      <TvRow
        title={t("common:media.videos")}
        {...capped(
          rows.videos.items,
          rows.videos.more,
          listView(t("common:media.videos"), "videos"),
        )}
      />
      <TvRow
        title={t("common:saveForLater.page")}
        {...capped(saved.entries, rows.saved.more, SAVE_FOR_LATER_VIEW)}
        queueTracks={saved.tracks}
        queueId={SAVE_FOR_LATER_QUEUE.id}
        queueType={SAVE_FOR_LATER_QUEUE.type}
        queueName={SAVE_FOR_LATER_QUEUE.name}
      />
    </div>
  );
}
