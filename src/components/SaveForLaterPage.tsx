import type { ParseKeys } from "i18next";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useAtom, useStore } from "jotai";
import { useTranslation } from "react-i18next";
import { getSaveForLaterIds, getSaveForLaterPage } from "../api/tidal";
import {
  saveForLaterKeysAtom,
  saveForLaterLoadedAtom,
} from "../atoms/saveForLater";
import { useNavigation } from "../hooks/useNavigation";
import { useMediaPlay } from "../hooks/useMediaPlay";
import { usePlaybackActions } from "../hooks/usePlaybackActions";
import { useFavorites } from "../hooks/useFavorites";
import { useSaveForLater } from "../hooks/useSaveForLater";
import { useToast } from "../contexts/ToastContext";
import i18n from "../i18n";
import { safeErrorMessage } from "../lib/errorUtils";
import {
  KIND_LABEL_KEYS,
  SAVE_FOR_LATER_FILTERS,
  parseSaveForLaterPage,
  refFromKey,
  saveForLaterKey,
  type SavedItem,
  type SavedKind,
} from "../lib/saveForLater";
import {
  buildMediaItem,
  getItemImage,
  getItemSubtitle,
  getItemTitle,
} from "../utils/itemHelpers";
import type { MediaItemType, Track } from "../types";
import MediaGrid, {
  MediaGridEmpty,
  MediaGridError,
  MediaGridSkeleton,
} from "./MediaGrid";
import MediaCard from "./MediaCard";
import MediaContextMenu from "./MediaContextMenu";
import TrackContextMenu from "./TrackContextMenu";
import PageContainer from "./PageContainer";

type Filter = "all" | SavedKind;
type Position = { x: number; y: number };

const NONE_SAVED_KEYS: Record<SavedKind, ParseKeys<"library">> = {
  album: "saveForLater.noAlbums",
  track: "saveForLater.noTracks",
  artist: "saveForLater.noArtists",
  playlist: "saveForLater.noPlaylists",
  mix: "saveForLater.noMixes",
  video: "saveForLater.noVideos",
};

