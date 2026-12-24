import {
  Music,
  X,
  Shuffle,
  Heart,
  MoreHorizontal,
  Pencil,
  RefreshCw,
  Lock,
  Unlock,
  Share,
} from "lucide-react";
import {
  useEffect,
  useMemo,
  useState,
  useCallback,
  useRef,
  startTransition,
} from "react";
import { useAtom, useAtomValue } from "jotai";
import { useTranslation } from "react-i18next";
import { trackSortPrefsAtom } from "../atoms/favorites";
import { authTokensAtom, userNameAtom } from "../atoms/auth";
import { updatedPlaylistsAtom } from "../atoms/playlists";
import { usePlaySource } from "../hooks/usePlaySource";
import { useFavorites } from "../hooks/useFavorites";
import { usePlaylists } from "../hooks/usePlaylists";
import { usePlaylistReorder } from "../hooks/usePlaylistReorder";
import { usePlaylistRecommendations } from "../hooks/usePlaylistRecommendations";
import { useRestoreLoader } from "../hooks/useRestoreLoader";
import { useToast } from "../contexts/ToastContext";
import i18n from "../i18n";
import { getPlaylistTracksPage, getPlaylistDetails } from "../api/tidal";
import { getApiStatus, safeErrorMessage } from "../lib/errorUtils";
import {
  getShareUrl,
  formatTotalDuration,
  playlistCountLabel,
} from "../utils/itemHelpers";
import NotFoundPage from "./NotFoundPage";
import { getTidalImageUrl, type Track, type MediaItemType } from "../types";
import TidalImage from "./TidalImage";
import CoverBanner from "./CoverBanner";
import TrackList, { type SelectAllTotal } from "./TrackList";
import {
  TrackSelectionProvider,
  type SelectionScopeOptions,
} from "../contexts/TrackSelectionContext";
import {
  playlistRevision,
  playlistSettled,
  usePlaylistRevision,
} from "../lib/playlistEdits";
import MediaContextMenu from "./MediaContextMenu";
import DebouncedFilterInput from "./DebouncedFilterInput";
import PageContainer from "./PageContainer";
import { EditPlaylistModal } from "./AddToPlaylistMenu";
import { DetailPageSkeleton } from "./PageSkeleton";
import SourcePlayButton from "./SourcePlayButton";
import {
  PLAYLIST_PAGE_SIZE,
  playlistTracksPager,
  type PlayableSource,
} from "../lib/trackSources";

interface PlaylistViewProps {
  playlistId: string;
  playlistInfo?: {
    title: string;
    image?: string;
    description?: string;
    creatorName?: string;
    numberOfTracks?: number;
    numberOfVideos?: number;
    isUserPlaylist?: boolean;
  };
  onBack: () => void;
}

