import { useRef, useState, useCallback } from "react";
import { useTranslation } from "react-i18next";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  Play,
  ChevronLeft,
  ChevronRight,
  Music,
  Heart,
  MoreHorizontal,
} from "lucide-react";
import { usePlaybackActions } from "../hooks/usePlaybackActions";
import { useMediaPlay } from "../hooks/useMediaPlay";
import { useNavigation } from "../hooks/useNavigation";
import { useFavorites } from "../hooks/useFavorites";
import { useGridColumns, fitRows, GRID_ROWS } from "../hooks/useGridColumns";
import {
  type HomeSection as HomeSectionType,
  type MediaItemType,
} from "../types";
import MediaContextMenu from "./MediaContextMenu";
import TrackContextMenu from "./TrackContextMenu";
import MediaCard from "./MediaCard";
import { TrackArtists } from "./TrackArtists";
import {
  getItemImage,
  getItemTitle,
  getItemSubtitle,
  getItemId,
  getItemType,
  isArtistItem,
  isTrackItem,
  isMixItem,
  isMyTracksItem,
  isMagazineItem,
  getMagazineData,
  buildMediaItem,
} from "../utils/itemHelpers";
import { getTidalPromoImageUrl } from "../types";
import TidalImage from "./TidalImage";
import ExplicitBadge from "./ExplicitBadge";
import AiBadge from "./AiBadge";
import { useContentPrefs } from "../hooks/useContentPrefs";
import { isContentBlocked } from "../lib/contentFilter";
import { cardScrollRef } from "../lib/containerColumns";

interface HomeSectionProps {
  section: HomeSectionType;
}