export default function SaveForLaterPage() {
  const { t } = useTranslation(["library", "common"]);
  const store = useStore();
  const [keys, setKeys] = useAtom(saveForLaterKeysAtom);
  const {
    navigateToAlbum,
    navigateToPlaylist,
    navigateToMix,
    navigateToArtist,
  } = useNavigation();
  const playMedia = useMediaPlay();
  const { playFromSource } = usePlaybackActions();
  const {
    favoriteTrackIds,
    addFavoriteTrack,
    removeFavoriteTrack,
    favoriteAlbumIds,
    addFavoriteAlbum,
    removeFavoriteAlbum,
    favoritePlaylistUuids,
    addFavoritePlaylist,
    removeFavoritePlaylist,
    favoriteMixIds,
    addFavoriteMix,
    removeFavoriteMix,
  } = useFavorites();
  const { unsave } = useSaveForLater();
  const { showToast } = useToast();

  const [items, setItems] = useState<SavedItem[]>([]);
  const [hasMore, setHasMore] = useState(false);
  const [pagesLoaded, setPagesLoaded] = useState(0);
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState<Filter>("all");
  const [mediaMenu, setMediaMenu] = useState<{
    item: MediaItemType;
    position: Position;
  } | null>(null);
  const [trackMenu, setTrackMenu] = useState<{
    track: Track;
    index: number;
    position: Position;
  } | null>(null);

  const mountedRef = useRef(true);
  const inFlightRef = useRef(false);
  const cursorRef = useRef<string | null>(null);
  const pageKeysRef = useRef(new Set<string>());
  const [sentinelNode, setSentinelNode] = useState<HTMLDivElement | null>(null);

  const fetchPage = useCallback(
    async (cursor: string | null) => {
      if (inFlightRef.current) return;
      inFlightRef.current = true;
      const first = cursor === null;
      if (!first) setLoadingMore(true);
      try {
        const page = parseSaveForLaterPage(await getSaveForLaterPage(cursor));
        if (!mountedRef.current) return;
        setItems((prev) => {
          const seen = new Set(prev.map((i) => i.key));
          const fresh = page.items.filter((i) => {
            if (seen.has(i.key)) return false;
            seen.add(i.key);
            return true;
          });
          return [...prev, ...fresh];
        });
        const pageKeys = page.items.map((i) => i.key);
        for (const k of pageKeys) pageKeysRef.current.add(k);
        setKeys((prev) => (prev ? new Set([...prev, ...pageKeys]) : prev));
        cursorRef.current = page.nextCursor;
        setHasMore(page.nextCursor !== null);
        setPagesLoaded((n) => n + 1);
      } catch (err) {
        if (!mountedRef.current) return;
        if (first)
          setError(
            safeErrorMessage(err, i18n.t("library:saveForLater.loadFailed")),
          );
        else console.error("Failed to load more Save for Later items:", err);
        cursorRef.current = null;
        setHasMore(false);
      } finally {
        inFlightRef.current = false;
        if (mountedRef.current) {
          setLoading(false);
          setLoadingMore(false);
        }
      }
    },
    [setKeys],
  );

  useEffect(() => {
    mountedRef.current = true;
    fetchPage(null);
    return () => {
      mountedRef.current = false;
    };
  }, [fetchPage]);

  useEffect(() => {
    if (store.get(saveForLaterKeysAtom) !== null) return;
    getSaveForLaterIds()
      .then((refs) => {
        if (!mountedRef.current) return;
        const ids = refs.map(saveForLaterKey);
        const known = store.get(saveForLaterKeysAtom) ?? [];
        store.set(saveForLaterLoadedAtom, [
          ...known,
          ...pageKeysRef.current,
          ...ids,
        ]);
      })
      .catch((err) => console.error("Failed to load Save for Later IDs:", err));
  }, [store]);

  const loadMore = useCallback(() => {
    if (cursorRef.current) fetchPage(cursorRef.current);
  }, [fetchPage]);

  useEffect(() => {
    const sentinel = sentinelNode;
    if (!sentinel) return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries[0]?.isIntersecting) loadMore();
      },
      { rootMargin: "200px" },
    );
    observer.observe(sentinel);
    return () => observer.disconnect();
  }, [loadMore, sentinelNode, pagesLoaded]);

  const present = useMemo(
    () => items.filter((i) => keys === null || keys.has(i.key)),
    [items, keys],
  );
  const visible = useMemo(
    () =>
      filter === "all" ? present : present.filter((i) => i.kind === filter),
    [present, filter],
  );
  const savedTracks = useMemo(
    () => visible.filter((i) => i.kind === "track").map((i) => i.raw),
    [visible],
  );

  const playItem = useCallback(
    (raw: SavedItem["raw"]) => {
      const media = buildMediaItem(raw);
      if (media) playMedia(media);
    },
    [playMedia],
  );

  const handleClick = (item: SavedItem) => {
    const { raw } = item;
    switch (item.kind) {
      case "album":
        navigateToAlbum(raw.id, {
          title: raw.title,
          cover: raw.cover,
          artistName: raw.artist?.name,
        });
        break;
      case "playlist":
        navigateToPlaylist(raw.uuid, {
          title: raw.title,
          image: raw.squareImage,
        });
        break;
      case "mix":
        navigateToMix(raw.mixId, {
          title: raw.title,
          image: getItemImage(raw),
          subtitle: raw.subTitle,
        });
        break;
      case "artist":
        navigateToArtist(raw.id, { name: raw.name, picture: raw.picture });
        break;
      case "video":
        playItem(raw);
        break;
      case "track":
        playFromSource(raw, savedTracks, {
          source: {
            type: "save-for-later",
            id: "save-for-later",
            name: "Save for Later",
            allTracks: savedTracks,
          },
        });
        break;
    }
  };

  const removeItem = (item: SavedItem) => {
    const title = getItemTitle(item.raw);
    unsave(refFromKey(item.key))
      .then(() => showToast(t("common:saveForLater.removed", { title })))
      .catch(() => showToast(t("common:saveForLater.failed"), "error"));
  };

  const openMenu = (e: React.MouseEvent, item: SavedItem) => {
    const position = { x: e.clientX, y: e.clientY };
    if (item.kind === "track") {
      e.preventDefault();
      e.stopPropagation();
      setTrackMenu({
        track: item.raw,
        index: savedTracks.indexOf(item.raw),
        position,
      });
      return;
    }
    const media = buildMediaItem(item.raw);
    if (!media) return;
    e.preventDefault();
    e.stopPropagation();
    setMediaMenu({ item: media, position });
  };

  const favoriteProps = (item: SavedItem) => {
    const { raw } = item;
    const toggle = (isFav: boolean, add: () => void, remove: () => void) => ({
      isFavorited: isFav,
      onFavoriteToggle: (e: React.MouseEvent) => {
        e.stopPropagation();
        if (isFav) remove();
        else add();
      },
    });
    switch (item.kind) {
      case "track":
        return toggle(
          favoriteTrackIds.has(raw.id),
          () => addFavoriteTrack(raw.id, raw),
          () => removeFavoriteTrack(raw.id),
        );
      case "album":
        return toggle(
          favoriteAlbumIds.has(raw.id),
          () => addFavoriteAlbum(raw.id, raw),
          () => removeFavoriteAlbum(raw.id),
        );
      case "playlist":
        return toggle(
          favoritePlaylistUuids.has(raw.uuid),
          () => addFavoritePlaylist(raw.uuid, raw),
          () => removeFavoritePlaylist(raw.uuid),
        );
      case "mix":
        return toggle(
          favoriteMixIds.has(raw.mixId),
          () => {
            const img = getItemImage(raw);
            addFavoriteMix(raw.mixId, {
              id: raw.mixId,
              title: getItemTitle(raw),
              subTitle: getItemSubtitle(raw),
              mixType: raw.type || raw.mixType,
              images: img
                ? { SMALL: { url: img }, MEDIUM: { url: img } }
                : undefined,
            });
          },
          () => removeFavoriteMix(raw.mixId),
        );
      default:
        return {};
    }
  };

  const waiting = !loading && !error && visible.length === 0 && hasMore;
  const sentinel = <div ref={setSentinelNode} className="h-1" />;

  return (
    <div className="flex-1 page-gradient min-h-full">
      <PageContainer className="px-8 py-10">
        <h1 className="text-[32px] font-bold text-th-text-primary tracking-tight mb-6">
          {t("common:saveForLater.page")}
        </h1>

        <div className="flex gap-1.5 overflow-x-auto no-scrollbar mb-6">
          {SAVE_FOR_LATER_FILTERS.map((f) => (
            <button
              key={f.id}
              onClick={() => setFilter(f.id)}
              className={`px-2.5 py-1 rounded-full text-sm font-medium whitespace-nowrap transition-colors duration-150 ${
                filter === f.id
                  ? "bg-th-accent/15 text-th-accent"
                  : "bg-th-hl-med hover:bg-th-inset text-th-text-secondary"
              }`}
            >
              {t(f.labelKey, { ns: "common" })}
            </button>
          ))}
        </div>

        {loading ? (
          <MediaGridSkeleton />
        ) : error ? (
          <MediaGridError error={error} />
        ) : waiting ? (
          <>
            {sentinel}
            <MediaGridSkeleton />
          </>
        ) : present.length === 0 ? (
          <MediaGridEmpty
            message={t("saveForLater.empty")}
            hint={t("saveForLater.emptyHint")}
          />
        ) : filter !== "all" && visible.length === 0 ? (
          <MediaGridEmpty message={t(NONE_SAVED_KEYS[filter])} />
        ) : (
          <MediaGrid>
            {visible.map((item) => {
              const playable = item.kind !== "video";
              return (
                <MediaCard
                  key={item.key}
                  item={item.raw}
                  eyebrow={
                    filter === "all"
                      ? t(KIND_LABEL_KEYS[item.kind], { ns: "common" })
                      : undefined
                  }
                  isArtist={item.kind === "artist"}
                  showPlayButton={playable}
                  onPlay={
                    playable
                      ? (e) => {
                          e.stopPropagation();
                          if (item.kind === "track") handleClick(item);
                          else playItem(item.raw);
                        }
                      : undefined
                  }
                  onClick={() => handleClick(item)}
                  onContextMenu={(e) => openMenu(e, item)}
                  onMoreClick={(e) => openMenu(e, item)}
                  onRemove={() => removeItem(item)}
                  removeLabel={t("common:saveForLater.remove")}
                  {...favoriteProps(item)}
                />
              );
            })}
          </MediaGrid>
        )}

        {!loading && !error && hasMore && !waiting && sentinel}
        {loadingMore && !waiting && (
          <div className="mt-4">
            <MediaGridSkeleton count={6} />
          </div>
        )}
      </PageContainer>

      {mediaMenu && (
        <MediaContextMenu
          item={mediaMenu.item}
          cursorPosition={mediaMenu.position}
          onClose={() => setMediaMenu(null)}
        />
      )}
      {trackMenu && (
        <TrackContextMenu
          track={trackMenu.track}
          index={trackMenu.index}
          cursorPosition={trackMenu.position}
          anchorRef={{ current: null }}
          onClose={() => setTrackMenu(null)}
        />
      )}
    </div>
  );
}