export default function PlaylistView({
  playlistId,
  playlistInfo,
  onBack,
}: PlaylistViewProps) {
  const { t } = useTranslation(["library", "common"]);
  const [trackSortPrefs, setTrackSortPrefs] = useAtom(trackSortPrefsAtom);
  const userName = useAtomValue(userNameAtom);
  const userId = useAtomValue(authTokensAtom)?.user_id;
  const [allTracks, setAllTracks] = useState<Track[]>([]);
  const [totalTracks, setTotalTracks] = useState(0);
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notFound, setNotFound] = useState(false);
  const [fetchedInfo, setFetchedInfo] =
    useState<typeof playlistInfo>(undefined);
  const [resolvedAccessType, setResolvedAccessType] = useState<
    string | undefined
  >();
  // Visibility changes being saved: details loading meanwhile are older.
  const accessWritesRef = useRef(0);
  const [metaDuration, setMetaDuration] = useState<number | undefined>(
    undefined,
  );
  const savedSort = trackSortPrefs[playlistId];
  const [sortColumn, setSortColumn] = useState<string | null>(
    savedSort?.order ?? null,
  );
  const [sortDirection, setSortDirection] = useState<"ASC" | "DESC" | null>(
    (savedSort?.direction as "ASC" | "DESC") ?? null,
  );
  const [sortLoading, setSortLoading] = useState(false);
  const generationRef = useRef(0);
  const prevPlaylistIdRef = useRef(playlistId);
  // Bumped to load the first page again quietly (after an undo, or a write
  // to the playlist made elsewhere).
  const [reloadTick, setReloadTick] = useState(0);
  const prevReloadTickRef = useRef(reloadTick);
  const reload = useCallback(() => setReloadTick((t) => t + 1), []);
  // The playlist revision (playlistEdits) the rows match: the one they were
  // loaded at plus this page's own removals.
  const rowsRevisionRef = useRef({ id: "", revision: 0 });
  // The rows loading: pages further down wait for them.
  const firstPageRef = useRef<Promise<void> | null>(null);
  // A quiet reload failed: the rows on screen are out of date.
  const rowsStaleRef = useRef(false);

  // One details request for everything the header adds. The name, picture and
  // ownership come from it only when the navigation hint doesn't say whether
  // this is the user's own playlist (e.g. deep link, or "Playing from" which
  // omits isUserPlaylist). Deriving ownership here — creator vs. current user,
  // the same rule the sidebar uses — keeps the header correct on every entry
  // path, not just the sidebar.
  useEffect(() => {
    let cancelled = false;
    getPlaylistDetails(playlistId)
      .then((p) => {
        if (cancelled) return;
        if (typeof p.duration === "number") setMetaDuration(p.duration);
        if (p.accessType && !accessWritesRef.current) {
          setResolvedAccessType(p.accessType);
        }
        if (playlistInfo?.isUserPlaylist !== undefined) return;
        setFetchedInfo({
          title: p.title,
          image: p.squareImage || p.image,
          description: p.description,
          creatorName: p.creator?.name,
          numberOfTracks: p.numberOfTracks,
          numberOfVideos: p.numberOfVideos,
          isUserPlaylist: userId != null ? p.creator?.id === userId : undefined,
        });
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [playlistId, playlistInfo, userId]);

  // fetchedInfo takes priority when set (e.g. after editing), otherwise use navigation prop
  const baseInfo = fetchedInfo
    ? { ...playlistInfo, ...fetchedInfo }
    : playlistInfo;
  const editedCover = useAtomValue(updatedPlaylistsAtom).get(playlistId)?.image;
  const effectiveInfo =
    baseInfo && editedCover ? { ...baseInfo, image: editedCover } : baseInfo;

  // Advance by the window requested, not by the items received: a page can come
  // back shorter than its window while still counting toward the offset and the
  // total, and an empty one would then be re-requested forever (see the comment
  // on FavoritesView's offsetRef).
  const offsetRef = useRef(0);
  const hasMoreRef = useRef(true);
  const [hasMore, setHasMore] = useState(false);
  const bgFetchingRef = useRef(false);
  const loadMoreRef = useRef<Promise<void> | null>(null);
  const rawTracksRef = useRef<Track[]>([]);

  // Suggestions show below a complete list, so they are requested then, and
  // kept while it reloads.
  const [wantsRecs, setWantsRecs] = useState(false);
  if (!wantsRecs && !loading && !hasMore && allTracks.length > 0) {
    setWantsRecs(true);
  }
  const {
    visible: visibleRecs,
    loading: loadingRecs,
    refresh: handleRefreshRecs,
    removeLocal: removeRec,
    restore: restoreRec,
  } = usePlaylistRecommendations(wantsRecs ? playlistId : "");
  const { userPlaylists, addTrackToPlaylist, updatePlaylist } = usePlaylists();
  const { showToast } = useToast();

  const handleAddRecToPlaylist = useCallback(
    async (track: Track) => {
      // Optimistic: remove from recs immediately
      removeRec(track.id);
      try {
        await addTrackToPlaylist(playlistId, track.id);
        showToast(
          i18n.t("library:playlist.trackAdded", { title: track.title }),
          "success",
        );
      } catch {
        restoreRec(track);
        showToast(i18n.t("common:addTracksFailed", { count: 1 }), "error");
      }
    },
    [playlistId, addTrackToPlaylist, showToast, removeRec, restoreRec],
  );

  // Load first page only
  useEffect(() => {
    const gen = ++generationRef.current;
    bgFetchingRef.current = false;

    const isNewPlaylist = prevPlaylistIdRef.current !== playlistId;
    prevPlaylistIdRef.current = playlistId;
    const isReload = !isNewPlaylist && prevReloadTickRef.current !== reloadTick;
    prevReloadTickRef.current = reloadTick;

    if (isNewPlaylist) {
      // Full page skeleton for playlist navigation
      setLoading(true);
      setError(null);
      setNotFound(false);
      setAllTracks([]);
      // Load saved sort preference for the new playlist
      const newSort = trackSortPrefs[playlistId];
      const newCol = newSort?.order ?? null;
      const newDir = (newSort?.direction as "ASC" | "DESC") ?? null;
      if (sortColumn !== newCol) setSortColumn(newCol);
      if (sortDirection !== newDir) setSortDirection(newDir);
      // If sort state changed, skip this fetch — the state update will trigger a new effect run
      if (sortColumn !== newCol || sortDirection !== newDir) return;
    } else if (!isReload) {
      // Track-list skeleton for sort change
      setSortLoading(true);
    }

    // A quiet reload keeps the rows on screen until the new ones arrive, and
    // loads as many as were loaded (all of them once the list was complete),
    // so the list and its scroll position stay where they were.
    const keepRows = !isReload
      ? PLAYLIST_PAGE_SIZE
      : hasMoreRef.current
        ? Math.max(PLAYLIST_PAGE_SIZE, offsetRef.current)
        : Infinity;
    if (!isReload) {
      offsetRef.current = 0;
      rawTracksRef.current = [];
      hasMoreRef.current = true;
    }

    const pageAt = (offset: number) =>
      getPlaylistTracksPage(
        playlistId,
        offset,
        PLAYLIST_PAGE_SIZE,
        sortColumn ?? undefined,
        sortDirection ?? undefined,
      );

    const loadFirstPage = async () => {
      try {
        let pages: Awaited<ReturnType<typeof pageAt>>[];
        let revision: number;
        do {
          // Writes still on their way (an undo, say) land first; one made
          // while the rows load (a removal) makes them load again.
          await playlistSettled(playlistId);
          if (generationRef.current !== gen) return;
          revision = playlistRevision(playlistId);
          rowsRevisionRef.current = { id: playlistId, revision };
          const first = await pageAt(0);
          const more = [];
          const upTo = Math.min(keepRows, first.totalNumberOfItems);
          for (
            let at = PLAYLIST_PAGE_SIZE;
            at < upTo;
            at += PLAYLIST_PAGE_SIZE
          ) {
            more.push(pageAt(at));
          }
          pages = [first, ...(await Promise.all(more))];
          if (generationRef.current !== gen) return;
        } while (playlistRevision(playlistId) !== revision);

        const items = pages.flatMap((p) => p.items);
        const total = pages[0].totalNumberOfItems;
        setAllTracks(items);
        setTotalTracks(total);
        offsetRef.current = PLAYLIST_PAGE_SIZE * pages.length;
        rawTracksRef.current = items;
        hasMoreRef.current = offsetRef.current < total;
        setHasMore(hasMoreRef.current);
        rowsStaleRef.current = false;
      } catch (err: any) {
        if (generationRef.current !== gen) return;
        console.error("Failed to load playlist:", err);
        if (getApiStatus(err) === 404) {
          setNotFound(true);
        } else if (isReload) {
          // Keep the rows up; the next change or edit loads them again.
          rowsStaleRef.current = true;
          showToast(i18n.t("library:playlist.refreshFailed"), "error");
        } else {
          setError(
            safeErrorMessage(err, i18n.t("library:playlist.loadFailedDetail")),
          );
        }
      } finally {
        if (generationRef.current !== gen) return;
        setLoading(false);
        setSortLoading(false);
      }
    };

    firstPageRef.current = loadFirstPage();
  }, [playlistId, sortColumn, sortDirection, reloadTick]);

  const revision = usePlaylistRevision(playlistId);
  useEffect(() => {
    const rows = rowsRevisionRef.current;
    if (
      rows.id === playlistId &&
      (rows.revision !== revision || rowsStaleRef.current)
    ) {
      reload();
    }
  }, [playlistId, revision, reload]);
  // After an undo: unless a reload already caught up with it.
  const reloadIfChanged = useCallback(() => {
    if (
      rowsStaleRef.current ||
      rowsRevisionRef.current.revision !== playlistRevision(playlistId)
    ) {
      reload();
    }
  }, [playlistId, reload]);

  // Fetch all remaining pages in the background; a call while it runs
  // waits for it.
  const bgFetchRef = useRef<Promise<void> | null>(null);
  const fetchRemaining = useCallback(async () => {
    if (bgFetchingRef.current) return bgFetchRef.current ?? undefined;
    if (!hasMoreRef.current) return;
    const gen = generationRef.current;

    bgFetchingRef.current = true;
    let done!: () => void;
    bgFetchRef.current = new Promise<void>((resolve) => (done = resolve));
    try {
      await firstPageRef.current;
      // A load-more already on its way would request the same window.
      if (loadMoreRef.current) await loadMoreRef.current;
      while (hasMoreRef.current && generationRef.current === gen) {
        // A removal still on its way would shift the window.
        await playlistSettled(playlistId);
        if (generationRef.current !== gen) return;
        const at = offsetRef.current;
        const page = await getPlaylistTracksPage(
          playlistId,
          at,
          PLAYLIST_PAGE_SIZE,
          sortColumn ?? undefined,
          sortDirection ?? undefined,
        );
        if (generationRef.current !== gen) return;
        // A load-more landed the same page meanwhile. Entries are never
        // deduplicated by track: a playlist can hold the same song twice.
        if (offsetRef.current !== at) continue;

        const newItems = page.items;
        offsetRef.current += PLAYLIST_PAGE_SIZE;
        rawTracksRef.current = [...rawTracksRef.current, ...newItems];
        hasMoreRef.current = offsetRef.current < page.totalNumberOfItems;
        const more = hasMoreRef.current;
        startTransition(() => {
          setAllTracks((prev) => [...prev, ...newItems]);
          setTotalTracks(page.totalNumberOfItems);
          setHasMore(more);
        });
      }
    } catch (err) {
      console.error("Failed to background-fetch playlist tracks:", err);
    } finally {
      // After a re-sort or a new playlist the flag belongs to the new run.
      if (generationRef.current === gen) bgFetchingRef.current = false;
      done();
    }
  }, [playlistId, sortColumn, sortDirection]);

  // Manual load-more for infinite scroll
  const loadMore = useCallback(async () => {
    if (loadMoreRef.current || !hasMoreRef.current || bgFetchingRef.current)
      return;
    const gen = generationRef.current;
    let done!: () => void;
    const run = new Promise<void>((resolve) => (done = resolve));
    loadMoreRef.current = run;
    setLoadingMore(true);
    try {
      // Page from where the rows (reloading) and removals (on their way)
      // leave the list.
      await firstPageRef.current;
      await playlistSettled(playlistId);
      if (generationRef.current !== gen || !hasMoreRef.current) return;
      const at = offsetRef.current;
      const page = await getPlaylistTracksPage(
        playlistId,
        at,
        PLAYLIST_PAGE_SIZE,
        sortColumn ?? undefined,
        sortDirection ?? undefined,
      );
      if (generationRef.current !== gen || offsetRef.current !== at) return;

      setAllTracks((prev) => [...prev, ...page.items]);
      setTotalTracks(page.totalNumberOfItems);
      offsetRef.current += PLAYLIST_PAGE_SIZE;
      rawTracksRef.current = [...rawTracksRef.current, ...page.items];
      hasMoreRef.current = offsetRef.current < page.totalNumberOfItems;
      setHasMore(hasMoreRef.current);
    } catch (err) {
      console.error("Failed to load more playlist tracks:", err);
    } finally {
      if (loadMoreRef.current === run) loadMoreRef.current = null;
      done();
      setLoadingMore(false);
    }
  }, [playlistId, sortColumn, sortDirection]);

  const tracks = allTracks;

  /** Every entry, for "Select all": rejects when the rest didn't load. */
  const loadAll = useCallback(async () => {
    const gen = generationRef.current;
    await fetchRemaining();
    if (generationRef.current !== gen || hasMoreRef.current) {
      throw new Error("The rest of the playlist didn't load");
    }
    return rawTracksRef.current;
  }, [fetchRemaining]);

  // Drops entries removed here, matched by entry id as well as by object.
  const dropEntries = useCallback(
    (gone: Track[]) => {
      const objects = new Set(gone);
      const ids = new Set(gone.map((t) => t.itemUuid).filter(Boolean));
      const isGone = (t: Track) =>
        objects.has(t) || (!!t.itemUuid && ids.has(t.itemUuid));
      // Only entries with an id are sent, each such removal one write.
      if (gone.every((t) => t.itemUuid)) {
        rowsRevisionRef.current = {
          id: playlistId,
          revision: playlistRevision(playlistId) + 1,
        };
      }
      setAllTracks((prev) => prev.filter((t) => !isGone(t)));
      setTotalTracks((n) => Math.max(0, n - gone.length));
      const before = rawTracksRef.current.length;
      rawTracksRef.current = rawTracksRef.current.filter((t) => !isGone(t));
      offsetRef.current -= before - rawTracksRef.current.length;
    },
    [playlistId],
  );

  // Lets an in-flight scroll restore pull the pages it needs directly, rather
  // than the viewport tripping the pagination sentinel page by page.
  useRestoreLoader(loadMore, hasMore);

  // Local search / filter (debounce handled inside DebouncedFilterInput)
  const [searchQuery, setSearchQuery] = useState("");
  const isFiltering = searchQuery.trim().length > 0;

  const { filteredTracks, displayNumbers } = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    if (!q) return { filteredTracks: tracks, displayNumbers: undefined };
    const filtered: Track[] = [];
    const numbers: number[] = [];
    tracks.forEach((t, i) => {
      if (
        t.title.toLowerCase().includes(q) ||
        t.artist?.name?.toLowerCase().includes(q) ||
        t.artists?.some((a) => a.name?.toLowerCase().includes(q)) ||
        t.album?.title?.toLowerCase().includes(q)
      ) {
        filtered.push(t);
        numbers.push(i + 1);
      }
    });
    return { filteredTracks: filtered, displayNumbers: numbers };
  }, [tracks, searchQuery]);

  const handleSearchFocus = useCallback(() => {
    if (hasMoreRef.current && !bgFetchingRef.current) {
      setTimeout(() => fetchRemaining(), 0);
    }
  }, [fetchRemaining]);

  const handleSort = useCallback(
    (column: string | null, direction: "ASC" | "DESC" | null) => {
      setSortColumn(column);
      setSortDirection(direction);
      setTrackSortPrefs((prev) => {
        const next = { ...prev };
        if (column === null) {
          delete next[playlistId];
        } else {
          next[playlistId] = { order: column, direction: direction! };
        }
        return next;
      });
    },
    [playlistId, setTrackSortPrefs],
  );

  const playSource = usePlaySource();

  const storedName = effectiveInfo?.title || "Playlist";
  const playlistPlayable = useCallback(
    (): PlayableSource => ({
      meta: {
        type: "playlist",
        id: playlistId,
        name: storedName,
        image: effectiveInfo?.image,
      },
      loaded: rawTracksRef.current,
      nextOffset: offsetRef.current,
      hasMore: hasMoreRef.current,
      fetchPage: playlistTracksPager(
        playlistId,
        sortColumn ?? undefined,
        sortDirection ?? undefined,
      ),
    }),
    [playlistId, storedName, effectiveInfo?.image, sortColumn, sortDirection],
  );

  const handlePlayTrack = useCallback(
    (track: Track, _index: number) => {
      void playSource(playlistPlayable(), { startAt: track });
    },
    [playSource, playlistPlayable],
  );

  const handlePlayRec = useCallback(
    (track: Track, _index: number) => {
      void playSource(
        {
          meta: {
            type: "playlist-recs",
            id: playlistId,
            name: `${storedName}: Recommended`,
            image: effectiveInfo?.image,
          },
          loaded: visibleRecs,
        },
        { startAt: track },
      );
    },
    [playSource, visibleRecs, playlistId, storedName, effectiveInfo?.image],
  );

  const handlePlayAll = () => {
    void playSource(playlistPlayable());
  };

  const handleShuffle = () => {
    void playSource(playlistPlayable(), { shuffle: true });
  };

  // Favorite state — driven by atom for instant updates everywhere
  const { favoritePlaylistUuids, addFavoritePlaylist, removeFavoritePlaylist } =
    useFavorites();
  const playlistFavorited = favoritePlaylistUuids.has(playlistId);

  const handleToggleFavorite = async () => {
    try {
      if (playlistFavorited) {
        await removeFavoritePlaylist(playlistId);
      } else {
        await addFavoritePlaylist(playlistId);
      }
    } catch (err) {
      console.error("Failed to toggle playlist favorite:", err);
    }
  };

  // Undefined until known: guessing would let a save change it.
  const accessType =
    resolvedAccessType ??
    userPlaylists.find((p) => p.uuid === playlistId)?.accessType;
  const isPublic = accessType === "PUBLIC";

  const handleToggleAccess = async () => {
    const newAccessType = isPublic ? "UNLISTED" : "PUBLIC";
    const prevAccessType = accessType;
    setResolvedAccessType(newAccessType);
    accessWritesRef.current += 1;
    try {
      await updatePlaylist(
        playlistId,
        storedName,
        effectiveInfo?.description || "",
        newAccessType,
      );
      showToast(
        newAccessType === "PUBLIC"
          ? t("playlist.nowPublic")
          : t("playlist.nowPrivate"),
      );
    } catch {
      setResolvedAccessType(prevAccessType);
    } finally {
      accessWritesRef.current -= 1;
    }
  };

  // Context menu
  const [contextMenu, setContextMenu] = useState<{
    x: number;
    y: number;
  } | null>(null);

  const [showDescriptionModal, setShowDescriptionModal] = useState(false);
  const [showEditModal, setShowEditModal] = useState(false);

  const playlistTitle = effectiveInfo?.title || undefined;
  const displayTitle = playlistTitle ?? t("common:media.playlist");
  const displayDescription = effectiveInfo?.description;
  // Show "You" for user's own playlists, actual creator name for public ones
  const displayCreator = effectiveInfo?.isUserPlaylist
    ? userName && userName !== "TIDAL User"
      ? userName
      : t("common:you")
    : effectiveInfo?.creatorName || undefined;
  // totalTracks is the total item count from /items (tracks + videos); subtract
  // videos so the "Tracks" figure counts audio only.
  const videoCount = effectiveInfo?.numberOfVideos ?? 0;
  const displayTrackCount =
    totalTracks > 0
      ? Math.max(0, totalTracks - videoCount)
      : (effectiveInfo?.numberOfTracks ?? 0);

  // Show "Read more" if description is long enough to be truncated
  const descriptionIsLong = (displayDescription?.length ?? 0) > 120;

  const playlistMediaItem: MediaItemType = {
    type: "playlist",
    uuid: playlistId,
    title: storedName,
    image: effectiveInfo?.image,
    creatorName: effectiveInfo?.creatorName,
  };

  const handleShare = async () => {
    try {
      await navigator.clipboard.writeText(getShareUrl(playlistMediaItem));
      showToast(t("common:shareLinkCopied"));
    } catch {
      showToast(t("common:shareLinkFailed"), "error");
    }
  };

  const isUserPlaylist = effectiveInfo?.isUserPlaylist;
  const reorder = usePlaylistReorder({
    playlistId,
    isUserPlaylist,
    sortColumn,
    isFiltering,
    hasMore,
    rowsRef: rawTracksRef,
    setRows: setAllTracks,
    rowsRevisionRef,
    loadAll,
    reload,
  });
  const selectionOptions = useMemo<SelectionScopeOptions>(
    () => ({
      playlistId,
      playlistName: playlistTitle,
      isUserPlaylist,
      onRemoved: dropEntries,
      onRestored: reloadIfChanged,
      reorder,
    }),
    [
      playlistId,
      playlistTitle,
      isUserPlaylist,
      dropEntries,
      reloadIfChanged,
      reorder,
    ],
  );

  // Once every row is loaded, a selected entry missing from them was
  // removed (here or elsewhere) and leaves the selection.
  const inPlaylist = useMemo(() => {
    if (hasMore) return undefined;
    const ids = new Set(allTracks.map((t) => t.itemUuid));
    return (t: Track) => !t.itemUuid || ids.has(t.itemUuid);
  }, [allTracks, hasMore]);

  const selectAllTotal = useMemo<SelectAllTotal | undefined>(
    () =>
      hasMore
        ? { total: totalTracks, label: playlistTitle, loadAll }
        : undefined,
    [hasMore, totalTracks, playlistTitle, loadAll],
  );

  if (loading) {
    return <DetailPageSkeleton type="playlist" />;
  }

  if (notFound) {
    return <NotFoundPage />;
  }

  if (error) {
    return (
      <div className="flex-1 page-gradient flex items-center justify-center">
        <div className="flex flex-col items-center gap-4 text-center px-8">
          <Music size={48} className="text-th-text-disabled" />
          <p className="text-th-text-primary font-semibold text-lg">
            {t("playlist.loadFailed")}
          </p>
          <p className="text-th-text-muted text-sm max-w-md">{error}</p>
          <button
            onClick={onBack}
            className="mt-2 px-6 py-2 bg-th-text-primary text-th-base rounded-full text-sm font-bold hover:scale-105 transition-transform"
          >
            {t("common:goBack")}
          </button>
        </div>
      </div>
    );
  }

  return (
    <div className="flex-1 page-gradient overflow-y-auto scrollbar-thin scrollbar-thumb-th-button scrollbar-track-transparent">
      <div className="relative">
        <CoverBanner src={getTidalImageUrl(effectiveInfo?.image, 640)} />
        <PageContainer>
          <div className="px-8 pb-8 pt-8 flex items-end gap-7 relative z-10">
            <div className="relative shrink-0 cover-glow">
              <div className="w-[232px] h-[232px] rounded-lg overflow-hidden bg-th-surface-hover flex items-center justify-center">
                {effectiveInfo?.image ? (
                  <TidalImage
                    src={getTidalImageUrl(effectiveInfo!.image, 640)}
                    alt={displayTitle}
                    type="playlist"
                    className="w-full h-full"
                  />
                ) : (
                  <Music size={56} className="text-th-text-faint" />
                )}
              </div>
            </div>
            <div className="flex flex-col gap-2 pb-1 min-w-0">
              <span className="text-[12px] font-bold text-th-text-secondary uppercase tracking-widest">
                {t("common:media.playlist")}
              </span>
              <h1 className="text-[42px] font-extrabold text-th-text-primary leading-tight tracking-tight line-clamp-2 wrap-break-word">
                {displayTitle}
              </h1>
              {displayCreator && (
                <div className="mt-2 text-[14px] text-th-text-primary font-semibold truncate">
                  {displayCreator}
                </div>
              )}
              {displayDescription && (
                <div className="mt-1 max-w-[800px]">
                  <p className="text-[14px] text-th-text-muted line-clamp-2">
                    {displayDescription}
                  </p>
                  {descriptionIsLong && (
                    <button
                      onClick={() => setShowDescriptionModal(true)}
                      className="text-[13px] text-th-text-primary font-semibold hover:underline mt-1"
                    >
                      {t("common:readMore")}
                    </button>
                  )}
                </div>
              )}
              <div className="text-[12px] text-th-text-muted uppercase tracking-wide mt-2">
                <span>
                  {playlistCountLabel(
                    displayTrackCount,
                    effectiveInfo?.numberOfVideos,
                  )}
                </span>
                {metaDuration != null && metaDuration > 0 && (
                  <span> ({formatTotalDuration(metaDuration)})</span>
                )}
              </div>
            </div>
          </div>

          {/* Play Controls */}
          <div className="px-8 py-5 flex items-center justify-between relative z-10">
            {/* Left — Play & Shuffle buttons */}
            <div className="flex items-center gap-3">
              <SourcePlayButton
                sourceType="playlist"
                sourceId={playlistId}
                onPlay={handlePlayAll}
              />
              <button
                onClick={handleShuffle}
                className="flex items-center gap-2 px-6 py-2.5 bg-th-button/40 text-th-text-primary font-bold text-sm rounded-full hover:bg-th-button/60 hover:scale-[1.03] transition-[transform,filter,background-color] duration-150"
              >
                <Shuffle size={18} />
                {t("common:shufflePlay")}
              </button>
            </div>
            {/* Right — labelled action buttons */}
            <div className="flex items-end gap-6 relative">
              {!effectiveInfo?.isUserPlaylist && (
                <button
                  onClick={handleToggleFavorite}
                  className={`flex flex-col items-center gap-1.5 transition-colors ${
                    playlistFavorited
                      ? "text-th-accent hover:brightness-110"
                      : "text-th-text-muted hover:text-th-text-primary"
                  }`}
                  title={
                    playlistFavorited
                      ? t("common:removeFromFavorites")
                      : t("common:addToFavorites")
                  }
                  aria-label={
                    playlistFavorited
                      ? t("playlist.unfavorite")
                      : t("playlist.favorite")
                  }
                >
                  <Heart
                    size={22}
                    fill={playlistFavorited ? "currentColor" : "none"}
                    strokeWidth={playlistFavorited ? 0 : 2}
                  />
                  <span className="text-[11px] font-medium">
                    {playlistFavorited ? t("playlist.added") : t("action.add")}
                  </span>
                </button>
              )}

              {effectiveInfo?.isUserPlaylist && (
                <>
                  <button
                    onClick={() => setShowEditModal(true)}
                    disabled={!accessType}
                    className="flex flex-col items-center gap-1.5 text-th-text-muted enabled:hover:text-th-text-primary disabled:opacity-50 transition-colors"
                    title={t("common:editPlaylist")}
                    aria-label={t("common:editPlaylist")}
                  >
                    <Pencil size={22} />
                    <span className="text-[11px] font-medium">
                      {t("action.edit")}
                    </span>
                  </button>
                  {accessType && (
                    <button
                      onClick={handleToggleAccess}
                      className={`flex flex-col items-center gap-1.5 transition-colors ${
                        isPublic
                          ? "text-th-accent hover:brightness-110"
                          : "text-th-text-muted hover:text-th-text-primary"
                      }`}
                      title={
                        isPublic
                          ? t("playlist.makePrivate")
                          : t("playlist.makePublic")
                      }
                      aria-label={
                        isPublic
                          ? t("playlist.makePlaylistPrivate")
                          : t("playlist.makePlaylistPublic")
                      }
                    >
                      {isPublic ? <Unlock size={22} /> : <Lock size={22} />}
                      <span className="text-[11px] font-medium">
                        {isPublic
                          ? t("playlist.public")
                          : t("playlist.private")}
                      </span>
                    </button>
                  )}
                </>
              )}

              <button
                onClick={handleShare}
                className="flex flex-col items-center gap-1.5 text-th-text-muted hover:text-th-text-primary transition-colors"
                title={t("action.copyShareLink")}
                aria-label={t("playlist.share")}
              >
                <Share size={22} />
                <span className="text-[11px] font-medium">
                  {t("common:share")}
                </span>
              </button>

              <button
                onClick={(e) => {
                  e.stopPropagation();
                  setContextMenu({ x: e.clientX, y: e.clientY });
                }}
                className="flex flex-col items-center gap-1.5 text-th-text-muted hover:text-th-text-primary transition-colors"
                title={t("common:moreOptions")}
                aria-label={t("common:moreOptions")}
              >
                <MoreHorizontal size={22} />
                <span className="text-[11px] font-medium">
                  {t("action.more")}
                </span>
              </button>

              {contextMenu && (
                <MediaContextMenu
                  cursorPosition={contextMenu}
                  item={playlistMediaItem}
                  onClose={() => setContextMenu(null)}
                />
              )}
            </div>
          </div>
        </PageContainer>
      </div>

      <PageContainer>
        {/* Search / Filter bar */}
        <div className="px-8 pb-4">
          <DebouncedFilterInput
            placeholder={t("playlist.filter")}
            onChange={setSearchQuery}
            onFocus={handleSearchFocus}
          />
        </div>

        <div className="px-8 pb-8">
          <TrackSelectionProvider
            scopeId={`playlist:${playlistId}`}
            options={selectionOptions}
          >
            <TrackList
              tracks={filteredTracks}
              onPlay={handlePlayTrack}
              onLoadMore={isFiltering ? undefined : loadMore}
              hasMore={isFiltering ? false : hasMore}
              loadingMore={isFiltering ? false : loadingMore}
              trackDisplayNumbers={displayNumbers}
              showDateAdded={!!effectiveInfo?.isUserPlaylist}
              showArtist={true}
              showAlbum={true}
              showCover={true}
              context="playlist"
              playlistId={playlistId}
              isUserPlaylist={effectiveInfo?.isUserPlaylist}
              sortable
              sortColumn={sortColumn}
              sortDirection={sortDirection}
              onSort={handleSort}
              sortLoading={sortLoading}
              onTrackRemoved={(index) => {
                const removed = filteredTracks[index];
                if (removed) dropEntries([removed]);
              }}
              virtualize
              selectAllTotal={isFiltering ? undefined : selectAllTotal}
              filtered={isFiltering}
              inCollection={inPlaylist}
              reorder={reorder}
            />
          </TrackSelectionProvider>

          {/* Recommended Tracks */}
          {tracks.length > 0 && !hasMore && visibleRecs.length > 0 && (
            <div className="mt-10">
              <h2 className="text-[18px] font-bold text-th-text-primary mb-4">
                {t("playlist.recommended")}
              </h2>
              <TrackList
                tracks={visibleRecs}
                onPlay={handlePlayRec}
                showArtist={true}
                showAlbum={true}
                showCover={true}
                context="playlist"
                onAddToCurrentPlaylist={handleAddRecToPlaylist}
              />
              <div className="flex justify-end mt-6">
                <button
                  onClick={handleRefreshRecs}
                  disabled={loadingRecs}
                  className="flex items-center gap-2 px-5 py-2 bg-th-button text-th-text-primary font-semibold text-sm rounded-full hover:bg-th-button-hover hover:scale-[1.03] transition-[transform,background-color] duration-150 disabled:opacity-50"
                >
                  <RefreshCw
                    size={16}
                    className={loadingRecs ? "animate-spin" : ""}
                  />
                  {t("common:refresh")}
                </button>
              </div>
            </div>
          )}

          {tracks.length === 0 && (
            <div className="py-16 text-center">
              <Music size={48} className="text-th-text-disabled mx-auto mb-4" />
              <p className="text-th-text-primary font-semibold text-lg mb-2">
                {t("playlist.empty")}
              </p>
              <p className="text-th-text-muted text-sm">
                {t("playlist.emptyHint")}
              </p>
            </div>
          )}
        </div>
      </PageContainer>

      {/* Description Modal */}
      {showDescriptionModal && displayDescription && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-sm"
          onClick={() => setShowDescriptionModal(false)}
        >
          <div
            className="bg-th-elevated rounded-xl shadow-2xl border border-th-modal-edge max-w-[700px] w-[90%] max-h-[80vh] flex flex-col overflow-hidden"
            onClick={(e) => e.stopPropagation()}
            style={{ animation: "slideUp 0.2s ease-out" }}
          >
            {/* Header: cover + title + close */}
            <div className="flex items-center gap-3 px-6 pt-5 pb-4">
              <div className="w-11 h-11 shrink-0 rounded overflow-hidden bg-th-surface-hover">
                {effectiveInfo?.image ? (
                  <TidalImage
                    src={getTidalImageUrl(effectiveInfo!.image, 160)}
                    alt={displayTitle}
                    type="playlist"
                    className="w-full h-full"
                  />
                ) : (
                  <div className="w-full h-full flex items-center justify-center">
                    <Music size={20} className="text-th-text-faint" />
                  </div>
                )}
              </div>
              <div className="flex-1 min-w-0">
                <h3 className="text-[15px] font-bold text-th-text-primary leading-tight truncate">
                  {displayTitle}
                </h3>
                <p className="text-[13px] text-th-text-muted">
                  {t("playlist.description")}
                </p>
              </div>
              <button
                onClick={() => setShowDescriptionModal(false)}
                className="w-8 h-8 shrink-0 rounded-full flex items-center justify-center hover:bg-th-inset transition-colors text-th-text-muted hover:text-th-text-primary"
              >
                <X size={18} />
              </button>
            </div>

            {/* Description text */}
            <div className="px-6 pb-6 overflow-y-auto custom-scrollbar">
              {displayDescription
                .split(/\n\n|\n/)
                .filter((p) => p.trim())
                .map((paragraph, i) => (
                  <p
                    key={i}
                    className="text-[14px] text-th-text-secondary leading-[1.7] mb-4 last:mb-0"
                  >
                    {paragraph}
                  </p>
                ))}
            </div>
          </div>
        </div>
      )}

      {showEditModal && effectiveInfo && (
        <EditPlaylistModal
          playlist={{
            uuid: playlistId,
            title: storedName,
            description: effectiveInfo.description,
            image: effectiveInfo.image,
            accessType,
          }}
          onClose={() => setShowEditModal(false)}
          onUpdated={(updated) => {
            if (updated.accessType) setResolvedAccessType(updated.accessType);
            setFetchedInfo({
              ...effectiveInfo,
              title: updated.title,
              description: updated.description,
              isUserPlaylist: true,
            });
          }}
        />
      )}
    </div>
  );
}
