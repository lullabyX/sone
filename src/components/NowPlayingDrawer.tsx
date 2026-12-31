import {
  X,
  ListMusic,
  Sparkles,
  Mic2,
  Users,
  Music,
  Play,
  Heart,
  MoreHorizontal,
  ListPlus,
  GripVertical,
  Maximize2,
} from "lucide-react";
import ExplicitBadge from "./ExplicitBadge";
import AiBadge from "./AiBadge";
import { findActiveLine, parseLrc, type LrcLine } from "../lib/lrc";
import { isLocalTrack } from "../lib/localTracks";
import { isNavigableSource } from "../lib/playbackSource";
import {
  useState,
  useEffect,
  useLayoutEffect,
  useRef,
  useCallback,
  memo,
  useMemo,
} from "react";
import type { ParseKeys } from "i18next";
import { useTranslation } from "react-i18next";
import { useAtomValue, useSetAtom } from "jotai";
import { useVirtualizer } from "@tanstack/react-virtual";
import {
  isPlayingAtom,
  currentTrackAtom,
  currentTrackIsLocalAtom,
  queueAtom,
  historyAtom,
  manualQueueAtom,
  playbackSourceAtom,
  contextSourceAtom,
} from "../atoms/playback";
import {
  decorationsAtom,
  drawerShowingAtom,
  hideTitleBarAtom,
  maximizedPlayerAtom,
  videoCoversAtom,
} from "../atoms/ui";
import { currentVideoAtom } from "../atoms/video";
import { usePlaybackActions } from "../hooks/usePlaybackActions";
import { useVideoPlayback } from "../hooks/useVideoPlayback";
import { useDrawer } from "../hooks/useDrawer";
import { useFavorites } from "../hooks/useFavorites";
import { useNavigation } from "../hooks/useNavigation";
import { useEscapeDismiss } from "../hooks/useEscapeDismiss";
import { useContentPrefs } from "../hooks/useContentPrefs";
import { isContentBlocked } from "../lib/contentFilter";
import { DISMISS_PRIORITY } from "../lib/dismissStack";
import { safeErrorMessage } from "../lib/errorUtils";
import i18n from "../i18n";
import { useToast } from "../contexts/ToastContext";
import { getInterpolatedPosition } from "../lib/playbackPosition";
import { getTrackLyrics, getArtistBio } from "../api/tidal";
import BioText from "./BioText";
import { isTrackUnavailable } from "../lib/trackAvailability";
import { COVER_TEXT_GAP, MAX_COVER_SIZE } from "../lib/coverFit";
import { useFittedCoverSize } from "../hooks/useFittedCoverSize";
import { useSuggestedTracks } from "../hooks/useSuggestedTracks";
import { useTrackCredits } from "../hooks/useTrackCredits";
import {
  getTidalImageUrl,
  getTrackDisplayTitle,
  type Track,
  type Lyrics,
} from "../types";
import TidalImage from "./TidalImage";
import { TITLEBAR_HEIGHT } from "./TitleBar";
import TidalVideoCover from "./TidalVideoCover";
import { TiltCover } from "./TiltCover";
import TrackContextMenu from "./TrackContextMenu";
import PlaySourceText from "./PlaySourceText";
import { TrackArtists, type ArtistInfo } from "./TrackArtists";
import {
  getTrackArtistDisplay,
  shortReleaseDate,
  trackCoverId,
} from "../utils/itemHelpers";

type TabId = "queue" | "suggested" | "lyrics" | "credits";

const TABS: {
  id: TabId;
  labelKey: ParseKeys<["player", "common"]>;
  icon: typeof ListMusic;
}[] = [
  { id: "queue", labelKey: "queue.title", icon: ListMusic },
  { id: "suggested", labelKey: "suggested.title", icon: Sparkles },
  { id: "lyrics", labelKey: "common:lyrics", icon: Mic2 },
  { id: "credits", labelKey: "common:credits", icon: Users },
];

// ─── Queue Tab ───────────────────────────────────────────────────────────────

const QUEUE_ROW_HEIGHT = 56; // px — matches py-2 (8+8) + h-10 (40) content
const SECTION_DIVIDER_HEIGHT = 52; // px — gap above (24) + label (16) + gap below (12), matches gap-6 + mb-3

