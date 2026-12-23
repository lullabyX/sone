import { useState, useEffect, useRef, useCallback } from "react";
import { useTranslation } from "react-i18next";
import { Heart } from "lucide-react";
import i18n from "../i18n";
import { usePlaySource } from "../hooks/usePlaySource";
import { useMediaPlay } from "../hooks/useMediaPlay";
import { useNavigation } from "../hooks/useNavigation";
import { usePageTitle } from "../hooks/usePageTitle";
import { useFavorites } from "../hooks/useFavorites";
import { useRestoreLoader } from "../hooks/useRestoreLoader";
import { getPageSection, getArtistViewAll } from "../api/tidal";
import { safeErrorMessage } from "../lib/errorUtils";
import { type MediaItemType } from "../types";
import MediaContextMenu from "./MediaContextMenu";
import MediaCard from "./MediaCard";
import MediaGrid, {
  MediaGridSkeleton,
  MediaGridError,
  MediaGridEmpty,
  MediaCardSkeleton,
} from "./MediaGrid";
import PageContainer from "./PageContainer";
import {
  getItemTitle,
  getItemSubtitle,
  getItemImage,
  getItemId,
  isArtistItem,
  isTrackItem,
  isMixItem,
  isMyTracksItem,
  buildMediaItem,
  getArtistAlbumSubtitle,
} from "../utils/itemHelpers";

const PAGE_SIZE = 50;

interface ViewAllPageProps {
  title: string;
  apiPath: string;
  artistId?: number;
  onBack: () => void;
}