export default function HomeSection({ section }: HomeSectionProps) {
  const { t } = useTranslation();
  const { playFromSource } = usePlaybackActions();
  const playMedia = useMediaPlay();
  const {
    navigateToAlbum,
    navigateToPlaylist,
    navigateToViewAll,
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
    favoritePlaylistUuids,
    addFavoritePlaylist,
    removeFavoritePlaylist,
    followedArtistIds,
    followArtist,
    unfollowArtist,
    favoriteMixIds,
    addFavoriteMix,
    removeFavoriteMix,
  } = useFavorites();
  const scrollRef = useRef<HTMLDivElement>(null);
  const [canScrollLeft, setCanScrollLeft] = useState(false);
  const [canScrollRight, setCanScrollRight] = useState(true);

  // Context menu state
  const [contextMenu, setContextMenu] = useState<{
    item: MediaItemType;
    position: { x: number; y: number };
  } | null>(null);

  const items = Array.isArray(section.items) ? section.items : [];
  // The backend types a row from its first item, so a mixed row can arrive as
  // TRACK_LIST. Its section type is then a lie about every following item.
  const isMixedSection =
    new Set(items.map((i) => getItemType(i)).filter(Boolean)).size > 1;
  const typeHint = isMixedSection ? undefined : section.sectionType;

  const handleContextMenu = useCallback(
    (e: React.MouseEvent, item: any) => {
      const mediaItem = buildMediaItem(item, typeHint);
      if (mediaItem) {
        e.preventDefault();
        e.stopPropagation();
        setContextMenu({
          item: mediaItem,
          position: { x: e.clientX, y: e.clientY },
        });
      }
    },
    [typeHint],
  );

  if (items.length === 0) return null;

  const handleScroll = () => {
    const el = scrollRef.current;
    if (!el) return;
    setCanScrollLeft(el.scrollLeft > 10);
    setCanScrollRight(el.scrollLeft < el.scrollWidth - el.clientWidth - 10);
  };

  const scroll = (direction: "left" | "right") => {
    const el = scrollRef.current;
    if (!el) return;
    const scrollAmount = el.clientWidth + 16; // one full page + gap for exact card alignment
    el.scrollBy({
      left: direction === "left" ? -scrollAmount : scrollAmount,
      behavior: "smooth",
    });
  };

  const handleItemClick = (item: any, { ignoreRowType = false } = {}) => {
    const hint = ignoreRowType ? undefined : typeHint;
    if (isMyTracksItem(item)) {
      navigateToFavorites();
      return;
    }
    // MULTIPLE_TOP_PROMOTIONS and MAGAZINE cards reference their content by
    // `artifactId` + `type` (no id/uuid), so route them explicitly.
    const magazine = isMagazineItem(item);
    const promo = magazine ? getMagazineData(item) : item;
    if (promo?.artifactId && promo?.type) {
      const title = promo.shortHeader || promo.header || "";
      switch (promo.type) {
        case "PLAYLIST":
          navigateToPlaylist(promo.artifactId, {
            title,
            image: promo.imageURL ?? promo.imageId,
          });
          return;
        case "EXTURL":
          openUrl(promo.artifactId).catch(() => {});
          return;
        case "VIDEO":
          playMedia({
            type: "video",
            id: Number(promo.artifactId),
            title,
            imageId: promo.imageId,
          });
          return;
        case "ALBUM":
          navigateToAlbum(Number(promo.artifactId), {
            title,
            cover: promo.imageId,
          });
          return;
        case "ARTIST":
          navigateToArtist(Number(promo.artifactId), { name: title });
          return;
      }
    }
    if (magazine) return;
    const asMedia = buildMediaItem(item, hint);
    if (asMedia?.type === "video") {
      playMedia(asMedia);
      return;
    }
    if (isTrackItem(item, hint)) {
      const allTrackItems = items.filter((t: any) => isTrackItem(t, typeHint));
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      playFromSource(item as any, allTrackItems as any, {
        source: {
          type: "home-section",
          id: section.title,
          name: section.title,
          allTracks: allTrackItems as any,
        },
      });
    } else if (isMixItem(item, hint)) {
      // Mix or radio station - navigate to mix page
      const mixId = item.mixId || item.id?.toString();
      if (mixId) {
        navigateToMix(mixId, {
          title: getItemTitle(item),
          image: getItemImage(item),
          subtitle: getItemSubtitle(item),
          mixType: item.type || item.mixType,
        });
      }
    } else if (isArtistItem(item, hint)) {
      // Artist - navigate to artist page
      const artistId = item.id;
      if (artistId) {
        navigateToArtist(artistId, {
          name: item.name || getItemTitle(item),
          picture: item.picture,
        });
      }
    } else if (item.uuid) {
      // Playlist
      navigateToPlaylist(item.uuid, {
        title: item.title,
        image: item.squareImage || item.image,
        description: item.description,
        creatorName:
          item.creator?.name || (item.creator?.id === 0 ? "TIDAL" : undefined),
        numberOfTracks: item.numberOfTracks,
      });
    } else if (item.id) {
      // Album (fallback for items with id that aren't mix/artist)
      navigateToAlbum(item.id, {
        title: item.title,
        cover: item.cover,
        artistName: item.artist?.name || item.artists?.[0]?.name,
      });
    }
  };

  // The title check covers saved pages without a module id.
  const isCompactGrid =
    section.sectionType === "COMPACT_GRID_CARD" ||
    section.moduleId === "CONTINUE_LISTEN_TO" ||
    section.title === "Recently played";
  // Rendering a mixed row as a track list hands albums and playlists to
  // playFromSource, which cannot play them.
  const isTrackSection =
    section.sectionType === "TRACK_LIST" && !isCompactGrid && !isMixedSection;
  const isMultiPromo = section.sectionType === "MULTIPLE_TOP_PROMOTIONS";

  if (isTrackSection) {
    return <TrackListSection section={section} items={items} />;
  }

  if (isCompactGrid) {
    return (
      <CompactGridSection
        section={section}
        items={items}
        typeHint={typeHint}
        onItemClick={handleItemClick}
      />
    );
  }

  const contextItem: any = section.header;
  const contextImage = contextItem ? getItemImage(contextItem, 160) : "";
  const handleContextClick = () => {
    if (!contextItem) return;
    if (isTrackItem(contextItem)) {
      if (contextItem.album?.id) {
        navigateToAlbum(contextItem.album.id, {
          title: contextItem.album.title,
          cover: contextItem.album.cover,
        });
      }
      return;
    }
    // The row's type says nothing about the item it is based on.
    handleItemClick(contextItem, { ignoreRowType: true });
  };

  return (
    <section className="mb-8">
      {/* Header */}
      <div className="flex items-center justify-between gap-4 mb-4">
        {contextItem ? (
          <div
            onClick={handleContextClick}
            className="flex items-center gap-3 min-w-0 cursor-pointer group/context"
          >
            <div
              className={`w-12 h-12 flex-shrink-0 overflow-hidden bg-th-surface-hover ${
                isArtistItem(contextItem) ? "rounded-full" : "rounded"
              }`}
            >
              {contextImage && (
                <img
                  src={contextImage}
                  alt={getItemTitle(contextItem)}
                  className="w-full h-full object-cover"
                />
              )}
            </div>
            <div className="min-w-0">
              <p className="text-[13px] text-th-text-muted truncate">
                {section.title}
              </p>
              <div className="flex items-center gap-2 min-w-0">
                <h2 className="text-[22px] font-bold text-th-text-primary tracking-tight truncate min-w-0 group-hover/context:underline">
                  {getItemTitle(contextItem)}
                </h2>
                {contextItem.ai === true && <AiBadge />}
              </div>
            </div>
          </div>
        ) : (
          <h2 className="text-[22px] font-bold text-th-text-primary tracking-tight hover:underline cursor-pointer">
            {section.title}
          </h2>
        )}
        <div className="flex items-center gap-2 flex-shrink-0">
          {/* Scroll arrows */}
          <button
            onClick={() => scroll("left")}
            className={`w-8 h-8 rounded-full flex items-center justify-center transition-colors ${
              canScrollLeft
                ? "bg-th-inset hover:bg-th-inset-hover text-th-text-primary"
                : "text-th-text-disabled cursor-default"
            }`}
            disabled={!canScrollLeft}
          >
            <ChevronLeft size={18} />
          </button>
          <button
            onClick={() => scroll("right")}
            className={`w-8 h-8 rounded-full flex items-center justify-center transition-colors ${
              canScrollRight
                ? "bg-th-inset hover:bg-th-inset-hover text-th-text-primary"
                : "text-th-text-disabled cursor-default"
            }`}
            disabled={!canScrollRight}
          >
            <ChevronRight size={18} />
          </button>
          {section.hasMore && section.apiPath && (
            <button
              onClick={() => navigateToViewAll(section.title, section.apiPath!)}
              className="text-[13px] font-bold text-th-text-muted hover:text-th-text-primary uppercase tracking-wider transition-colors ml-2"
            >
              {t("viewAll")}
            </button>
          )}
        </div>
      </div>

      {/* Horizontal scroll row */}
      <div className="card-scroll" ref={cardScrollRef}>
        <div
          ref={scrollRef}
          onScroll={handleScroll}
          className="card-scroll-track pb-2"
        >
          {items.map((item: any) => {
            if (isMultiPromo || isMagazineItem(item)) {
              const promo = isMagazineItem(item) ? getMagazineData(item) : item;
              const promoTitle = promo.shortHeader || promo.header || "";
              const promoEyebrow = promo.shortHeader ? promo.header : undefined;
              return (
                <MediaCard
                  key={promo.artifactId ?? promoTitle}
                  item={item}
                  aspect="promo"
                  eyebrow={promoEyebrow}
                  titleOverride={promoTitle}
                  subtitleOverride={promo.shortSubHeader ?? ""}
                  imageOverride={
                    <TidalImage
                      src={getTidalPromoImageUrl(
                        promo.imageURL || promo.imageId,
                      )}
                      alt={promoTitle}
                      className="w-full max-w-none h-full object-cover transition-[width,height,margin] duration-500 group-hover:w-[105%] group-hover:h-[105%] group-hover:-mx-[2.5%] group-hover:-my-[1.8182%]"
                    />
                  }
                  showPlayButton={false}
                  onClick={() => handleItemClick(item)}
                  widthClass="card-scroll-item-promo"
                />
              );
            }
            const isVideo = buildMediaItem(item, typeHint)?.type === "video";
            const isArtist = isArtistItem(item, typeHint);
            const isMix = isMixItem(item, typeHint);
            const isTrack = isTrackItem(item, typeHint);
            const isPlaylist = !isArtist && !isMix && !isTrack && !!item.uuid;
            const isAlbum =
              !isVideo &&
              !isArtist &&
              !isMix &&
              !isTrack &&
              !item.uuid &&
              item.id;

            let isFavorited: boolean | undefined;
            let onFavoriteToggle: ((e: React.MouseEvent) => void) | undefined;

            if (isVideo && item.id) {
              isFavorited = favoriteVideoIds.has(item.id);
              onFavoriteToggle = (e) => {
                e.stopPropagation();
                if (favoriteVideoIds.has(item.id)) {
                  removeFavoriteVideo(item.id);
                } else {
                  addFavoriteVideo(item.id);
                }
              };
            } else if (isAlbum) {
              isFavorited = favoriteAlbumIds.has(item.id);
              onFavoriteToggle = (e) => {
                e.stopPropagation();
                if (favoriteAlbumIds.has(item.id)) {
                  removeFavoriteAlbum(item.id);
                } else {
                  addFavoriteAlbum(item.id, item);
                }
              };
            } else if (isArtist && item.id) {
              isFavorited = followedArtistIds.has(item.id);
              onFavoriteToggle = (e) => {
                e.stopPropagation();
                if (followedArtistIds.has(item.id)) {
                  unfollowArtist(item.id);
                } else {
                  followArtist(item.id, {
                    id: item.id,
                    name: item.name,
                    picture: item.picture,
                    artworkId: item.artworkId,
                    selectedAlbumCoverFallback: item.selectedAlbumCoverFallback,
                  });
                }
              };
            } else if (isPlaylist && item.uuid) {
              isFavorited = favoritePlaylistUuids.has(item.uuid);
              onFavoriteToggle = (e) => {
                e.stopPropagation();
                if (favoritePlaylistUuids.has(item.uuid)) {
                  removeFavoritePlaylist(item.uuid);
                } else {
                  addFavoritePlaylist(item.uuid, item);
                }
              };
            } else if (isMix) {
              const mixId = item.mixId || item.id?.toString();
              if (mixId) {
                isFavorited = favoriteMixIds.has(mixId);
                onFavoriteToggle = (e) => {
                  e.stopPropagation();
                  if (favoriteMixIds.has(mixId)) {
                    removeFavoriteMix(mixId);
                  } else {
                    const img = getItemImage(item);
                    addFavoriteMix(mixId, {
                      id: mixId,
                      title: getItemTitle(item),
                      subTitle: getItemSubtitle(item),
                      mixType: item.type || item.mixType,
                      images: img
                        ? { SMALL: { url: img }, MEDIUM: { url: img } }
                        : undefined,
                    });
                  }
                };
              }
            }

            const mediaItem = buildMediaItem(item, typeHint);
            const myTracks = isMyTracksItem(item);

            return (
              <MediaCard
                key={getItemId(item)}
                item={item}
                aspect={isVideo ? "video" : "square"}
                onClick={() => handleItemClick(item)}
                onContextMenu={
                  myTracks ? undefined : (e) => handleContextMenu(e, item)
                }
                onPlay={
                  mediaItem
                    ? (e) => {
                        e.stopPropagation();
                        playMedia(mediaItem);
                      }
                    : undefined
                }
                isArtist={isArtist}
                showExplicit
                isFavorited={isFavorited}
                onFavoriteToggle={onFavoriteToggle}
                widthClass={
                  isVideo ? "card-scroll-item-video" : "card-scroll-item"
                }
                {...(myTracks && {
                  titleOverride: t("lovedTracks"),
                  imageOverride: (
                    <div className="w-full h-full flex items-center justify-center bg-gradient-to-br from-[#450af5] via-[#8e2de2] to-[#00d2ff]">
                      <Heart size={40} className="text-white" fill="white" />
                    </div>
                  ),
                  showPlayButton: false,
                })}
              />
            );
          })}
        </div>
      </div>

      {/* Media context menu */}
      {contextMenu && (
        <MediaContextMenu
          item={contextMenu.item}
          cursorPosition={contextMenu.position}
          onClose={() => setContextMenu(null)}
        />
      )}
    </section>
  );
}