const QueueTab = memo(function QueueTab({
  scrollEl,
}: {
  scrollEl: HTMLDivElement;
}) {
  const { t } = useTranslation(["player", "common"]);
  const currentTrack = useAtomValue(currentTrackAtom);
  const contextQueue = useAtomValue(queueAtom);
  const history = useAtomValue(historyAtom);
  const isPlaying = useAtomValue(isPlayingAtom);
  const source = useAtomValue(playbackSourceAtom);
  const contextSource = useAtomValue(contextSourceAtom);
  const manualQueue = useAtomValue(manualQueueAtom);
  const contextQueueSource = contextSource ?? source;
  const combinedQueue = useMemo(
    () => [...manualQueue, ...contextQueue],
    [manualQueue, contextQueue],
  );
  const {
    playTrack,
    setQueueTracks,
    removeFromQueue,
    playFromQueue,
    clearQueue,
  } = usePlaybackActions();
  const { favoriteTrackIds, addFavoriteTrack, removeFavoriteTrack } =
    useFavorites();
  const {
    navigateToArtist,
    navigateToAlbum,
    navigateToPlaylist,
    navigateToMix,
    navigateToArtistTracks,
    navigateToFavorites,
    navigateToSaveForLater,
    navigateToLocal,
    navigateToLocalAlbum,
  } = useNavigation();
  const { showToast } = useToast();

  const sourceIsNavigable = isNavigableSource(source?.type);

  const navigateToSource = useCallback(() => {
    if (!source) return;
    switch (source.type) {
      case "album":
        navigateToAlbum(source.id as number);
        break;
      case "playlist":
        navigateToPlaylist(source.id as string, {
          title: source.name,
          image: source.image,
        });
        break;
      case "playlist-recs":
        navigateToPlaylist(source.id as string);
        break;
      case "mix":
        navigateToMix(source.id as string, {
          title: source.name,
          image: source.image,
          subtitle: source.subtitle,
          mixType: source.mixType,
          radioOf: source.radioOf,
        });
        break;
      case "artist":
        navigateToArtist(source.id as number);
        break;
      case "artist-tracks":
        navigateToArtistTracks(source.id as number, source.name);
        break;
      case "favorites":
        navigateToFavorites();
        break;
      case "radio":
        navigateToMix(source.id.toString(), {
          title: source.name,
          image: source.image,
          mixType: "TRACK_MIX",
          radioOf: source.radioOf,
        });
        break;
      case "save-for-later":
        navigateToSaveForLater();
        break;
      case "local":
        navigateToLocal();
        break;
      case "local-album":
        navigateToLocalAlbum(source.id as number);
        break;
    }
  }, [
    source,
    navigateToAlbum,
    navigateToPlaylist,
    navigateToMix,
    navigateToArtist,
    navigateToArtistTracks,
    navigateToFavorites,
    navigateToSaveForLater,
    navigateToLocal,
    navigateToLocalAlbum,
  ]);

  const navigateToContextQueueSource = useCallback(() => {
    const s = contextQueueSource;
    if (!s) return;
    switch (s.type) {
      case "album":
        navigateToAlbum(s.id as number);
        break;
      case "playlist":
        navigateToPlaylist(s.id as string, { title: s.name, image: s.image });
        break;
      case "playlist-recs":
        navigateToPlaylist(s.id as string);
        break;
      case "mix":
        navigateToMix(s.id as string, {
          title: s.name,
          image: s.image,
          subtitle: s.subtitle,
          mixType: s.mixType,
          radioOf: s.radioOf,
        });
        break;
      case "artist":
        navigateToArtist(s.id as number);
        break;
      case "artist-tracks":
        navigateToArtistTracks(s.id as number, s.name);
        break;
      case "favorites":
        navigateToFavorites();
        break;
      case "radio":
        navigateToMix(s.id.toString(), {
          title: s.name,
          image: s.image,
          mixType: "TRACK_MIX",
          radioOf: s.radioOf,
        });
        break;
      case "save-for-later":
        navigateToSaveForLater();
        break;
      case "local":
        navigateToLocal();
        break;
      case "local-album":
        navigateToLocalAlbum(s.id as number);
        break;
    }
  }, [
    contextQueueSource,
    navigateToAlbum,
    navigateToPlaylist,
    navigateToMix,
    navigateToArtist,
    navigateToArtistTracks,
    navigateToFavorites,
    navigateToSaveForLater,
    navigateToLocal,
    navigateToLocalAlbum,
  ]);

  // Use refs so drag/drop handlers always read the current values
  const dragIdxRef = useRef<number | null>(null);
  const queueRef = useRef(combinedQueue);
  queueRef.current = combinedQueue;
  const manualCountRef = useRef(manualQueue.length);
  manualCountRef.current = manualQueue.length;
  const [dragIdx, setDragIdx] = useState<number | null>(null);
  const [dropIdx, setDropIdx] = useState<number | null>(null);

  const handleDragStart = useCallback((e: React.DragEvent, idx: number) => {
    dragIdxRef.current = idx;
    setDragIdx(idx);
    e.dataTransfer.effectAllowed = "move";
    e.dataTransfer.setData("text/plain", String(idx));
  }, []);

  const handleDragOver = useCallback((e: React.DragEvent, idx: number) => {
    e.preventDefault();
    e.dataTransfer.dropEffect = "move";
    setDropIdx(idx);
  }, []);

  const handleDragLeave = useCallback(() => {
    setDropIdx(null);
  }, []);

  const handleDrop = useCallback(
    (e: React.DragEvent, targetIdx: number) => {
      e.preventDefault();
      e.stopPropagation();
      const sourceIdx = dragIdxRef.current;
      if (sourceIdx === null || sourceIdx === targetIdx) {
        dragIdxRef.current = null;
        setDragIdx(null);
        setDropIdx(null);
        return;
      }
      const currentQueue = queueRef.current;
      const mc = manualCountRef.current;
      const reordered = [...currentQueue];
      const [moved] = reordered.splice(sourceIdx, 1);
      reordered.splice(targetIdx, 0, moved);
      // Compute new manual/context boundary after cross-section drag
      let newManualCount = mc;
      if (sourceIdx < mc && targetIdx >= mc) {
        // Dragged from manual into context
        newManualCount = mc - 1;
      } else if (sourceIdx >= mc && targetIdx < mc) {
        // Dragged from context into manual
        newManualCount = mc + 1;
      }
      setQueueTracks(reordered, { reorder: true, manualCount: newManualCount });
      dragIdxRef.current = null;
      setDragIdx(null);
      setDropIdx(null);
    },
    [setQueueTracks],
  );

  const handleDragEnd = useCallback(() => {
    dragIdxRef.current = null;
    setDragIdx(null);
    setDropIdx(null);
  }, []);

  const handleToggleFavorite = useCallback(
    async (trackId: number, track?: Track) => {
      const isFav = favoriteTrackIds.has(trackId);
      try {
        if (isFav) {
          await removeFavoriteTrack(trackId);
          showToast(t("common:removedFromLovedTracks"));
        } else {
          await addFavoriteTrack(trackId, track);
          showToast(t("common:addedToLovedTracks"));
        }
      } catch {
        showToast(t("common:lovedTracksFailed"), "error");
      }
    },
    [favoriteTrackIds, addFavoriteTrack, removeFavoriteTrack, showToast, t],
  );

  const handleArtistClick = useCallback(
    (artist: ArtistInfo) => {
      if (artist.id) {
        navigateToArtist(artist.id, {
          name: artist.name,
          picture: artist.picture,
        });
      }
    },
    [navigateToArtist],
  );

  const handleAlbumClick = useCallback(
    (track: Track) => {
      if (track.album?.id) {
        navigateToAlbum(track.album.id, {
          title: track.album.title,
          cover: track.album.cover,
          artistName: track.artist?.name,
        });
      }
    },
    [navigateToAlbum],
  );

  /** Shared props builder for TrackRow to avoid repetition */
  const trackRowNav = useCallback(
    (track: Track) => ({
      isFav: favoriteTrackIds.has(track.id),
      onToggleFavorite: isLocalTrack(track)
        ? undefined
        : () => handleToggleFavorite(track.id, track),
      onArtistClick:
        track.artist?.id || track.artists?.[0]?.id
          ? handleArtistClick
          : undefined,
      onAlbumClick: track.album?.id ? () => handleAlbumClick(track) : undefined,
    }),
    [
      favoriteTrackIds,
      handleToggleFavorite,
      handleArtistClick,
      handleAlbumClick,
    ],
  );

  const listRef = useRef<HTMLDivElement>(null);
  const [scrollMargin, setScrollMargin] = useState(0);

  // Whether we need a section divider between manual and context queues
  const hasDivider = manualQueue.length > 0 && contextQueue.length > 0;
  // The virtual index where the divider sits (right after the last manual item)
  const dividerVIdx = manualQueue.length;

  useLayoutEffect(() => {
    if (listRef.current) {
      setScrollMargin(listRef.current.offsetTop);
    }
  }, [history.length, !!currentTrack]);

  const virtualizer = useVirtualizer({
    count: combinedQueue.length + (hasDivider ? 1 : 0),
    getScrollElement: () => scrollEl,
    estimateSize: (index) =>
      hasDivider && index === dividerVIdx
        ? SECTION_DIVIDER_HEIGHT
        : QUEUE_ROW_HEIGHT,
    overscan: 10,
    scrollMargin,
  });

  return (
    <div className="flex flex-col gap-6">
      {/* History — chronological order, most recent at the bottom */}
      {history.length > 0 && (
        <section>
          <h3 className="text-[13px] font-bold text-th-text-muted uppercase tracking-wider mb-3">
            {t("queue.history")}
          </h3>
          <div className="flex flex-col gap-0.5">
            {history.slice(-10).map((track, i) => (
              <TrackRow
                key={`hist-${track.id}-${i}`}
                track={track}
                isActive={false}
                isPlaying={false}
                dimmed
                onClick={() => playTrack(track, { retryOnRateLimit: true })}
                {...trackRowNav(track)}
              />
            ))}
          </div>
        </section>
      )}

      {/* Now Playing */}
      {currentTrack && (
        <section>
          <h3 className="text-[13px] font-bold text-th-text-muted uppercase tracking-wider mb-3">
            {t("queue.nowPlaying")}
          </h3>
          <TrackRow
            track={currentTrack}
            isActive
            isPlaying={isPlaying}
            onClick={() => {}}
            {...trackRowNav(currentTrack)}
          />
        </section>
      )}

      {/* Next Up — virtualized, draggable */}
      {combinedQueue.length > 0 && (
        <section>
          <div className="flex items-center justify-between mb-3">
            <h3 className="text-[13px] font-bold text-th-text-muted uppercase tracking-wider">
              {manualQueue.length > 0 ? (
                t("queue.nextInQueue")
              ) : source ? (
                <PlaySourceText
                  sentence="nextUpFrom"
                  source={source}
                  onOpen={sourceIsNavigable ? navigateToSource : undefined}
                  nameClass={
                    sourceIsNavigable
                      ? "uppercase underline hover:text-th-text-primary transition-colors"
                      : "uppercase"
                  }
                />
              ) : (
                t("queue.nextUp")
              )}
            </h3>
            <button
              onClick={() => clearQueue()}
              className="text-[11px] text-th-text-muted hover:text-th-text-primary transition-colors"
            >
              {t("queue.clear")}
            </button>
          </div>
          <div
            ref={listRef}
            style={{
              height: virtualizer.getTotalSize(),
              position: "relative",
            }}
          >
            {virtualizer.getVirtualItems().map((vItem) => {
              const vIdx = vItem.index;

              // Render the section divider as its own virtual item
              if (hasDivider && vIdx === dividerVIdx) {
                return (
                  <div
                    key="section-divider"
                    className="absolute left-0 right-0 flex items-end"
                    style={{
                      top: `${vItem.start - scrollMargin}px`,
                      height: `${vItem.size}px`,
                    }}
                  >
                    <span className="text-[13px] font-bold text-th-text-muted uppercase tracking-wider pb-3">
                      {contextQueueSource ? (
                        <PlaySourceText
                          sentence="nextUpFrom"
                          source={contextQueueSource}
                          onOpen={
                            isNavigableSource(contextQueueSource.type)
                              ? navigateToContextQueueSource
                              : undefined
                          }
                          nameClass={
                            isNavigableSource(contextQueueSource.type)
                              ? "uppercase underline hover:text-th-text-primary transition-colors"
                              : "uppercase"
                          }
                        />
                      ) : (
                        t("queue.nextUp")
                      )}
                    </span>
                  </div>
                );
              }

              // Map virtual index to real queue index (skip the divider slot)
              const queueIdx =
                hasDivider && vIdx > dividerVIdx ? vIdx - 1 : vIdx;
              const track = combinedQueue[queueIdx];
              const isDragged = dragIdx === queueIdx;
              const showDropAbove =
                dragIdx !== null && dropIdx === queueIdx && dragIdx > queueIdx;
              const showDropBelow =
                dragIdx !== null && dropIdx === queueIdx && dragIdx < queueIdx;

              return (
                <div
                  key={`queue-${(track as any)._qid || track.id}-${queueIdx}`}
                  data-index={queueIdx}
                  draggable
                  onDragStart={(e) => handleDragStart(e, queueIdx)}
                  onDragOver={(e) => handleDragOver(e, queueIdx)}
                  onDragLeave={handleDragLeave}
                  onDrop={(e) => handleDrop(e, queueIdx)}
                  onDragEnd={handleDragEnd}
                  className={`absolute left-0 right-0 flex items-center gap-1 rounded-md transition-opacity duration-150 ${
                    isDragged ? "opacity-30" : "opacity-100"
                  }`}
                  style={{
                    top: `${vItem.start - scrollMargin}px`,
                  }}
                >
                  {/* Drop indicator line — above */}
                  {showDropAbove && (
                    <div className="absolute -top-[1px] left-6 right-0 h-[2px] bg-th-accent rounded-full z-10 pointer-events-none">
                      <div className="absolute -left-1 -top-[3px] w-2 h-2 rounded-full bg-th-accent" />
                    </div>
                  )}

                  <div className="flex items-center justify-center w-6 shrink-0 cursor-grab active:cursor-grabbing text-th-text-disabled hover:text-th-text-muted transition-colors">
                    <GripVertical size={14} />
                  </div>
                  <div className="flex-1 min-w-0">
                    <TrackRow
                      track={track}
                      isActive={false}
                      isPlaying={false}
                      onClick={() => playFromQueue(queueIdx)}
                      onRemove={() => removeFromQueue(queueIdx)}
                      {...trackRowNav(track)}
                    />
                  </div>

                  {/* Drop indicator line — below */}
                  {showDropBelow && (
                    <div className="absolute -bottom-[1px] left-6 right-0 h-[2px] bg-th-accent rounded-full z-10 pointer-events-none">
                      <div className="absolute -left-1 -top-[3px] w-2 h-2 rounded-full bg-th-accent" />
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        </section>
      )}

      {combinedQueue.length === 0 && !currentTrack && (
        <div className="flex flex-col items-center justify-center py-16 text-th-text-disabled">
          <Music size={40} className="mb-3" />
          <p className="text-sm">{t("queue.empty")}</p>
        </div>
      )}
    </div>
  );
});

// ─── Suggested Tracks Tab ────────────────────────────────────────────────────

function SuggestedTrackRow({
  track,
  isActive,
  index,
  isFav,
  onPlay,
  onAddToQueue,
  onToggleFavorite,
  onArtistClick,
  onAlbumClick,
}: {
  track: Track;
  isActive: boolean;
  index: number;
  isFav: boolean;
  onPlay: (track: Track) => void;
  onAddToQueue: (track: Track) => void;
  onToggleFavorite: (trackId: number, isFav: boolean, track?: Track) => void;
  onArtistClick?: (artist: ArtistInfo) => void;
  onAlbumClick?: (track: Track) => void;
}) {
  const { t } = useTranslation();
  // Context menu state — lightweight, no heavy hooks
  const [contextMenu, setContextMenu] = useState<{
    x: number;
    y: number;
  } | null>(null);
  const dotsBtnRef = useRef<HTMLButtonElement | null>(null);
  const [dotsMenuOpen, setDotsMenuOpen] = useState(false);

  const handleRightClick = useCallback((e: React.MouseEvent) => {
    e.preventDefault();
    e.stopPropagation();
    setContextMenu({ x: e.clientX, y: e.clientY });
  }, []);

  const contentPrefs = useContentPrefs();
  const blocked = isContentBlocked(track, contentPrefs);

  const handleRowClick = useCallback(
    (e: React.MouseEvent) => {
      e.stopPropagation();
      if (blocked) return;
      onAddToQueue(track);
    },
    [track, onAddToQueue, blocked],
  );

  const handlePlayClick = useCallback(
    (e: React.MouseEvent) => {
      e.stopPropagation();
      if (blocked) return;
      onPlay(track);
    },
    [track, onPlay, blocked],
  );

  const handleToggleFavorite = useCallback(
    (e: React.MouseEvent) => {
      e.stopPropagation();
      onToggleFavorite(track.id, isFav, track);
    },
    [track, isFav, onToggleFavorite],
  );

  const handleAddToQueue = useCallback(
    (e: React.MouseEvent) => {
      e.stopPropagation();
      if (blocked) return;
      onAddToQueue(track);
    },
    [track, onAddToQueue, blocked],
  );

  const handleDotsClick = useCallback((e: React.MouseEvent) => {
    e.stopPropagation();
    setDotsMenuOpen(true);
  }, []);

  return (
    <>
      <div
        onClick={handleRowClick}
        onContextMenu={handleRightClick}
        className={`flex items-center gap-3 px-3 py-2 rounded-md transition-[background-color] duration-150 ${
          blocked
            ? "opacity-40 cursor-default"
            : `cursor-pointer group ${isActive ? "bg-th-hl-med" : "hover:bg-th-hl-faint"}`
        }`}
      >
        {/* Album art with play overlay — scoped hover via group/image */}
        <div
          className={`w-10 h-10 rounded bg-th-surface-hover overflow-hidden shrink-0 relative ${
            blocked ? "" : "cursor-pointer group/image"
          }`}
          onClick={handlePlayClick}
        >
          <TidalImage
            src={getTidalImageUrl(trackCoverId(track), 80)}
            alt={track.title}
            className="w-full h-full"
          />
          {/* Play overlay — only visible when hovering the image itself */}
          <div className="absolute inset-0 bg-black/40 flex items-center justify-center opacity-0 group-hover/image:opacity-100 transition-opacity">
            <Play size={14} fill="white" className="text-white ml-0.5" />
          </div>
        </div>

        {/* Track info */}
        <div className="flex-1 min-w-0">
          <div className="flex items-center gap-1.5 min-w-0">
            <p
              className={`text-[13px] font-medium truncate ${
                isActive ? "text-th-accent" : "text-th-text-primary"
              }`}
            >
              {getTrackDisplayTitle(track)}
            </p>
            {track.explicit && <ExplicitBadge />}
            {track.ai && <AiBadge />}
          </div>
          <p className="text-[11px] text-th-text-muted truncate">
            <TrackArtists
              artists={track.artists}
              artist={track.artist}
              className="hover:text-th-text-primary hover:underline cursor-pointer"
              onArtistClick={onArtistClick}
            />
            {track.album?.title && (
              <>
                <span className="mx-1">&middot;</span>
                <span
                  className="hover:text-th-text-primary hover:underline cursor-pointer"
                  onClick={(e) => {
                    e.stopPropagation();
                    onAlbumClick?.(track);
                  }}
                >
                  {track.album.title}
                </span>
              </>
            )}
          </p>
        </div>

        {/* Right-side action icons — always visible */}
        <div className="flex items-center gap-0.5 shrink-0">
          {/* Three dots menu */}
          <button
            ref={dotsBtnRef}
            onClick={handleDotsClick}
            className="w-7 h-7 rounded-full flex items-center justify-center text-th-text-disabled hover:text-th-text-primary hover:bg-th-border-subtle transition-colors duration-150"
            title={t("moreOptions")}
          >
            <MoreHorizontal size={15} />
          </button>

          {/* Heart / favorite */}
          <button
            onClick={handleToggleFavorite}
            className="w-7 h-7 rounded-full flex items-center justify-center hover:bg-th-border-subtle transition-colors duration-150"
            title={isFav ? t("removeFromLovedTracks") : t("addToLovedTracks")}
          >
            <Heart
              size={15}
              className={
                isFav
                  ? "text-th-accent"
                  : "text-th-text-disabled hover:text-th-text-primary"
              }
              fill={isFav ? "currentColor" : "none"}
            />
          </button>

          {/* Add to queue */}
          <button
            onClick={handleAddToQueue}
            className="w-7 h-7 rounded-full flex items-center justify-center text-th-text-disabled hover:text-th-text-primary hover:bg-th-border-subtle transition-colors duration-150"
            title={t("addToQueue")}
          >
            <ListPlus size={15} />
          </button>
        </div>
      </div>

      {/* Context menu (right-click) */}
      {contextMenu && (
        <TrackContextMenu
          track={track}
          index={index}
          anchorRef={
            { current: null } as React.RefObject<HTMLButtonElement | null>
          }
          cursorPosition={contextMenu}
          onClose={() => setContextMenu(null)}
        />
      )}

      {/* Context menu (dots button) */}
      {dotsMenuOpen && (
        <TrackContextMenu
          track={track}
          index={index}
          anchorRef={dotsBtnRef}
          onClose={() => setDotsMenuOpen(false)}
        />
      )}
    </>
  );
}

const SuggestedTab = memo(function SuggestedTab() {
  const { t } = useTranslation(["player", "common"]);
  const currentTrack = useAtomValue(currentTrackAtom);
  const { playTrack, addToQueue } = usePlaybackActions();
  const { favoriteTrackIds, addFavoriteTrack, removeFavoriteTrack } =
    useFavorites();
  const { navigateToArtist, navigateToAlbum } = useNavigation();
  const { showToast } = useToast();

  const { tracks, loading, error } = useSuggestedTracks(currentTrack);

  // Stable callbacks passed to every row — hooks called once here, not per row
  const handlePlay = useCallback(
    (track: Track) => playTrack(track, { retryOnRateLimit: true }),
    [playTrack],
  );

  const handleAddToQueue = useCallback(
    (track: Track) => {
      const trackSource = track.album
        ? {
            type: "album" as const,
            id: track.album.id,
            name: track.album.title,
            image: track.album.cover,
          }
        : undefined;
      addToQueue(track, trackSource);
      const displayTitle = getTrackDisplayTitle(track);
      const label =
        displayTitle.length > 30
          ? displayTitle.slice(0, 28) + "…"
          : displayTitle;
      showToast(t("common:addedToQueue", { title: label }), "success");
    },
    [addToQueue, showToast, t],
  );

  const handleToggleFavorite = useCallback(
    async (trackId: number, currentlyFav: boolean, track?: Track) => {
      try {
        if (currentlyFav) {
          await removeFavoriteTrack(trackId);
          showToast(t("common:removedFromLovedTracks"));
        } else {
          await addFavoriteTrack(trackId, track);
          showToast(t("common:addedToLovedTracks"));
        }
      } catch {
        showToast(t("common:lovedTracksFailed"), "error");
      }
    },
    [addFavoriteTrack, removeFavoriteTrack, showToast, t],
  );

  const handleArtistClick = useCallback(
    (artist: ArtistInfo) => {
      if (artist.id) {
        navigateToArtist(artist.id, {
          name: artist.name,
          picture: artist.picture,
        });
      }
    },
    [navigateToArtist],
  );

  const handleAlbumClick = useCallback(
    (track: Track) => {
      if (track.album?.id) {
        navigateToAlbum(track.album.id, {
          title: track.album.title,
          cover: track.album.cover,
          artistName: track.artist?.name,
        });
      }
    },
    [navigateToAlbum],
  );

  if (loading) {
    return (
      <div className="flex flex-col gap-0.5">
        {Array.from({ length: 8 }, (_, i) => (
          <div
            key={i}
            className="flex items-center gap-3 px-3 py-2"
            style={{ animationDelay: `${i * 60}ms` }}
          >
            <div className="w-10 h-10 rounded bg-th-hl-med animate-pulse shrink-0" />
            <div className="flex-1 min-w-0 flex flex-col gap-1.5">
              <div
                className="h-[13px] rounded bg-th-hl-med animate-pulse"
                style={{ width: `${[65, 45, 72, 55, 80, 50, 60, 40][i]}%` }}
              />
              <div
                className="h-[11px] rounded bg-th-hl-faint animate-pulse"
                style={{ width: `${[50, 70, 40, 60, 35, 55, 45, 65][i]}%` }}
              />
            </div>
          </div>
        ))}
      </div>
    );
  }

  if (error || tracks.length === 0) {
    return (
      <div className="flex flex-col items-center justify-center py-16 text-th-text-disabled">
        <Sparkles size={40} className="mb-3" />
        <p className="text-sm">{t("suggested.empty")}</p>
      </div>
    );
  }

  return (
    <div className="flex flex-col gap-0.5">
      {tracks.map((track, i) => (
        <SuggestedTrackRow
          key={`sug-${track.id}-${i}`}
          track={track}
          isActive={currentTrack?.id === track.id}
          index={i}
          isFav={favoriteTrackIds.has(track.id)}
          onPlay={handlePlay}
          onAddToQueue={handleAddToQueue}
          onToggleFavorite={handleToggleFavorite}
          onArtistClick={handleArtistClick}
          onAlbumClick={handleAlbumClick}
        />
      ))}
    </div>
  );
});

// ─── Lyrics Tab ──────────────────────────────────────────────────────────────

// Memoized individual lyrics line — only re-renders when its own state changes
const LyricsLine = memo(function LyricsLine({
  text,
  time,
  isActive,
  isPast,
  lineRef,
  onSeek,
}: {
  text: string;
  time: number;
  isActive: boolean;
  isPast: boolean;
  lineRef: (el: HTMLParagraphElement | null) => void;
  onSeek: (time: number) => void;
}) {
  return (
    <p
      ref={lineRef}
      onClick={() => onSeek(time)}
      className={`w-fit text-xl font-medium cursor-pointer leading-snug origin-left transition-[transform,color,opacity] duration-500 ease-out ${
        isActive
          ? "scale-[1.22] font-bold text-th-text-primary"
          : isPast
            ? "text-th-text-disabled hover:text-th-text-secondary"
            : "text-th-text-faint hover:text-th-text-secondary"
      }`}
      style={isActive ? { willChange: "transform" } : undefined}
    >
      {text}
    </p>
  );
});

const RESHOW_JUMP_MS = 500;

const LyricsTab = memo(function LyricsTab() {
  const { t } = useTranslation("player");
  const currentTrack = useAtomValue(currentTrackAtom);
  const isPlaying = useAtomValue(isPlayingAtom);
  const showing = useAtomValue(drawerShowingAtom);
  const [lyrics, setLyrics] = useState<Lyrics | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [lrcLines, setLrcLines] = useState<LrcLine[]>([]);
  const [activeLine, setActiveLine] = useState(-1);
  const [userScrolled, setUserScrolled] = useState(false);
  const containerRef = useRef<HTMLDivElement>(null);
  const lineRefs = useRef<(HTMLParagraphElement | null)[]>([]);
  const isAutoScrolling = useRef(false);
  const scrollTimeout = useRef<ReturnType<typeof setTimeout> | undefined>(
    undefined,
  );
  const activeLineRef = useRef(-1);
  // Lines move on while hidden; on reappearing, jump to the current one
  // instead of a long smooth scroll.
  const showingRef = useRef(showing);
  const reshownAt = useRef(-Infinity);
  const { seekTo } = usePlaybackActions();

  // Fetch lyrics
  useEffect(() => {
    if (!currentTrack) return;

    let active = true;
    setLoading(true);
    setError(null);
    setLyrics(null);
    setLrcLines([]);
    setActiveLine(-1);
    activeLineRef.current = -1;
    setUserScrolled(false);

    getTrackLyrics(currentTrack.id)
      .then((result) => {
        if (!active) return;
        setLyrics(result);
        if (result.subtitles) {
          const parsed = parseLrc(result.subtitles);
          if (parsed.length > 0) setLrcLines(parsed);
        }
      })
      .catch((err) => {
        if (active)
          setError(safeErrorMessage(err, i18n.t("player:lyrics.empty")));
      })
      .finally(() => {
        if (active) setLoading(false);
      });

    return () => {
      active = false;
    };
  }, [currentTrack?.id]);

  // Detect user-initiated scrolls vs programmatic scrolls
  useEffect(() => {
    const el = containerRef.current;
    if (!el || lrcLines.length === 0) return;

    const onScroll = () => {
      if (isAutoScrolling.current) return;
      setUserScrolled(true);
      clearTimeout(scrollTimeout.current);
    };

    el.addEventListener("scroll", onScroll, { passive: true });
    return () => el.removeEventListener("scroll", onScroll);
  }, [lrcLines]);

  // One frame on show (a paused track reopens on the right line), then every
  // frame while playing; state changes only when the line does.
  useEffect(() => {
    if (lrcLines.length === 0 || !showing) return;

    let rafId = 0;
    const tick = () => {
      const idx = findActiveLine(lrcLines, getInterpolatedPosition());
      if (idx !== activeLineRef.current) {
        activeLineRef.current = idx;
        setActiveLine(idx);
      }
      if (isPlaying) rafId = requestAnimationFrame(tick);
    };

    rafId = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(rafId);
  }, [lrcLines, isPlaying, showing]);

  useEffect(() => {
    if (showing && !showingRef.current) reshownAt.current = performance.now();
    showingRef.current = showing;
  }, [showing]);

  // The rAF loop is idle while paused — re-sync once per seek
  useEffect(() => {
    if (lrcLines.length === 0) return;
    const onSeeked = (e: Event) => {
      const idx = findActiveLine(lrcLines, (e as CustomEvent<number>).detail);
      activeLineRef.current = idx;
      setActiveLine(idx);
    };
    window.addEventListener("playback-seeked", onSeeked);
    return () => window.removeEventListener("playback-seeked", onSeeked);
  }, [lrcLines]);

  // Re-centre only after the seek has moved activeLine, so the view doesn't
  // slide back to the old line first
  const handleSeek = useCallback(
    (time: number) => {
      void seekTo(time).then(() => setUserScrolled(false));
    },
    [seekTo],
  );

  // Auto-scroll to active line (only if user hasn't scrolled)
  const scrollToLine = useCallback((idx: number) => {
    const el = lineRefs.current[idx];
    const container = containerRef.current;
    if (!el || !container) return;

    isAutoScrolling.current = true;
    const jump =
      !showingRef.current ||
      performance.now() - reshownAt.current < RESHOW_JUMP_MS;
    el.scrollIntoView({ behavior: jump ? "auto" : "smooth", block: "center" });
    setTimeout(() => {
      isAutoScrolling.current = false;
    }, 600);
  }, []);

  useEffect(() => {
    if (activeLine >= 0 && !userScrolled) scrollToLine(activeLine);
  }, [activeLine, userScrolled, scrollToLine]);

  // "Sync lyrics" button handler
  const handleResync = useCallback(() => {
    setUserScrolled(false);
    if (activeLine >= 0) scrollToLine(activeLine);
  }, [activeLine, scrollToLine]);

  // Stable ref callback factory — avoids new closures per line on each render
  const setLineRef = useCallback(
    (i: number) => (el: HTMLParagraphElement | null) => {
      lineRefs.current[i] = el;
    },
    [],
  );

  if (loading) {
    return (
      <div className="flex flex-col gap-3 py-10">
        {[72, 55, 85, 40, 68, 90, 50, 75, 60, 45, 80, 35].map((w, i) => (
          <div
            key={i}
            className="h-[22px] rounded bg-th-hl-med animate-pulse"
            style={{ width: `${w}%`, animationDelay: `${i * 80}ms` }}
          />
        ))}
      </div>
    );
  }

  if (error || (!lyrics?.lyrics && lrcLines.length === 0)) {
    return (
      <div className="flex flex-col items-center justify-center py-16 text-th-text-disabled">
        <Mic2 size={40} className="mb-3" />
        <p className="text-sm">{t("lyrics.empty")}</p>
      </div>
    );
  }

  // Synced lyrics view (from subtitles/LRC)
  if (lrcLines.length > 0) {
    return (
      <div className="relative overflow-hidden h-full">
        <div
          ref={containerRef}
          className="h-full overflow-y-auto overflow-x-hidden flex flex-col gap-3 py-10 pr-0 scrollbar-thin scrollbar-thumb-th-button scrollbar-track-transparent"
          dir={lyrics?.isRightToLeft ? "rtl" : "ltr"}
        >
          {lrcLines.map((line, i) => (
            <LyricsLine
              key={i}
              text={line.text}
              time={line.time}
              isActive={i === activeLine}
              isPast={activeLine >= 0 && i < activeLine}
              lineRef={setLineRef(i)}
              onSeek={handleSeek}
            />
          ))}
          <div className="h-40" /> {/* bottom spacer */}
          {lyrics?.lyricsProvider && (
            <p className="text-[11px] text-th-text-disabled pb-4">
              {t("lyrics.providedBy", { provider: lyrics.lyricsProvider })}
            </p>
          )}
        </div>

        {/* Floating sync button — visible when user has scrolled away */}
        {userScrolled && (
          <button
            onClick={handleResync}
            className="absolute bottom-4 right-8 flex items-center gap-2 px-4 py-2.5 bg-th-accent text-th-on-accent text-[12px] font-bold rounded-full shadow-lg shadow-black/40 hover:brightness-110 active:scale-95 transition-[filter,transform] duration-150 animate-fadeIn"
          >
            <Mic2 size={14} />
            {t("lyrics.sync")}
          </button>
        )}
      </div>
    );
  }

  // Plain lyrics fallback
  return (
    <div className="py-8 px-2" dir={lyrics?.isRightToLeft ? "rtl" : "ltr"}>
      <div className="whitespace-pre-wrap text-[18px] leading-loose text-th-text-faint">
        {lyrics?.lyrics}
      </div>
      {lyrics?.lyricsProvider && (
        <p className="mt-8 text-[11px] text-th-text-disabled">
          {t("lyrics.providedBy", { provider: lyrics.lyricsProvider })}
        </p>
      )}
    </div>
  );
});

// ─── Credits Tab ─────────────────────────────────────────────────────────────

function SkeletonBar({ className = "" }: { className?: string }) {
  return <div className={`animate-pulse rounded bg-th-hl-med ${className}`} />;
}

function SkeletonRow({ first = false }: { first?: boolean }) {
  return (
    <div
      className={`flex flex-col gap-1.5 py-4 ${first ? "" : "border-t border-th-border-subtle"}`}
    >
      <SkeletonBar className="h-3 w-20" />
      <SkeletonBar className="h-[18px] w-48" />
    </div>
  );
}

const CreditsTab = memo(function CreditsTab() {
  const { t } = useTranslation(["player", "common"]);
  const currentTrack = useAtomValue(currentTrackAtom);
  const { navigateToArtist } = useNavigation();
  const {
    credits,
    loading: creditsLoading,
    error: creditsError,
  } = useTrackCredits(currentTrack?.id);
  const [bio, setBio] = useState<string | null>(null);
  const [bioLoading, setBioLoading] = useState(false);

  useEffect(() => {
    const artistId = currentTrack?.artist?.id;
    if (!artistId) {
      setBio(null);
      return;
    }

    let active = true;
    setBioLoading(true);
    setBio(null);

    getArtistBio(artistId)
      .then((result) => {
        if (active) setBio(result || null);
      })
      .catch(() => {
        if (active) setBio(null);
      })
      .finally(() => {
        if (active) setBioLoading(false);
      });

    return () => {
      active = false;
    };
  }, [currentTrack?.artist?.id]);

  const handleArtistLink = useCallback(
    (artistId: number, name: string) => {
      navigateToArtist(artistId, { name });
    },
    [navigateToArtist],
  );

  const hasNoCredits =
    !creditsLoading && (creditsError || credits.length === 0);
  const releaseDate = shortReleaseDate(currentTrack);
  if (hasNoCredits && !bioLoading && !bio) {
    return (
      <div className="flex flex-col items-center justify-center py-16 text-th-text-disabled">
        <Users size={40} className="mb-3" />
        <p className="text-sm">{t("credits.empty")}</p>
      </div>
    );
  }

  return (
    <div className="flex flex-col">
      {/* Track metadata + credits — unified row list */}
      {currentTrack && (
        <>
          <CreditRow
            label={t("credits.title")}
            value={getTrackDisplayTitle(currentTrack)}
            first
          />
          <CreditRow
            label={t("common:media.artists")}
            value={getTrackArtistDisplay(currentTrack)}
          />
          {currentTrack.album?.title && (
            <CreditRow
              label={t("common:media.album")}
              value={currentTrack.album.title}
            />
          )}
          {releaseDate && (
            <CreditRow label={t("credits.released")} value={releaseDate} />
          )}
          {currentTrack.copyright && (
            <CreditRow
              label={t("credits.label")}
              value={currentTrack.copyright}
            />
          )}
        </>
      )}

      {/* Credit roles */}
      {creditsLoading ? (
        <>
          {[...Array(4)].map((_, i) => (
            <SkeletonRow key={i} />
          ))}
        </>
      ) : (
        credits.map((credit, i) => (
          <CreditRow
            key={`${credit.creditType}-${i}`}
            label={credit.creditType}
            value={credit.contributors.map((c) => c.name).join(", ")}
          />
        ))
      )}

      {/* Artist bio */}
      {bioLoading && (
        <div className="flex flex-col gap-2.5 pt-6 mt-2">
          <SkeletonBar className="h-5 w-12" />
          <SkeletonBar className="h-4 w-full" />
          <SkeletonBar className="h-4 w-full" />
          <SkeletonBar className="h-4 w-5/6" />
          <SkeletonBar className="h-4 w-3/4" />
        </div>
      )}
      {!bioLoading && bio && (
        <div className="flex flex-col pt-6 mt-2">
          <h3 className="text-[16px] font-bold text-th-text-primary mb-3">
            {t("credits.bio")}
          </h3>
          <BioText
            bio={bio}
            onArtistClick={handleArtistLink}
            className="text-th-text-secondary"
          />
        </div>
      )}
    </div>
  );
});

function CreditRow({
  label,
  value,
  first = false,
}: {
  label: string;
  value: string;
  first?: boolean;
}) {
  return (
    <div
      className={`flex flex-col gap-1 py-4 ${first ? "" : "border-t border-th-border-subtle"}`}
    >
      <span className="text-[11px] font-bold text-th-text-faint uppercase tracking-widest">
        {label}
      </span>
      <span className="text-[15px] text-th-text-primary font-medium leading-relaxed">
        {value}
      </span>
    </div>
  );
}

// ─── Shared Track Row ────────────────────────────────────────────────────────

function TrackRow({
  track,
  isActive,
  isPlaying,
  dimmed,
  onClick,
  onRemove,
  isFav,
  onToggleFavorite,
  onArtistClick,
  onAlbumClick,
}: {
  track: Track;
  isActive: boolean;
  isPlaying: boolean;
  dimmed?: boolean;
  onClick: () => void;
  onRemove?: () => void;
  isFav?: boolean;
  onToggleFavorite?: () => void;
  onArtistClick?: (artist: ArtistInfo) => void;
  onAlbumClick?: () => void;
}) {
  const { t } = useTranslation();
  const [contextMenu, setContextMenu] = useState<{
    x: number;
    y: number;
  } | null>(null);
  const dotsBtnRef = useRef<HTMLButtonElement | null>(null);
  const [dotsMenuOpen, setDotsMenuOpen] = useState(false);
  const { showToast } = useToast();
  // Don't grey out the currently-active row even if metadata flips.
  const unavailable = isTrackUnavailable(track) && !isActive;

  return (
    <>
      <div
        onClick={() => {
          if (unavailable) {
            showToast(t("trackUnavailable"), "info");
            return;
          }
          onClick();
        }}
        onContextMenu={(e) => {
          e.preventDefault();
          e.stopPropagation();
          setContextMenu({ x: e.clientX, y: e.clientY });
        }}
        className={`flex items-center gap-3 px-3 py-2 rounded-md transition-[background-color] duration-150 ${
          unavailable ? "cursor-default" : "cursor-pointer group"
        } ${
          isActive && !unavailable
            ? "bg-th-hl-med"
            : unavailable
              ? ""
              : "hover:bg-th-hl-faint"
        } ${dimmed || unavailable ? "opacity-50" : ""}`}
      >
        <div className="w-10 h-10 rounded bg-th-surface-hover overflow-hidden shrink-0 relative">
          <TidalImage
            src={getTidalImageUrl(trackCoverId(track), 80)}
            alt={track.title}
            className="w-full h-full"
          />
          {isActive && isPlaying && !unavailable && (
            <div className="absolute inset-0 bg-black/40 flex items-center justify-center">
              <div className="flex items-end gap-[2px] h-3.5">
                <span className="w-[2px] h-full bg-th-accent rounded-full playing-bar" />
                <span
                  className="w-[2px] h-full bg-th-accent rounded-full playing-bar"
                  style={{ animationDelay: "0.2s" }}
                />
                <span
                  className="w-[2px] h-full bg-th-accent rounded-full playing-bar"
                  style={{ animationDelay: "0.4s" }}
                />
              </div>
            </div>
          )}
        </div>
        <div className="flex-1 min-w-0">
          <div className="flex items-center gap-1.5 min-w-0">
            <p
              className={`text-[13px] font-medium truncate ${
                isActive ? "text-th-accent" : "text-th-text-primary"
              }`}
            >
              {getTrackDisplayTitle(track)}
            </p>
            {track.explicit && <ExplicitBadge />}
            {track.ai && <AiBadge />}
          </div>
          <p className="text-[11px] text-th-text-muted truncate">
            <TrackArtists
              artists={track.artists}
              artist={track.artist}
              className={
                onArtistClick
                  ? "hover:text-th-text-primary hover:underline cursor-pointer"
                  : ""
              }
              onArtistClick={onArtistClick}
            />
            {track.album?.title && (
              <>
                <span className="mx-1">&middot;</span>
                <span
                  className={
                    onAlbumClick
                      ? "hover:text-th-text-primary hover:underline cursor-pointer"
                      : ""
                  }
                  onClick={
                    onAlbumClick
                      ? (e) => {
                          e.stopPropagation();
                          onAlbumClick();
                        }
                      : undefined
                  }
                >
                  {track.album.title}
                </span>
              </>
            )}
          </p>
        </div>
        <div className="flex items-center gap-0.5 shrink-0">
          {/* Three dots menu */}
          <button
            ref={dotsBtnRef}
            onClick={(e) => {
              e.stopPropagation();
              setDotsMenuOpen(true);
            }}
            className="w-7 h-7 rounded-full flex items-center justify-center text-th-text-disabled hover:text-th-text-primary hover:bg-th-border-subtle transition-colors duration-150"
            title={t("moreOptions")}
          >
            <MoreHorizontal size={15} />
          </button>

          {/* Heart / favorite */}
          {onToggleFavorite && (
            <button
              onClick={(e) => {
                e.stopPropagation();
                onToggleFavorite();
              }}
              className="w-7 h-7 rounded-full flex items-center justify-center hover:bg-th-border-subtle transition-colors duration-150"
              title={isFav ? t("removeFromLovedTracks") : t("addToLovedTracks")}
            >
              <Heart
                size={15}
                className={
                  isFav
                    ? "text-th-accent"
                    : "text-th-text-disabled hover:text-th-text-primary"
                }
                fill={isFav ? "currentColor" : "none"}
              />
            </button>
          )}

          {onRemove && (
            <button
              onClick={(e) => {
                e.stopPropagation();
                onRemove();
              }}
              className="w-7 h-7 rounded-full flex items-center justify-center text-th-text-disabled hover:text-th-text-primary hover:bg-th-border-subtle transition-colors duration-150"
              title={t("remove")}
            >
              <X size={14} />
            </button>
          )}
        </div>
      </div>

      {/* Context menu (right-click) */}
      {contextMenu && (
        <TrackContextMenu
          track={track}
          index={0}
          anchorRef={
            { current: null } as React.RefObject<HTMLButtonElement | null>
          }
          cursorPosition={contextMenu}
          onClose={() => setContextMenu(null)}
        />
      )}

      {/* Context menu (dots button) */}
      {dotsMenuOpen && (
        <TrackContextMenu
          track={track}
          index={0}
          anchorRef={dotsBtnRef}
          onClose={() => setDotsMenuOpen(false)}
        />
      )}
    </>
  );
}

// ─── Queue Tab Wrapper (owns the scroll container ref for virtualization) ────

function QueueTabWrapper() {
  const [scrollEl, setScrollEl] = useState<HTMLDivElement | null>(null);
  return (
    <div
      ref={setScrollEl}
      className="absolute inset-0 overflow-y-auto px-6 py-4 scrollbar-thin scrollbar-thumb-th-button scrollbar-track-transparent"
    >
      {scrollEl && <QueueTab scrollEl={scrollEl} />}
    </div>
  );
}

// ─── Main Drawer ─────────────────────────────────────────────────────────────

const SLIDE_MS = 250;

export default function NowPlayingDrawer() {
  const { t } = useTranslation(["player", "common"]);
  const currentTrack = useAtomValue(currentTrackAtom);
  const videoCovers = useAtomValue(videoCoversAtom);
  const animatedCover = videoCovers && Boolean(currentTrack?.album?.videoCover);
  const { drawerOpen, setDrawerOpen, drawerTab, setDrawerTab } = useDrawer();
  useEscapeDismiss(
    drawerOpen,
    () => setDrawerOpen(false),
    DISMISS_PRIORITY.drawer,
  );
  const setMaximized = useSetAtom(maximizedPlayerAtom);
  const showing = useAtomValue(drawerShowingAtom);
  // The animated cover plays only while the drawer can be seen, but holds on
  // through the close slide so it doesn't cut to the still mid-animation.
  const [coverLive, setCoverLive] = useState(showing);
  if (showing && !coverLive) setCoverLive(true);
  useEffect(() => {
    if (showing) return;
    const id = window.setTimeout(() => setCoverLive(false), SLIDE_MS);
    return () => window.clearTimeout(id);
  }, [showing]);
  const nativeChrome = useAtomValue(decorationsAtom);
  const hideTitleBar = useAtomValue(hideTitleBarAtom);
  // The custom title bar is in normal flow, so a top:0 overlay paints over its
  // drag region and window buttons — leave it uncovered when it's showing.
  const titleBarInset = !nativeChrome && !hideTitleBar ? TITLEBAR_HEIGHT : 0;
  const currentVideo = useAtomValue(currentVideoAtom);
  const { fullscreenVideo } = useVideoPlayback();
  const {
    columnRef: coverColumnRef,
    textRef: coverTextRef,
    size: coverSize,
  } = useFittedCoverSize();
  const activeTab = (drawerTab || "queue") as TabId;
  const isLocal = useAtomValue(currentTrackIsLocalAtom);
  const tabs = isLocal ? TABS.filter((t) => t.id === "queue") : TABS;
  const setActiveTab = (tab: TabId) => setDrawerTab(tab);

  const vibrantColor = currentTrack?.album?.vibrantColor;

  const overlayGradient = useMemo(() => {
    if (!vibrantColor) return "none";
    const hex = vibrantColor.replace(/^#/, "");
    const r = parseInt(hex.slice(0, 2), 16);
    const g = parseInt(hex.slice(2, 4), 16);
    const b = parseInt(hex.slice(4, 6), 16);
    if (isNaN(r) || isNaN(g) || isNaN(b)) return "none";
    return `linear-gradient(rgba(${r}, ${g}, ${b}, 0.28) 0%, rgba(${r}, ${g}, ${b}, 0) 90%)`;
  }, [vibrantColor]);

  // Don't render anything until there's a track to show
  if (!currentTrack) return null;

  return (
    <div
      className={`fixed inset-x-0 bottom-[90px] z-40 flex flex-col transition-[visibility] ${
        drawerOpen ? "visible" : "invisible delay-200"
      }`}
      style={{ top: titleBarInset }}
      data-offscreen={showing ? undefined : ""}
    >
      {/* Backdrop */}
      <div
        className={`absolute inset-0 bg-black/80 transition-opacity duration-200 ${
          drawerOpen ? "opacity-100" : "opacity-0"
        }`}
        onClick={() => setDrawerOpen(false)}
      />

      {/* Drawer content — GPU-promoted layer for smooth animation */}
      <div
        className="relative z-10 flex-1 flex overflow-hidden bg-th-base"
        style={{
          transform: drawerOpen
            ? "translate3d(0,0,0)"
            : "translate3d(0,100%,0)",
          transition: `transform ${SLIDE_MS}ms cubic-bezier(0.32, 0.72, 0, 1)`,
          willChange: "transform",
          backfaceVisibility: "hidden",
        }}
      >
        {/* Gradient overlay from dominant album color (adaptive brightness) */}
        <div
          className="absolute inset-0 pointer-events-none z-0"
          style={{
            backgroundImage: overlayGradient,
            transition: "background-image 1000ms ease-in-out",
          }}
        />

        {/* Left: Album Art — 45% (cover sized to fit the column in both axes) */}
        <div
          ref={coverColumnRef}
          className="relative z-[1] w-[45%] flex flex-col items-center justify-center p-10"
          style={{ gap: COVER_TEXT_GAP }}
        >
          <div
            className="w-full aspect-square shrink-0"
            style={{ maxWidth: MAX_COVER_SIZE, width: coverSize ?? undefined }}
          >
            {animatedCover && coverLive ? (
              <TidalVideoCover
                cover={currentTrack.album?.cover}
                videoCover={currentTrack.album?.videoCover}
                size={1280}
                imageSize={640}
                alt={currentTrack.album?.title || currentTrack.title}
                className="w-full h-full rounded-lg overflow-hidden"
              />
            ) : animatedCover ? (
              // Hidden: the video's still, without TiltCover's WebGL setup.
              <div className="w-full h-full rounded-lg overflow-hidden">
                <TidalImage
                  src={getTidalImageUrl(currentTrack.album?.cover, 640)}
                  alt={currentTrack.album?.title || currentTrack.title}
                  className="w-full h-full"
                />
              </div>
            ) : (
              <TiltCover className="w-full h-full rounded-lg">
                <TidalImage
                  src={getTidalImageUrl(trackCoverId(currentTrack), 640)}
                  alt={currentTrack.album?.title || currentTrack.title}
                  className="w-full h-full"
                />
              </TiltCover>
            )}
          </div>
          <div
            ref={coverTextRef}
            className="shrink-0 text-center w-full max-w-[520px]"
          >
            <div className="flex items-center justify-center gap-2 min-w-0">
              <h2 className="text-[22px] font-bold text-th-text-primary truncate min-w-0">
                {getTrackDisplayTitle(currentTrack)}
              </h2>
              {currentTrack.explicit && <ExplicitBadge />}
              {currentTrack.ai && <AiBadge />}
            </div>
            <p className="text-[15px] text-th-text-muted truncate mt-1">
              {getTrackArtistDisplay(currentTrack)}
            </p>
          </div>
        </div>

        {/* Right: Tabs — 55% */}
        <div className="relative z-[1] w-[55%] flex flex-col min-w-0 border-l border-th-border-subtle">
          {/* Tab bar + close */}
          <div className="flex items-center justify-between px-6 pt-5 pb-2">
            <div className="flex items-center gap-1 flex-wrap">
              {tabs.map((tab) => (
                <button
                  key={tab.id}
                  onClick={() => setActiveTab(tab.id)}
                  className={`flex items-center gap-2 px-4 py-2 rounded-full text-[13px] font-medium transition-colors duration-150 ${
                    activeTab === tab.id
                      ? "bg-th-hl-strong text-th-text-primary"
                      : "text-th-text-muted hover:text-th-text-primary hover:bg-th-hl-faint"
                  }`}
                >
                  <tab.icon size={14} />
                  {t(tab.labelKey)}
                </button>
              ))}
            </div>
            <div className="flex items-center gap-1 shrink-0 ml-2">
              <button
                onClick={() =>
                  currentVideo ? fullscreenVideo() : setMaximized(true)
                }
                className="w-8 h-8 rounded-full flex items-center justify-center text-th-text-muted hover:text-th-text-primary hover:bg-th-hl-med transition-colors duration-150"
                title={
                  currentVideo
                    ? t("fullscreen.openVideo")
                    : t("fullscreen.openPlayer")
                }
              >
                <Maximize2 size={18} />
              </button>
              <button
                onClick={() => setDrawerOpen(false)}
                className="w-8 h-8 rounded-full flex items-center justify-center text-th-text-muted hover:text-th-text-primary hover:bg-th-hl-med transition-colors duration-150"
              >
                <X size={18} />
              </button>
            </div>
          </div>

          {/* Tab content — only active tab mounted (Vaul pattern: always mounted, CSS-controlled visibility) */}
          <div className="flex-1 overflow-hidden relative">
            {activeTab === "queue" && <QueueTabWrapper />}
            {activeTab === "suggested" && (
              <div className="absolute inset-0 overflow-y-auto px-6 py-4 scrollbar-thin scrollbar-thumb-th-button scrollbar-track-transparent">
                <SuggestedTab />
              </div>
            )}
            {activeTab === "lyrics" && (
              <div className="absolute inset-0 overflow-y-auto pl-6 py-4 scrollbar-thin scrollbar-thumb-th-button scrollbar-track-transparent">
                <LyricsTab />
              </div>
            )}
            {activeTab === "credits" && (
              <div className="absolute inset-0 overflow-y-auto px-6 py-4 scrollbar-thin scrollbar-thumb-th-button scrollbar-track-transparent">
                <CreditsTab />
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