export default function ViewAllPage({
  title,
  apiPath,
  artistId,
}: ViewAllPageProps) {
  const { t } = useTranslation();
  const playSource = usePlaySource();
  const playMedia = useMediaPlay();
  const {
    navigateToAlbum,
    navigateToPlaylist,
    navigateToArtist,
    navigateToMix,
    navigateToFavorites,
  } = useNavigation();
  const {
    favoriteVideoIds,
    addFavoriteVideo,
    removeFavoriteVideo,
    favoriteAlbumIds,
    addFavoriteAlbum,
    removeFavoriteAlbum,
    followedArtistIds,
    followArtist,
    unfollowArtist,
    favoritePlaylistUuids,
    addFavoritePlaylist,
    removeFavoritePlaylist,
    favoriteMixIds,
    addFavoriteMix,
    removeFavoriteMix,
  } = useFavorites();

  const [items, setItems] = useState<any[]>([]);
  const [ownTitle, setOwnTitle] = useState<string>();
  const heading = usePageTitle(title, ownTitle);
  const [loading, setLoading] = useState(true);
  const [hasMore, setHasMore] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const hasLoadedRef = useRef(false);
  const loadingMoreRef = useRef(false);
  const sentinelRef = useRef<HTMLDivElement | null>(null);

  // Context menu state
  const [contextMenu, setContextMenu] = useState<{
    item: MediaItemType;
    position: { x: number; y: number };
  } | null>(null);

  const handleContextMenu = useCallback((e: React.MouseEvent, item: any) => {
    const mediaItem = buildMediaItem(item);
    if (mediaItem) {
      e.preventDefault();
      e.stopPropagation();
      setContextMenu({
        item: mediaItem,
        position: { x: e.clientX, y: e.clientY },
      });
    }
  }, []);

  useEffect(() => {
    if (hasLoadedRef.current) return;
    hasLoadedRef.current = true;

    const loadData = async () => {
      try {
        if (artistId) {
          const data = await getArtistViewAll(artistId, apiPath, 0, PAGE_SIZE);
          setItems(data.items);
          setOwnTitle(data.title);
          setHasMore(data.hasMore);
        } else {
          const result = await getPageSection(apiPath);
          const allItems = result.sections.flatMap((s) =>
            Array.isArray(s.items) ? s.items : [],
          );
          setItems(allItems);
          setOwnTitle(result.title);
        }
      } catch (err: any) {
        console.error("Failed to load page section:", err);
        setError(safeErrorMessage(err, i18n.t("browse:page.loadFailed")));
      }
      setLoading(false);
    };

    loadData();
  }, [apiPath, artistId]);

  const handleLoadMore = useCallback(async () => {
    if (loadingMoreRef.current || !hasMore || !artistId) return;
    loadingMoreRef.current = true;
    setLoadingMore(true);
    try {
      const data = await getArtistViewAll(
        artistId,
        apiPath,
        items.length,
        PAGE_SIZE,
      );
      setItems((prev) => [...prev, ...data.items]);
      setHasMore(data.hasMore);
    } catch (err) {
      console.error("[ViewAllPage] load more error:", err);
    } finally {
      loadingMoreRef.current = false;
      setLoadingMore(false);
    }
  }, [artistId, apiPath, items.length, hasMore]);

  // Lets an in-flight scroll restore pull the pages it needs directly, rather
  // than the viewport tripping the pagination sentinel page by page.
  useRestoreLoader(handleLoadMore, hasMore);

  useEffect(() => {
    if (!artistId) return;
    const sentinel = sentinelRef.current;
    if (!sentinel) return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries[0]?.isIntersecting && hasMore) {
          handleLoadMore();
        }
      },
      { rootMargin: "200px" },
    );
    observer.observe(sentinel);
    return () => observer.disconnect();
  }, [artistId, hasMore, handleLoadMore, items.length]);

  const handleItemClick = (item: any) => {
    if (isMyTracksItem(item)) {
      navigateToFavorites();
      return;
    }
    const mediaItem = buildMediaItem(item);
    if (mediaItem?.type === "video") {
      playMedia(mediaItem);
      return;
    }
    if (isTrackItem(item)) {
      void playSource(
        {
          meta: { type: "view-all", id: title, name: heading },
          loaded: items,
          include: (t) => isTrackItem(t),
          dedupe: !!artistId,
          hasMore: !!artistId && hasMore,
          fetchPage: artistId
            ? (offset) => getArtistViewAll(artistId, apiPath, offset, PAGE_SIZE)
            : undefined,
        },
        { startAt: item },
      );
    } else if (isArtistItem(item)) {
      navigateToArtist(item.id, {
        name: item.name || getItemTitle(item),
        picture: item.picture,
      });
    } else if (isMixItem(item)) {
      const mixId = item.mixId || item.id?.toString();
      if (mixId) {
        navigateToMix(mixId, {
          title: getItemTitle(item),
          image: getItemImage(item),
          subtitle: getItemSubtitle(item),
        });
      }
    } else if (item.uuid) {
      navigateToPlaylist(item.uuid, {
        title: item.title,
        image: item.squareImage || item.image,
        description: item.description,
        creatorName:
          item.creator?.name || (item.creator?.id === 0 ? "TIDAL" : undefined),
        numberOfTracks: item.numberOfTracks,
      });
    } else if (item.id) {
      navigateToAlbum(item.id, {
        title: item.title,
        cover: item.cover,
        artistName: item.artist?.name || item.artists?.[0]?.name,
      });
    }
  };

  const hasArtists =
    items.length > 0 && items.every((item) => isArtistItem(item));
  const hasMixes = items.length > 0 && items.every((item) => isMixItem(item));

  const getFavoriteProps = (item: any) => {
    // A deep link has no favorite state; its string id would otherwise reach
    // the album-favorite branch below.
    if (isMyTracksItem(item)) return {};
    if (buildMediaItem(item)?.type === "video" && item.id) {
      return {
        isFavorited: favoriteVideoIds.has(item.id),
        onFavoriteToggle: (e: React.MouseEvent) => {
          e.stopPropagation();
          if (favoriteVideoIds.has(item.id)) removeFavoriteVideo(item.id);
          else addFavoriteVideo(item.id);
        },
      };
    }
    if (isArtistItem(item) && item.id) {
      return {
        isFavorited: followedArtistIds.has(item.id),
        onFavoriteToggle: (e: React.MouseEvent) => {
          e.stopPropagation();
          if (followedArtistIds.has(item.id)) unfollowArtist(item.id);
          else
            followArtist(item.id, {
              id: item.id,
              name: item.name,
              picture: item.picture,
              artworkId: item.artworkId,
              selectedAlbumCoverFallback: item.selectedAlbumCoverFallback,
            });
        },
      };
    }
    if (isMixItem(item)) {
      const mixId = item.mixId || item.id?.toString();
      if (mixId) {
        return {
          isFavorited: favoriteMixIds.has(mixId),
          onFavoriteToggle: (e: React.MouseEvent) => {
            e.stopPropagation();
            if (favoriteMixIds.has(mixId)) removeFavoriteMix(mixId);
            else addFavoriteMix(mixId);
          },
        };
      }
    }
    if (item.uuid) {
      return {
        isFavorited: favoritePlaylistUuids.has(item.uuid),
        onFavoriteToggle: (e: React.MouseEvent) => {
          e.stopPropagation();
          if (favoritePlaylistUuids.has(item.uuid))
            removeFavoritePlaylist(item.uuid);
          else addFavoritePlaylist(item.uuid, item);
        },
      };
    }
    if (!isTrackItem(item) && item.id) {
      return {
        isFavorited: favoriteAlbumIds.has(item.id),
        onFavoriteToggle: (e: React.MouseEvent) => {
          e.stopPropagation();
          if (favoriteAlbumIds.has(item.id)) removeFavoriteAlbum(item.id);
          else addFavoriteAlbum(item.id, item);
        },
      };
    }
    return {};
  };

  return (
    <div className="flex-1 page-gradient min-h-full">
      <PageContainer className="px-6 py-8">
        {/* Header */}
        <div className="flex items-center gap-4 mb-8">
          <h1 className="min-w-0 text-[32px] font-bold text-th-text-primary tracking-tight wrap-break-word">
            {heading}
          </h1>
        </div>

        {loading && <MediaGridSkeleton />}

        {error && <MediaGridError error={error} />}

        {!loading && !error && items.length === 0 && <MediaGridEmpty />}

        {!loading && !error && items.length > 0 && (
          <MediaGrid>
            {items.map((item: any) => {
              const favProps = getFavoriteProps(item);
              const mediaItem = buildMediaItem(item);
              const myTracks = isMyTracksItem(item);
              return (
                <MediaCard
                  key={getItemId(item)}
                  item={item}
                  onClick={() => handleItemClick(item)}
                  onContextMenu={
                    myTracks ? undefined : (e) => handleContextMenu(e, item)
                  }
                  onPlay={
                    !hasArtists && !hasMixes && mediaItem
                      ? (e) => {
                          e.stopPropagation();
                          playMedia(mediaItem);
                        }
                      : undefined
                  }
                  isArtist={isArtistItem(item) || hasArtists}
                  showPlayButton={!myTracks && !hasArtists && !hasMixes}
                  showExplicit={artistId != null}
                  isFavorited={favProps.isFavorited}
                  onFavoriteToggle={favProps.onFavoriteToggle}
                  subtitleOverride={
                    artistId != null && mediaItem?.type === "album"
                      ? getArtistAlbumSubtitle(item, artistId)
                      : undefined
                  }
                  {...(myTracks && {
                    titleOverride: t("lovedTracks"),
                    subtitleOverride: t("collection"),
                    imageOverride: (
                      <div className="w-full h-full flex items-center justify-center bg-gradient-to-br from-[#450af5] via-[#8e2de2] to-[#00d2ff]">
                        <Heart size={40} className="text-white" fill="white" />
                      </div>
                    ),
                  })}
                />
              );
            })}
            {artistId &&
              loadingMore &&
              Array.from({ length: 6 }).map((_, i) => (
                <MediaCardSkeleton key={`sk-${i}`} />
              ))}
          </MediaGrid>
        )}

        {artistId && hasMore && !loading && !error && items.length > 0 && (
          <div ref={sentinelRef} aria-hidden className="h-px" />
        )}

        {/* Media context menu */}
        {contextMenu && (
          <MediaContextMenu
            item={contextMenu.item}
            cursorPosition={contextMenu.position}
            onClose={() => setContextMenu(null)}
          />
        )}
      </PageContainer>
    </div>
  );
}