// Track list section - displayed as rows instead of cards
function TrackListSection({
  section,
  items,
}: {
  section: HomeSectionType;
  items: any[];
}) {
  const { t } = useTranslation();
  const { playFromSource } = usePlaybackActions();
  const { navigateToAlbum, navigateToViewAll, navigateToFavorites } =
    useNavigation();
  const contentPrefs = useContentPrefs();
  const [trackContextMenu, setTrackContextMenu] = useState<{
    track: any;
    index: number;
    position: { x: number; y: number };
  } | null>(null);

  // Exclude the Loved Tracks shortcut so it never enters the playback queue
  // as a fake track — its id is a URI string, not a numeric track id.
  const playableItems = items.filter((t: any) => !isMyTracksItem(t));

  const handlePlayTrack = (item: any, _index: number) => {
    if (isMyTracksItem(item)) {
      navigateToFavorites();
      return;
    }
    playFromSource(item, playableItems, {
      source: {
        type: "home-section",
        id: section.title,
        name: section.title,
        allTracks: playableItems,
      },
    });
  };

  const openTrackMenu = (e: React.MouseEvent, item: any, index: number) => {
    e.preventDefault();
    e.stopPropagation();
    setTrackContextMenu({
      track: item,
      index,
      position: { x: e.clientX, y: e.clientY },
    });
  };

  const { gridRef, columns } = useGridColumns(items.length);
  const displayItems = fitRows(items, columns);

  return (
    <section className="mb-8">
      <div className="flex items-center justify-between mb-4">
        <h2 className="text-[22px] font-bold text-th-text-primary tracking-tight hover:underline cursor-pointer">
          {section.title}
        </h2>
        {section.hasMore && section.apiPath && (
          <button
            onClick={() => navigateToViewAll(section.title, section.apiPath!)}
            className="text-[13px] font-bold text-th-text-muted hover:text-th-text-primary uppercase tracking-wider transition-colors"
          >
            {t("viewAll")}
          </button>
        )}
      </div>
      <div
        ref={gridRef}
        className="grid gap-x-6 gap-y-1"
        style={{
          gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))`,
          gridTemplateRows: `repeat(${GRID_ROWS}, auto)`,
          gridAutoFlow: "column",
        }}
      >
        {displayItems.map((item: any, idx: number) => {
          const myTracks = isMyTracksItem(item);
          const blocked = !myTracks && isContentBlocked(item, contentPrefs);
          return (
            <div
              key={getItemId(item)}
              onClick={() => {
                if (!blocked) handlePlayTrack(item, idx);
              }}
              onContextMenu={
                myTracks || blocked
                  ? undefined
                  : (e) => openTrackMenu(e, item, idx)
              }
              className={`flex items-center gap-3 p-2 rounded-md transition-colors ${
                blocked
                  ? "opacity-50 cursor-default"
                  : "hover:bg-th-inset cursor-pointer group"
              }`}
            >
              <div className="w-10 h-10 flex-shrink-0 rounded bg-th-surface-hover overflow-hidden relative">
                {myTracks ? (
                  <div className="w-full h-full flex items-center justify-center bg-gradient-to-br from-[#450af5] via-[#8e2de2] to-[#00d2ff]">
                    <Heart size={16} className="text-white" fill="white" />
                  </div>
                ) : getItemImage(item, 160) ? (
                  <img
                    src={getItemImage(item, 160)}
                    alt={getItemTitle(item)}
                    className="w-full h-full object-cover"
                    loading="lazy"
                  />
                ) : (
                  <div className="w-full h-full flex items-center justify-center">
                    <Music size={16} className="text-th-text-faint" />
                  </div>
                )}
                {!myTracks && (
                  <div className="absolute inset-0 bg-black/40 flex items-center justify-center opacity-0 group-hover:opacity-100 transition-opacity">
                    <Play
                      size={14}
                      fill="white"
                      className="text-white ml-0.5"
                    />
                  </div>
                )}
              </div>
              <div className="flex-1 min-w-0">
                <div className="flex items-center gap-1.5 min-w-0">
                  <p className="text-[14px] text-th-text-primary truncate font-medium min-w-0">
                    {myTracks ? (
                      t("lovedTracks")
                    ) : item.album ? (
                      <span
                        className="hover:underline"
                        onClick={(e) => {
                          e.stopPropagation();
                          navigateToAlbum(item.album.id, {
                            title: item.album.title,
                            cover: item.album.cover,
                          });
                        }}
                      >
                        {getItemTitle(item)}
                      </span>
                    ) : (
                      getItemTitle(item)
                    )}
                  </p>
                  {!myTracks && item.explicit && <ExplicitBadge />}
                  {!myTracks && item.ai && <AiBadge />}
                </div>
                <p className="text-[12px] text-th-text-muted truncate">
                  {myTracks ? (
                    t("collection")
                  ) : (
                    <>
                      {(item.artist || item.artists?.[0]) && (
                        <TrackArtists
                          artists={item.artists}
                          artist={item.artist}
                          className="hover:underline cursor-pointer"
                          fallback=""
                        />
                      )}
                      {item.followInfo && (
                        <span className="ml-1 text-th-accent">+</span>
                      )}
                    </>
                  )}
                </p>
              </div>
              {/* Three-dots on hover */}
              {!myTracks && (
                <button
                  onClick={(e) => openTrackMenu(e, item, idx)}
                  className="w-8 h-8 flex-shrink-0 rounded-full flex items-center justify-center text-th-text-muted hover:text-th-text-primary hover:bg-th-hl-strong opacity-0 group-hover:opacity-100 transition-[opacity,colors]"
                >
                  <MoreHorizontal size={16} />
                </button>
              )}
            </div>
          );
        })}
      </div>

      {/* Track context menu */}
      {trackContextMenu && (
        <TrackContextMenu
          track={trackContextMenu.track}
          index={trackContextMenu.index}
          cursorPosition={trackContextMenu.position}
          anchorRef={{ current: null }}
          onClose={() => setTrackContextMenu(null)}
        />
      )}
    </section>
  );
}

// Compact grid section — displayed as a multi-column grid of small cards (like "Continue listening")
function CompactGridSection({
  section,
  items,
  typeHint,
  onItemClick,
}: {
  section: HomeSectionType;
  items: any[];
  typeHint?: string;
  onItemClick: (item: any) => void;
}) {
  const { t } = useTranslation(["common", "browse"]);
  const { navigateToViewAll, navigateToAlbum } = useNavigation();
  const { playFromSource } = usePlaybackActions();
  const contentPrefs = useContentPrefs();
  const playMedia = useMediaPlay();
  const { gridRef, columns } = useGridColumns(items.length);
  const displayItems = fitRows(items, columns);

  // Track context menu (for track items)
  const [trackContextMenu, setTrackContextMenu] = useState<{
    track: any;
    index: number;
    position: { x: number; y: number };
  } | null>(null);

  // Media context menu (for non-track items)
  const [mediaContextMenu, setMediaContextMenu] = useState<{
    item: MediaItemType;
    position: { x: number; y: number };
  } | null>(null);

  const openMenu = useCallback(
    (e: React.MouseEvent, item: any, index: number) => {
      e.preventDefault();
      e.stopPropagation();
      const position = { x: e.clientX, y: e.clientY };

      if (isTrackItem(item, typeHint)) {
        setTrackContextMenu({ track: item, index, position });
        return;
      }

      // Build MediaItemType for non-track items
      let mediaItem: MediaItemType | null = null;
      if (isMixItem(item, typeHint)) {
        const mixId = item.mixId || item.id?.toString();
        if (mixId) {
          mediaItem = {
            type: "mix",
            mixId,
            title: getItemTitle(item),
            image: getItemImage(item),
            subtitle: getItemSubtitle(item),
          };
        }
      } else if (isArtistItem(item, typeHint)) {
        if (item.id) {
          mediaItem = {
            type: "artist",
            id: item.id,
            name: item.name || getItemTitle(item),
            picture: item.picture,
          };
        }
      } else if (item.uuid) {
        mediaItem = {
          type: "playlist",
          uuid: item.uuid,
          title: item.title || getItemTitle(item),
          image: item.squareImage || item.image,
          creatorName:
            item.creator?.name ||
            (item.creator?.id === 0 ? "TIDAL" : undefined),
        };
      } else if (item.id) {
        mediaItem = {
          type: "album",
          id: item.id,
          title: item.title || getItemTitle(item),
          cover: item.cover,
          artistName: item.artist?.name || item.artists?.[0]?.name,
        };
      }

      if (mediaItem) {
        setMediaContextMenu({ item: mediaItem, position });
      }
    },
    [typeHint],
  );

  const handleRowClick = (item: any) => {
    if (isTrackItem(item, typeHint) && item.album?.id) {
      navigateToAlbum(item.album.id, {
        title: item.album.title,
        cover: item.album.cover,
      });
      return;
    }
    onItemClick(item);
  };

  const trackItems = displayItems.filter((t: any) => isTrackItem(t, typeHint));

  const handlePlay = (e: React.MouseEvent, item: any) => {
    e.stopPropagation();
    if (isTrackItem(item, typeHint)) {
      playFromSource(item, trackItems, {
        source: {
          type: "home-section",
          id: section.title,
          name: section.title,
          allTracks: trackItems,
        },
      });
      return;
    }
    const mediaItem = buildMediaItem(item, typeHint);
    if (mediaItem) playMedia(mediaItem);
  };

  return (
    <section className="mb-8">
      <div className="flex items-center justify-between mb-4">
        <h2 className="text-[22px] font-bold text-th-text-primary tracking-tight hover:underline cursor-pointer">
          {section.title}
        </h2>
        {section.hasMore && section.apiPath && (
          <button
            onClick={() => navigateToViewAll(section.title, section.apiPath!)}
            className="text-[13px] font-bold text-th-text-muted hover:text-th-text-primary uppercase tracking-wider transition-colors"
          >
            {t("viewAll")}
          </button>
        )}
      </div>
      <div
        ref={gridRef}
        className="grid gap-x-6 gap-y-1"
        style={{
          gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))`,
          gridTemplateRows: `repeat(${GRID_ROWS}, auto)`,
          gridAutoFlow: "column",
        }}
      >
        {displayItems.map((item: any, idx: number) => {
          const isTrack = isTrackItem(item, typeHint);
          const myTracks = isMyTracksItem(item);
          const restricted = isTrack
            ? isContentBlocked(item, contentPrefs)
            : !contentPrefs.allowAi && item.ai === true;
          // Deep links and artifact-less promo cards have nothing to play.
          const canPlay =
            !restricted && (isTrack || buildMediaItem(item, typeHint) !== null);
          return (
            <div
              key={getItemId(item)}
              onClick={() => {
                if (isTrack && restricted && !item.album?.id) return;
                handleRowClick(item);
              }}
              onContextMenu={
                myTracks || (isTrack && restricted)
                  ? undefined
                  : (e) => openMenu(e, item, idx)
              }
              className={`flex items-center gap-3 p-2 rounded-md hover:bg-th-inset cursor-pointer group transition-colors${
                restricted ? " opacity-50" : ""
              }`}
            >
              <div className="w-10 h-10 flex-shrink-0 rounded bg-th-surface-hover overflow-hidden relative">
                {myTracks ? (
                  <div className="w-full h-full flex items-center justify-center bg-gradient-to-br from-[#450af5] via-[#8e2de2] to-[#00d2ff]">
                    <Heart size={16} className="text-white" fill="white" />
                  </div>
                ) : getItemImage(item, 160) ? (
                  <img
                    src={getItemImage(item, 160)}
                    alt={getItemTitle(item)}
                    className="w-full h-full object-cover"
                    loading="lazy"
                  />
                ) : (
                  <div className="w-full h-full flex items-center justify-center">
                    <Music size={16} className="text-th-text-faint" />
                  </div>
                )}
                {canPlay && (
                  <button
                    aria-label={t("browse:playItem", {
                      title: getItemTitle(item),
                    })}
                    onClick={(e) => handlePlay(e, item)}
                    className="absolute inset-0 bg-black/40 flex items-center justify-center opacity-0 group-hover:opacity-100 focus-visible:opacity-100 transition-opacity cursor-pointer"
                  >
                    <Play
                      size={14}
                      fill="white"
                      className="text-white ml-0.5"
                    />
                  </button>
                )}
              </div>
              <div className="flex-1 min-w-0">
                <div className="flex items-center gap-1.5 min-w-0">
                  <p className="text-[14px] text-th-text-primary truncate font-medium min-w-0">
                    {myTracks ? (
                      t("lovedTracks")
                    ) : isTrack && item.album ? (
                      <span className="hover:underline">
                        {getItemTitle(item)}
                      </span>
                    ) : (
                      getItemTitle(item)
                    )}
                  </p>
                  {isTrack && item.explicit && <ExplicitBadge />}
                  {!myTracks && item.ai === true && <AiBadge />}
                </div>
                <p className="text-[12px] text-th-text-muted truncate">
                  {myTracks ? (
                    t("collection")
                  ) : isTrack && (item.artist || item.artists?.[0]) ? (
                    <TrackArtists
                      artists={item.artists}
                      artist={item.artist}
                      className="hover:underline cursor-pointer"
                      fallback=""
                    />
                  ) : (
                    getItemSubtitle(item)
                  )}
                </p>
              </div>
              {/* Three-dots on hover */}
              {!myTracks && (
                <button
                  onClick={(e) => openMenu(e, item, idx)}
                  className="w-8 h-8 flex-shrink-0 rounded-full flex items-center justify-center text-th-text-muted hover:text-th-text-primary hover:bg-th-hl-strong opacity-0 group-hover:opacity-100 transition-[opacity,colors]"
                >
                  <MoreHorizontal size={16} />
                </button>
              )}
            </div>
          );
        })}
      </div>

      {/* Track context menu */}
      {trackContextMenu && (
        <TrackContextMenu
          track={trackContextMenu.track}
          index={trackContextMenu.index}
          cursorPosition={trackContextMenu.position}
          anchorRef={{ current: null }}
          onClose={() => setTrackContextMenu(null)}
        />
      )}

      {/* Media context menu (albums, playlists, mixes, artists) */}
      {mediaContextMenu && (
        <MediaContextMenu
          item={mediaContextMenu.item}
          cursorPosition={mediaContextMenu.position}
          onClose={() => setMediaContextMenu(null)}
        />
      )}
    </section>
  );
}
