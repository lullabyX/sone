import {
  Play,
  Heart,
  MoreHorizontal,
  Plus,
  ListPlus,
  ChevronUp,
  ChevronDown,
  Video,
  Check,
  Loader2,
} from "lucide-react";
import { type Track, getTidalImageUrl, getTrackDisplayTitle } from "../types";
import type { PlaylistReorder } from "../hooks/usePlaylistReorder";
import ExplicitBadge from "./ExplicitBadge";
import AiBadge from "./AiBadge";
import TidalImage from "./TidalImage";
import AddToPlaylistMenu from "./AddToPlaylistMenu";
import TrackContextMenu from "./TrackContextMenu";
import SelectionContextMenu from "./SelectionContextMenu";
import {
  useRef,
  useEffect,
  useLayoutEffect,
  useState,
  memo,
  useMemo,
  useId,
  useCallback,
} from "react";
import { useTranslation } from "react-i18next";
import {
  defaultRangeExtractor,
  useVirtualizer,
  type Range,
} from "@tanstack/react-virtual";
import { useAtomValue, useStore, atom } from "jotai";
import { currentTrackAtom, isPlayingAtom } from "../atoms/playback";
import { favoriteTrackIdsAtom, favoriteVideoIdsAtom } from "../atoms/favorites";
import { useNavigation } from "../hooks/useNavigation";
import { useFavorites } from "../hooks/useFavorites";
import { useToast } from "../contexts/ToastContext";
import {
  usePageContentElement,
  usePageOverlaySlot,
  usePageScrollElement,
} from "../contexts/PageScrollContext";
import { isTrackUnavailable } from "../lib/trackAvailability";
import { isContentBlocked } from "../lib/contentFilter";
import i18n from "../i18n";
import { formatDate } from "../lib/localeFormat";
import { localFormatLabel } from "../lib/localTracks";
import { useContentPrefs } from "../hooks/useContentPrefs";
import { TrackArtists } from "./TrackArtists";
import {
  TrackSelectionProvider,
  useIsRowSelected,
  useTrackSelectionActions,
  type TrackSelectionActions,
} from "../contexts/TrackSelectionContext";
import { rowKeys } from "../lib/trackSelection";
import { useEscapeDismiss } from "../hooks/useEscapeDismiss";
import { DISMISS_PRIORITY } from "../lib/dismissStack";
import { isKeyClaimed } from "../lib/keyClaim";
import { comboKey, shortcutsAtom } from "../lib/shortcuts";
import { pageZoom, useRowDrag } from "../hooks/useRowDrag";
import DragCard from "./DragCard";

type RowPointerDown = (
  e: React.PointerEvent<HTMLElement>,
  key: string,
  track: Track,
) => void;

interface TrackListProps {
  tracks: Track[];
  onPlay: (track: Track, index: number) => void;
  showDateAdded?: boolean;
  /** Songs from the user's own files: Format in place of Date added, no heart
   *  or playlist button. */
  local?: boolean;
  showAlbum?: boolean;
  showCover?: boolean;
  showArtist?: boolean;
  onLoadMore?: () => void;
  hasMore?: boolean;
  loadingMore?: boolean;
  context?: "album" | "playlist" | "favorites" | "search";
  /** Optional per-row display numbers (e.g. original playlist position when filtering) */
  trackDisplayNumbers?: number[];
  /** For "Remove from playlist" support */
  playlistId?: string;
  isUserPlaylist?: boolean;
  onTrackRemoved?: (index: number) => void;
  /** When provided, shows a dedicated "add to this playlist" button (immediate action, no menu) */
  onAddToCurrentPlaylist?: (track: Track) => void;
  sortable?: boolean;
  sortColumn?: string | null;
  sortDirection?: "ASC" | "DESC" | null;
  onSort?: (column: string | null, direction: "ASC" | "DESC" | null) => void;
  /** Column the list falls back to when the sort is cleared; it toggles instead of clearing. */
  defaultSortColumn?: string;
  sortLoading?: boolean;
  /** When true, rows render through @tanstack/react-virtual. Only paginated
   * callers (Loved tracks, Playlists) use this. */
  virtualize?: boolean;
  /** Ctrl/Shift-click, Ctrl+A and Esc select rows. Defaults to true. */
  selectable?: boolean;
  /** Required when several lists share one selection scope (album discs). */
  listId?: string;
  /** Offers to select every song once all loaded rows are selected. */
  selectAllTotal?: SelectAllTotal;
  /** A text filter hides some rows (the selection pill says so). */
  filtered?: boolean;
  /** Whether a selected song is still in the list's collection: one that
   *  left it (unloved, deleted elsewhere) leaves the selection. */
  inCollection?: (track: Track) => boolean;
  /** Rearranging an own playlist's songs. */
  reorder?: PlaylistReorder;
}

export interface SelectAllTotal {
  total: number;
  /** The list's name, when it has one. */
  label?: string;
  /** Resolves with every song of the list, in list order. */
  loadAll: () => Promise<Track[]>;
}

const CTRL_A = comboKey({ code: "KeyA", mod: true, shift: false, alt: false });
const ALT_UP = comboKey({
  code: "ArrowUp",
  mod: false,
  shift: false,
  alt: true,
});
const ALT_DOWN = comboKey({
  code: "ArrowDown",
  mod: false,
  shift: false,
  alt: true,
});
const noSelectionAtom = atom(false);

function isEditable(el: EventTarget | null): boolean {
  if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) {
    return true;
  }
  return (
    el instanceof HTMLElement &&
    (el.isContentEditable ||
      el.closest('[contenteditable]:not([contenteditable="false"])') !== null)
  );
}

function formatDuration(seconds: number): string {
  const mins = Math.floor(seconds / 60);
  const secs = seconds % 60;
  return `${mins}:${secs.toString().padStart(2, "0")}`;
}

function formatDateAdded(dateString?: string): string {
  if (!dateString) return "";
  const date = new Date(dateString);
  const now = new Date();
  const diffTime = Math.abs(now.getTime() - date.getTime());
  const diffDays = Math.ceil(diffTime / (1000 * 60 * 60 * 24));

  if (diffDays <= 7) return i18n.t("menus:trackList.thisWeek");
  if (diffDays <= 14) return i18n.t("menus:trackList.lastWeek");
  if (diffDays <= 30) return i18n.t("menus:trackList.lastMonth");

  return formatDate(date, {
    year: "numeric",
    month: "short",
    day: "numeric",
  });
}

/** Scrolls the selection's leading row (in the direction of travel) back
 *  into view if a nudge took it out. */
function revealLeadingRow(
  list: HTMLElement | null,
  scroller: HTMLElement | null,
  slot: HTMLElement | null,
  dir: -1 | 1,
) {
  if (!list || !scroller) return;
  const rows = [...list.querySelectorAll('[data-selected="true"]')].map((el) =>
    el.getBoundingClientRect(),
  );
  if (rows.length === 0) return;
  const lead = rows.reduce((a, b) =>
    (dir < 0 ? b.top < a.top : b.top > a.top) ? b : a,
  );
  const view = scroller.getBoundingClientRect();
  const pill = slot?.getBoundingClientRect();
  const bottom = pill && pill.height > 0 ? pill.top : view.bottom;
  const zoom = pageZoom();
  if (lead.top < view.top) scroller.scrollTop -= (view.top - lead.top) / zoom;
  else if (lead.bottom > bottom) {
    scroller.scrollTop += (lead.bottom - bottom) / zoom;
  }
}

// ─── Memoized TrackRow ─────────────────────────────────────────────────────

interface TrackRowProps {
  track: Track;
  index: number;
  displayNumber?: number;
  gridCols: string;
  showCover: boolean;
  showArtist: boolean;
  showAlbum: boolean;
  showDateAdded: boolean;
  local: boolean;
  context: string;
  onPlay: (track: Track, index: number) => void;
  playlistId?: string;
  isUserPlaylist?: boolean;
  onTrackRemoved?: (index: number) => void;
  onAddToCurrentPlaylist?: (track: Track) => void;
  rowKey: string;
  selectable: boolean;
  /** True while the scope holds any selection. */
  selecting: boolean;
  /** Called with the row's key while its menu is open, then with null. */
  onMenuRow?: (key: string | null) => void;
  onDragPointerDown?: RowPointerDown;
}

const TrackRow = memo(function TrackRow({
  track,
  index,
  displayNumber,
  gridCols,
  showCover,
  showArtist,
  showAlbum,
  showDateAdded,
  local,
  context,
  onPlay,
  playlistId,
  isUserPlaylist,
  onTrackRemoved,
  onAddToCurrentPlaylist,
  rowKey,
  selectable,
  selecting,
  onMenuRow,
  onDragPointerDown,
}: TrackRowProps) {
  const { t } = useTranslation(["menus", "common"]);
  const favoriteTrackIds = useAtomValue(favoriteTrackIdsAtom);
  const favoriteVideoIds = useAtomValue(favoriteVideoIdsAtom);
  const { navigateToAlbum } = useNavigation();
  const {
    addFavoriteTrack,
    removeFavoriteTrack,
    addFavoriteVideo,
    removeFavoriteVideo,
  } = useFavorites();
  const { showToast } = useToast();

  const isVideo = track.itemType === "video";

  const [playlistMenuOpen, setPlaylistMenuOpen] = useState(false);
  const [contextMenuOpen, setContextMenuOpen] = useState(false);
  const [bulkMenu, setBulkMenu] = useState(false);
  const [contextMenuCursorPos, setContextMenuCursorPos] = useState<
    { x: number; y: number } | undefined
  >(undefined);
  useEffect(() => {
    if (!contextMenuOpen || !onMenuRow) return;
    onMenuRow(rowKey);
    return () => onMenuRow(null);
  }, [contextMenuOpen, onMenuRow, rowKey]);
  const plusButtonRef = useRef<HTMLButtonElement>(null);
  const dotsButtonRef = useRef<HTMLButtonElement>(null);

  const contentPrefs = useContentPrefs();
  const isBlocked = isContentBlocked(track, contentPrefs);

  const isActiveAtom = useMemo(
    () => atom((get) => (get(currentTrackAtom)?.id ?? null) === track.id),
    [track.id],
  );
  const isActive = useAtomValue(isActiveAtom);

  const isPlayingHereAtom = useMemo(
    () =>
      atom(
        (get) =>
          (get(currentTrackAtom)?.id ?? null) === track.id &&
          get(isPlayingAtom),
      ),
    [track.id],
  );
  const playing = useAtomValue(isPlayingHereAtom);

  // Don't grey out the actively-playing row even if its metadata has been
  // refreshed to streamReady:false — audio is the source of truth. Videos are
  // never gated on audio stream flags.
  const isUnavailable = !isVideo && isTrackUnavailable(track) && !isActive;
  const isInactive = isBlocked || isUnavailable;

  const selectionActions = useTrackSelectionActions();
  const sel = selectable ? selectionActions : null;
  const rowSelected = useIsRowSelected(rowKey);
  const isSelected = sel !== null && rowSelected;

  const isFav = isVideo
    ? favoriteVideoIds.has(track.id)
    : favoriteTrackIds.has(track.id);

  const toggleFavorite = async (e: React.MouseEvent) => {
    e.stopPropagation();
    try {
      if (isVideo) {
        if (isFav) {
          await removeFavoriteVideo(track.id);
        } else {
          await addFavoriteVideo(track.id);
        }
      } else if (isFav) {
        await removeFavoriteTrack(track.id);
      } else {
        await addFavoriteTrack(track.id, track);
      }
    } catch (err) {
      console.error("Failed to toggle favorite", err);
    }
  };

  const handlePlusClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    setContextMenuOpen(false);
    setPlaylistMenuOpen((prev) => !prev);
  };

  const handleDotsClick = (e: React.MouseEvent) => {
    e.stopPropagation();
    setPlaylistMenuOpen(false);
    setContextMenuCursorPos(undefined);
    setBulkMenu(false);
    setContextMenuOpen((prev) => !prev);
  };

  const handleRowContextMenu = (e: React.MouseEvent) => {
    e.preventDefault();
    e.stopPropagation();
    setPlaylistMenuOpen(false);
    setContextMenuCursorPos({ x: e.clientX, y: e.clientY });
    setBulkMenu(isSelected);
    setContextMenuOpen(true);
  };

  // Capture phase so a modified click on an artist or album link selects
  // instead of navigating. Menus portal out of the row, so check the DOM.
  const handleClickCapture = (e: React.MouseEvent) => {
    if (!sel || isBlocked) return;
    if (!e.currentTarget.contains(e.target as Node)) return;
    const additive = e.ctrlKey || e.metaKey;
    if (!additive && !e.shiftKey) return;
    e.stopPropagation();
    e.preventDefault();
    if (e.shiftKey) {
      window.getSelection()?.removeAllRanges();
      sel.range(rowKey, additive);
    } else {
      sel.toggle(rowKey, track);
    }
  };

  const handleClick = (e: React.MouseEvent) => {
    if (isBlocked) return;
    if (sel && selecting) {
      if (!e.currentTarget.contains(e.target as Node)) return;
      if (isUnavailable && !isSelected) {
        showToast(t("common:trackUnavailable"), "info");
        return;
      }
      sel.toggle(rowKey, track);
      return;
    }
    if (isUnavailable) {
      showToast(t("common:trackUnavailable"), "info");
      return;
    }
    sel?.markActive();
    onPlay(track, index);
  };

  const rowState = isInactive
    ? "opacity-40 cursor-default"
    : `cursor-pointer group ${
        isSelected ? "" : isActive ? "bg-th-hl-faint" : "hover:bg-th-hl-faint"
      }`;

  return (
    <div
      data-row-key={rowKey}
      data-selected={isSelected ? "true" : undefined}
      onClickCapture={handleClickCapture}
      onClick={handleClick}
      onContextMenu={isBlocked ? undefined : handleRowContextMenu}
      onPointerDown={
        onDragPointerDown && !isBlocked
          ? (e) => onDragPointerDown(e, rowKey, track)
          : undefined
      }
      className={`grid gap-4 px-4 py-2.5 rounded-md transition-colors items-center ${rowState}${
        isSelected ? " bg-th-accent/10" : ""
      }${selecting ? " select-none" : ""}`}
      style={{ gridTemplateColumns: gridCols }}
    >
      {/* Track Number / Playing Indicator */}
      <div className="flex items-center justify-end">
        {isSelected ? (
          <span
            aria-label={t("selection.rowSelected")}
            className="flex items-center justify-center w-[18px] h-[18px] rounded-[4px] bg-th-accent text-black"
          >
            <Check size={13} strokeWidth={3} />
          </span>
        ) : playing ? (
          <div className="flex items-end gap-[3px] h-4">
            <span className="w-[3px] h-full bg-th-accent rounded-full playing-bar" />
            <span
              className="w-[3px] h-full bg-th-accent rounded-full playing-bar"
              style={{ animationDelay: "0.2s" }}
            />
            <span
              className="w-[3px] h-full bg-th-accent rounded-full playing-bar"
              style={{ animationDelay: "0.4s" }}
            />
          </div>
        ) : (
          <>
            <span
              className={`text-[15px] tabular-nums group-hover:hidden ${
                isActive ? "text-th-accent" : "text-th-text-muted"
              }`}
            >
              {displayNumber != null
                ? displayNumber
                : context === "album"
                  ? (track.trackNumber ?? index + 1)
                  : index + 1}
            </span>
            <Play
              size={14}
              fill="currentColor"
              className="text-th-text-primary hidden group-hover:block"
            />
          </>
        )}
      </div>

      {/* Title + Thumbnail */}
      <div className="flex items-center gap-3 min-w-0">
        {showCover && (
          <div className="relative w-10 h-10 shrink-0 rounded bg-th-surface-hover overflow-hidden">
            <TidalImage
              src={getTidalImageUrl(
                isVideo ? track.imageId : track.album?.cover,
                160,
              )}
              alt={track.album?.title || track.title}
              className="w-full h-full object-cover"
            />
            {isVideo && (
              <div className="absolute bottom-0.5 right-0.5 flex items-center justify-center w-4 h-4 rounded bg-black/70">
                <Video size={10} className="text-white" />
              </div>
            )}
          </div>
        )}
        <div className="flex flex-col justify-center min-w-0">
          <div className="flex items-center gap-1.5 min-w-0">
            <span
              className={`text-[15px] font-medium truncate leading-snug ${
                isActive ? "text-th-accent" : "text-th-text-primary"
              }`}
            >
              {getTrackDisplayTitle(track)}
            </span>
            {isVideo && (
              <span className="shrink-0 inline-flex items-center justify-center px-1 h-[15px] rounded-[3px] bg-th-text-faint/15 text-th-text-muted text-[9px] font-bold uppercase leading-none tracking-wide">
                {t("common:media.video")}
              </span>
            )}
            {track.explicit && <ExplicitBadge />}
            {track.ai && <AiBadge />}
          </div>
          {!showArtist && (
            <span className="text-[13px] text-th-text-muted truncate leading-snug">
              <TrackArtists
                artists={track.artists}
                artist={track.artist}
                className="hover:text-th-text-primary hover:underline transition-colors cursor-pointer"
              />
            </span>
          )}
        </div>
      </div>

      {/* Artist (Column) */}
      {showArtist && (
        <div className="flex items-center min-w-0">
          <span className="text-[14px] text-th-text-muted truncate">
            {local ? (
              (track.artist?.name ?? t("common:unknownArtist"))
            ) : (
              <TrackArtists
                artists={track.artists}
                artist={track.artist}
                className="hover:text-th-text-primary hover:underline transition-colors cursor-pointer"
              />
            )}
          </span>
        </div>
      )}

      {/* Album */}
      {showAlbum && (
        <div className="flex items-center min-w-0">
          {local && !track.album?.id ? (
            <span className="text-[14px] text-th-text-muted truncate">
              {track.album?.title}
            </span>
          ) : (
            <span
              data-row-link
              className="text-[14px] text-th-text-muted truncate hover:text-th-text-primary hover:underline transition-colors cursor-pointer"
              onClick={(e) => {
                e.stopPropagation();
                if (track.album?.id) {
                  navigateToAlbum(track.album.id, {
                    title: track.album.title,
                    cover: track.album.cover,
                    artistName: track.artist?.name,
                  });
                }
              }}
            >
              {track.album?.title || ""}
            </span>
          )}
        </div>
      )}

      {local && (
        <div className="flex items-center min-w-0">
          <span className="text-[13px] text-th-text-muted truncate">
            {track.local && localFormatLabel(track.local.format)}
          </span>
        </div>
      )}

      {/* Date Added: long dates ("28 de ago. de 2024") reach into the free
          space beside the time. */}
      {showDateAdded && (
        <div className="flex items-center min-w-0 -mr-9">
          <span className="text-[14px] text-th-text-muted truncate">
            {formatDateAdded(track.dateAdded)}
          </span>
        </div>
      )}

      {/* Duration */}
      <div className="flex items-center justify-end text-[14px] text-th-text-muted tabular-nums">
        {formatDuration(track.duration)}
      </div>

      {/* Actions */}
      <div className="flex items-center justify-end gap-2">
        <button
          ref={dotsButtonRef}
          className={`p-1.5 rounded-full transition-colors ${
            isBlocked
              ? "hidden"
              : contextMenuOpen
                ? "text-th-text-primary opacity-100"
                : `text-th-text-muted hover:text-th-text-primary ${
                    local ? "" : "opacity-0 group-hover:opacity-100"
                  }`
          }`}
          title={t("common:moreOptions")}
          onClick={handleDotsClick}
          disabled={isBlocked}
        >
          <MoreHorizontal size={18} />
        </button>
        {contextMenuOpen && bulkMenu && (
          <SelectionContextMenu
            anchorRef={dotsButtonRef}
            cursorPosition={contextMenuCursorPos}
            onClose={() => setContextMenuOpen(false)}
          />
        )}
        {contextMenuOpen && !bulkMenu && (
          <TrackContextMenu
            track={track}
            index={index}
            anchorRef={dotsButtonRef}
            cursorPosition={contextMenuCursorPos}
            onClose={() => setContextMenuOpen(false)}
            playlistId={playlistId}
            isUserPlaylist={isUserPlaylist}
            onTrackRemoved={onTrackRemoved}
            rowKey={sel ? rowKey : undefined}
          />
        )}
        {local ? null : onAddToCurrentPlaylist ? (
          <button
            className="p-1.5 rounded-full transition-colors text-th-text-muted hover:text-th-accent"
            title={t("trackList.addToThisPlaylist")}
            onClick={(e) => {
              e.stopPropagation();
              onAddToCurrentPlaylist(track);
            }}
          >
            <ListPlus size={18} />
          </button>
        ) : (
          <>
            <button
              ref={plusButtonRef}
              className={`p-1.5 rounded-full transition-colors ${
                playlistMenuOpen
                  ? "text-th-accent"
                  : "text-th-text-muted hover:text-th-text-primary"
              }`}
              title={t("common:addToPlaylist")}
              onClick={handlePlusClick}
            >
              <Plus size={18} />
            </button>
            {playlistMenuOpen && (
              <AddToPlaylistMenu
                trackIds={[track.id]}
                anchorRef={plusButtonRef}
                onClose={() => setPlaylistMenuOpen(false)}
              />
            )}
          </>
        )}
        {!local && (
          <button
            className={`p-1.5 rounded-full transition-colors ${isFav ? "text-th-accent" : "text-th-text-muted hover:text-th-text-primary"}`}
            title={
              isFav
                ? t("common:removeFromFavorites")
                : t("common:addToFavorites")
            }
            onClick={toggleFavorite}
          >
            <Heart size={18} fill={isFav ? "currentColor" : "none"} />
          </button>
        )}
      </div>
    </div>
  );
});

// ─── VirtualTrackRows ──────────────────────────────────────────────────────

interface VirtualTrackRowsProps {
  tracks: Track[];
  gridCols: string;
  showCover: boolean;
  showArtist: boolean;
  showAlbum: boolean;
  showDateAdded: boolean;
  local: boolean;
  context: string;
  onPlay: (track: Track, index: number) => void;
  trackDisplayNumbers?: number[];
  playlistId?: string;
  isUserPlaylist?: boolean;
  onTrackRemoved?: (index: number) => void;
  onAddToCurrentPlaylist?: (track: Track) => void;
  onLoadMore?: () => void;
  hasMore?: boolean;
  loadingMore?: boolean;
  rowKeys: string[];
  selectable: boolean;
  selecting: boolean;
  onDragPointerDown?: RowPointerDown;
}

function VirtualTrackRows({
  tracks,
  gridCols,
  showCover,
  showArtist,
  showAlbum,
  showDateAdded,
  local,
  context,
  onPlay,
  trackDisplayNumbers,
  playlistId,
  isUserPlaylist,
  onTrackRemoved,
  onAddToCurrentPlaylist,
  onLoadMore,
  hasMore,
  loadingMore,
  rowKeys: keys,
  selectable,
  selecting,
  onDragPointerDown,
}: VirtualTrackRowsProps) {
  const parentRef = useRef<HTMLDivElement>(null);
  const scrollEl = usePageScrollElement();
  const contentEl = usePageContentElement();
  const [scrollMargin, setScrollMargin] = useState(0);

  // Maintain scrollMargin: the list's offset within the scroll container.
  // Summed from the offsetParent chain rather than from rects plus scrollTop:
  // the rows this value positions, and the overflow they create, feed back into
  // the parent's rect, so a rect-derived margin diverges as the user scrolls
  // (736 -> 503 -> -1311 -> -3689 was the observed decay, which translated every
  // row thousands of pixels off-screen). offsetTop excludes scroll entirely.
  // Relies on Layout's container being a positioned ancestor, which it is.
  useLayoutEffect(() => {
    if (!parentRef.current || !scrollEl) return;
    const measure = () => {
      let node: HTMLElement | null = parentRef.current;
      let top = 0;
      for (let hops = 0; node && node !== scrollEl && hops < 32; hops++) {
        top += node.offsetTop;
        node = node.offsetParent as HTMLElement | null;
      }
      setScrollMargin(top);
    };
    measure();

    const ro = new ResizeObserver(measure);
    ro.observe(parentRef.current);
    const page = (contentEl ?? scrollEl).firstElementChild;
    if (page) ro.observe(page);
    ro.observe(scrollEl);

    return () => ro.disconnect();
  }, [scrollEl, contentEl]);

  // Load-bearing for the page's scrollHeight: 60 = a 40px cover + 20px py-2.5.
  // If this drifts from a real row's height the scrollbar shifts under a restore.
  // The 48 branch is unexercised — no caller passes no-cover — and is not
  // derived; a real no-cover row is ~50px with showArtist, ~58px without.
  const rowHeight = showCover ? 60 : 48;

  // Per entry, not per song: a playlist can hold the same song twice. Local
  // songs are listed once, and a scan that adds songs above them must not
  // remount their rows. A new function lays out every row again, so keep it.
  const getItemKey = useCallback(
    (i: number) => (local ? keys[i] : `${tracks[i]?.id}-${i}`),
    [local, keys, tracks],
  );

  // Keeps a row whose menu is open, also when a scan moves it out of view.
  const [menuRow, setMenuRow] = useState<string | null>(null);
  const menuIndex = useMemo(
    () => (menuRow === null ? -1 : keys.indexOf(menuRow)),
    [menuRow, keys],
  );
  const rangeExtractor = useCallback(
    (range: Range) => {
      const rows = defaultRangeExtractor(range);
      if (menuIndex < 0 || rows.includes(menuIndex)) return rows;
      return [...rows, menuIndex].sort((a, b) => a - b);
    },
    [menuIndex],
  );

  const virtualizer = useVirtualizer({
    count: tracks.length,
    getScrollElement: () => scrollEl,
    estimateSize: () => rowHeight,
    overscan: 8,
    scrollMargin,
    // The virtualizer scrolls its element to initialOffset once on attach, and
    // the default 0 would wipe a restored offset the moment this list mounts.
    // Resolved once and memoised on first read, so this relies on Layout's
    // element already being attached before any virtualized list first renders.
    initialOffset: () => scrollEl?.scrollTop ?? 0,
    getItemKey,
    rangeExtractor,
  });

  const virtualItems = virtualizer.getVirtualItems();

  // Sentinel-based load trigger: an IntersectionObserver watches a sentinel
  // positioned near the end of the virtualized spacer. Mirrors the
  // non-virtualized path's pagination semantics, and avoids the race where
  // overscan rows alone would satisfy a count-based threshold on mount.
  const sentinelRef = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    if (!onLoadMore) return;
    const sentinel = sentinelRef.current;
    if (!sentinel) return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries[0].isIntersecting && hasMore) {
          onLoadMore();
        }
      },
      { threshold: 0.1 },
    );
    observer.observe(sentinel);
    return () => observer.disconnect();
    // tracks.length re-arms the observer on growth: a restored offset can park
    // the viewport at max scroll with the sentinel already inside it, and
    // IntersectionObserver reports only crossings, never a standing overlap.
  }, [hasMore, onLoadMore, tracks.length]);

  return (
    <>
      <div
        ref={parentRef}
        style={{
          height: virtualizer.getTotalSize(),
          position: "relative",
          width: "100%",
        }}
      >
        {virtualItems.map((v) => {
          const track = tracks[v.index];
          if (!track) return null;
          return (
            // Deliberately unmeasured: estimateSize is exact for a fixed-height
            // row, and a hidden list would measure every row as 0 and make the
            // virtualizer scroll-adjust the shared container.
            <div
              key={v.key}
              data-index={v.index}
              style={{
                position: "absolute",
                top: 0,
                left: 0,
                right: 0,
                transform: `translateY(${v.start - virtualizer.options.scrollMargin}px)`,
              }}
            >
              <TrackRow
                track={track}
                index={v.index}
                displayNumber={trackDisplayNumbers?.[v.index]}
                gridCols={gridCols}
                showCover={showCover}
                showArtist={showArtist}
                showAlbum={showAlbum}
                showDateAdded={showDateAdded}
                local={local}
                context={context}
                onPlay={onPlay}
                playlistId={playlistId}
                isUserPlaylist={isUserPlaylist}
                onTrackRemoved={onTrackRemoved}
                onAddToCurrentPlaylist={onAddToCurrentPlaylist}
                rowKey={keys[v.index]}
                selectable={selectable}
                selecting={selecting}
                onMenuRow={local ? setMenuRow : undefined}
                onDragPointerDown={onDragPointerDown}
              />
            </div>
          );
        })}
        {hasMore && (
          <div
            ref={sentinelRef}
            aria-hidden
            style={{
              position: "absolute",
              top: Math.max(0, virtualizer.getTotalSize() - rowHeight * 10),
              left: 0,
              right: 0,
              height: 1,
              pointerEvents: "none",
            }}
          />
        )}
      </div>

      {/* Pagination skeletons — kept identical to the non-virtualized path. */}
      {hasMore && loadingMore && (
        <div className="flex flex-col">
          {Array.from({ length: 5 }).map((_, i) => (
            <div
              key={i}
              className="grid gap-4 px-4 py-2.5"
              style={{ gridTemplateColumns: gridCols }}
            >
              <div className="flex items-center justify-end">
                <div className="h-4 w-5 bg-th-surface-hover rounded animate-pulse" />
              </div>
              <div className="flex items-center gap-3 min-w-0">
                {showCover && (
                  <div className="w-10 h-10 shrink-0 rounded bg-th-surface-hover animate-pulse" />
                )}
                <div className="flex flex-col gap-1.5 min-w-0 flex-1">
                  <div className="h-4 w-3/5 bg-th-surface-hover rounded animate-pulse" />
                  <div className="h-3 w-2/5 bg-th-surface-hover/60 rounded animate-pulse" />
                </div>
              </div>
              {showArtist && (
                <div className="flex items-center">
                  <div className="h-3.5 w-3/5 bg-th-surface-hover/60 rounded animate-pulse" />
                </div>
              )}
              {showAlbum && (
                <div className="flex items-center">
                  <div className="h-3.5 w-3/5 bg-th-surface-hover/60 rounded animate-pulse" />
                </div>
              )}
              {showDateAdded && (
                <div className="flex items-center">
                  <div className="h-3.5 w-2/5 bg-th-surface-hover/60 rounded animate-pulse" />
                </div>
              )}
              <div className="flex items-center justify-end">
                <div className="h-3.5 w-8 bg-th-surface-hover/60 rounded animate-pulse" />
              </div>
              <div />
            </div>
          ))}
        </div>
      )}
    </>
  );
}

// ─── SortIndicator ─────────────────────────────────────────────────────────

function SortIndicator({ direction }: { direction: "ASC" | "DESC" }) {
  return direction === "ASC" ? (
    <ChevronUp size={14} className="inline ml-0.5" />
  ) : (
    <ChevronDown size={14} className="inline ml-0.5" />
  );
}

// ─── Select-all banner ─────────────────────────────────────────────────────

function SelectAllBanner({
  sel,
  keys,
  tracks,
  listId,
  offer,
}: {
  sel: TrackSelectionActions;
  keys: string[];
  tracks: Track[];
  listId?: string;
  offer: SelectAllTotal;
}) {
  const { t } = useTranslation("menus");
  // How many loaded rows are selected, once every selectable one is.
  const allAtom = useMemo(
    () =>
      atom((get) => {
        const selection = get(sel.selectionAtom);
        if (!sel.allSelected({ keys, tracks })) return 0;
        return keys.filter((k) => selection.byKey.has(k)).length;
      }),
    [sel, keys, tracks],
  );
  const selected = useAtomValue(allAtom);
  const store = useStore();
  const [loading, setLoading] = useState(false);
  const { showToast } = useToast();
  if (selected === 0) return null;

  const selectEverything = async () => {
    setLoading(true);
    try {
      const everything = await offer.loadAll();
      const allKeys = rowKeys(everything, listId);
      sel.selectAllLoaded({ keys: allKeys, tracks: everything });
      // The total counts songs that can't be played (or aren't listed).
      const { byKey } = store.get(sel.selectionAtom);
      const n = allKeys.filter((k) => byKey.has(k)).length;
      const missing = offer.total - n;
      if (missing > 0) {
        showToast(
          t("trackList.selectedSome", {
            selected: n,
            count: offer.total,
            missing,
          }),
        );
      }
    } catch {
      showToast(
        offer.label
          ? t("trackList.loadRestFailed", { list: offer.label })
          : t("trackList.loadRestFailedUnnamed"),
        "error",
      );
    } finally {
      setLoading(false);
    }
  };

  return (
    <div className="flex flex-wrap items-center justify-center gap-x-2 gap-y-1 px-4 py-2 mb-2 rounded-md bg-th-hl-faint text-[13px] text-th-text-secondary">
      <span>{t("trackList.allLoadedSelected", { count: selected })}</span>
      <button
        type="button"
        disabled={loading}
        onClick={() => void selectEverything()}
        className="inline-flex items-center gap-1.5 font-semibold text-th-accent hover:underline disabled:opacity-60"
      >
        {loading && <Loader2 size={13} className="animate-spin" />}
        {offer.label
          ? t("trackList.selectAll", {
              count: offer.total,
              list: offer.label,
            })
          : t("trackList.selectAllUnnamed", { count: offer.total })}
      </button>
    </div>
  );
}

// ─── TrackList ─────────────────────────────────────────────────────────────

export default memo(function TrackList(props: TrackListProps) {
  const outer = useTrackSelectionActions();
  const id = useId();
  const { playlistId, isUserPlaylist } = props;
  const options = useMemo(
    () => ({ playlistId, isUserPlaylist }),
    [playlistId, isUserPlaylist],
  );
  if (outer || props.selectable === false) return <TrackListBody {...props} />;
  return (
    <TrackSelectionProvider
      scopeId={`list:${id}:${playlistId ?? ""}`}
      options={options}
    >
      <TrackListBody {...props} />
    </TrackSelectionProvider>
  );
});

function TrackListBody({
  tracks,
  onPlay,
  showDateAdded = false,
  local = false,
  showAlbum = true,
  showCover = true,
  showArtist = true,
  onLoadMore,
  hasMore = false,
  loadingMore = false,
  context = "playlist",
  trackDisplayNumbers,
  playlistId,
  isUserPlaylist,
  onTrackRemoved,
  onAddToCurrentPlaylist,
  sortable = false,
  sortColumn,
  sortDirection,
  onSort,
  defaultSortColumn,
  sortLoading = false,
  virtualize = false,
  selectable = true,
  listId,
  selectAllTotal,
  filtered = false,
  inCollection,
  reorder,
}: TrackListProps) {
  const { t } = useTranslation(["menus", "common"]);
  const sentinelRef = useRef<HTMLDivElement | null>(null);

  const selectionActions = useTrackSelectionActions();
  const sel = selectable ? selectionActions : null;
  const store = useStore();
  const autoListId = useId();
  const registeredListId = listId ?? autoListId;
  const keys = useMemo(() => rowKeys(tracks, listId), [tracks, listId]);
  const snapshotRef = useRef({ keys, tracks, filtered });
  useLayoutEffect(() => {
    snapshotRef.current = { keys, tracks, filtered };
    sel?.listsChanged();
  }, [keys, tracks, filtered, sel]);
  useEffect(() => {
    if (!sel) return;
    return sel.registerList(registeredListId, () => snapshotRef.current);
  }, [sel, registeredListId]);
  useEffect(() => {
    if (!sel || !inCollection) return;
    const { byKey } = store.get(sel.selectionAtom);
    const gone = [...byKey]
      .filter(([, track]) => !inCollection(track))
      .map(([key]) => key);
    if (gone.length > 0) sel.forget(gone);
  }, [sel, store, inCollection]);

  const selectingAtom = useMemo(
    () =>
      sel
        ? atom((get) => get(sel.selectionAtom).order.length > 0)
        : noSelectionAtom,
    [sel],
  );
  const selecting = useAtomValue(selectingAtom);
  useEscapeDismiss(selecting, () => sel?.clear(), DISMISS_PRIORITY.selection);

  useEffect(() => {
    if (!sel) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented || isKeyClaimed(e)) return;
      if (e.code !== "KeyA" || !(e.ctrlKey || e.metaKey)) return;
      if (e.shiftKey || e.altKey) return;
      if (isEditable(e.target) || isEditable(document.activeElement)) return;
      if (!sel.isActiveScope()) return;
      const bindings = Object.values(store.get(shortcutsAtom));
      if (bindings.some((c) => comboKey(c) === CTRL_A)) return;
      e.preventDefault();
      sel.selectAllLoaded();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [sel, store]);

  const listRef = useRef<HTMLDivElement | null>(null);
  const scrollEl = usePageScrollElement();
  const overlaySlot = usePageOverlaySlot();
  const { onRowPointerDown, drag, cardRef, lineRef } = useRowDrag({
    reorder,
    sel,
    keys,
    tracks,
    hasMore,
    listRef,
  });

  useEffect(() => {
    if (!sel || !reorder?.enabled) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented || isKeyClaimed(e)) return;
      if (!e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
      const dir = e.code === "ArrowUp" ? -1 : e.code === "ArrowDown" ? 1 : 0;
      if (dir === 0) return;
      if (isEditable(e.target) || isEditable(document.activeElement)) return;
      if (!sel.isActiveScope()) return;
      const combo = dir < 0 ? ALT_UP : ALT_DOWN;
      const bindings = Object.values(store.get(shortcutsAtom));
      if (bindings.some((c) => comboKey(c) === combo)) return;
      const selected = sel.selectedTracks();
      if (selected.length === 0) return;
      e.preventDefault();
      reorder.nudge(selected, dir);
      requestAnimationFrame(() =>
        revealLeadingRow(listRef.current, scrollEl, overlaySlot, dir),
      );
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [sel, store, reorder, scrollEl, overlaySlot]);
  const observerRef = useRef<IntersectionObserver | null>(null);

  useEffect(() => {
    if (virtualize) return;
    if (!onLoadMore) return;

    if (observerRef.current) {
      observerRef.current.disconnect();
    }

    observerRef.current = new IntersectionObserver(
      (entries) => {
        if (entries[0].isIntersecting && hasMore) {
          onLoadMore();
        }
      },
      { threshold: 0.1 },
    );

    if (sentinelRef.current) {
      observerRef.current.observe(sentinelRef.current);
    }

    return () => observerRef.current?.disconnect();
  }, [hasMore, onLoadMore, virtualize, tracks.length]);

  // Build grid columns string
  const gridCols = useMemo(
    () =>
      [
        "36px", // #
        showCover ? "minmax(200px, 4fr)" : "minmax(200px, 4fr)", // Title (with or without cover)
        ...(showArtist ? ["minmax(120px, 2fr)"] : []),
        ...(showAlbum ? ["minmax(120px, 2fr)"] : []),
        ...(local ? ["minmax(100px, 1fr)"] : []), // Format
        ...(showDateAdded ? ["minmax(100px, 1fr)"] : []),
        "72px", // Time
        local ? "36px" : "100px", // Actions (always present for + and heart)
      ].join(" "),
    [showCover, showArtist, showAlbum, local, showDateAdded],
  );

  const handleHeaderClick = (column: string) => {
    if (!onSort) return;
    if (sortColumn === column) {
      if (column === defaultSortColumn) {
        onSort(column, sortDirection === "ASC" ? "DESC" : "ASC");
        return;
      }
      // Cycle ASC -> DESC -> unsorted (the playlist's saved/custom order)
      if (sortDirection === "DESC") {
        onSort(null, null);
      } else {
        onSort(column, "DESC");
      }
    } else {
      onSort(column, "ASC");
    }
  };

  return (
    <div className="flex flex-col w-full">
      {/* Header Row */}
      <div
        className="grid gap-4 px-4 py-3 border-b border-th-inset text-[12px] text-th-text-muted uppercase tracking-widest mb-2"
        style={{ gridTemplateColumns: gridCols }}
      >
        <span className="text-right">#</span>
        <span>
          {sortable ? (
            <span
              className="cursor-pointer select-none hover:text-th-accent whitespace-nowrap"
              onClick={() => handleHeaderClick("NAME")}
            >
              {t("trackList.title")}
              {sortColumn === "NAME" && sortDirection && (
                <SortIndicator direction={sortDirection} />
              )}
            </span>
          ) : (
            t("trackList.title")
          )}
        </span>
        {showArtist && (
          <span>
            {sortable ? (
              <span
                className="cursor-pointer select-none hover:text-th-accent whitespace-nowrap"
                onClick={() => handleHeaderClick("ARTIST")}
              >
                {t("common:media.artist")}
                {sortColumn === "ARTIST" && sortDirection && (
                  <SortIndicator direction={sortDirection} />
                )}
              </span>
            ) : (
              t("common:media.artist")
            )}
          </span>
        )}
        {showAlbum && (
          <span>
            {sortable ? (
              <span
                className="cursor-pointer select-none hover:text-th-accent whitespace-nowrap"
                onClick={() => handleHeaderClick("ALBUM")}
              >
                {t("common:media.album")}
                {sortColumn === "ALBUM" && sortDirection && (
                  <SortIndicator direction={sortDirection} />
                )}
              </span>
            ) : (
              t("common:media.album")
            )}
          </span>
        )}
        {local && (
          <span>
            {sortable ? (
              <span
                className="cursor-pointer select-none hover:text-th-accent whitespace-nowrap"
                onClick={() => handleHeaderClick("FORMAT")}
              >
                {t("trackList.format")}
                {sortColumn === "FORMAT" && sortDirection && (
                  <SortIndicator direction={sortDirection} />
                )}
              </span>
            ) : (
              t("trackList.format")
            )}
          </span>
        )}
        {showDateAdded && (
          <span>
            {sortable ? (
              <span
                className="cursor-pointer select-none hover:text-th-accent whitespace-nowrap"
                onClick={() => handleHeaderClick("DATE")}
              >
                {t("trackList.dateAdded")}
                {sortColumn === "DATE" && sortDirection && (
                  <SortIndicator direction={sortDirection} />
                )}
              </span>
            ) : (
              t("trackList.dateAdded")
            )}
          </span>
        )}
        <span className="text-right">
          {sortable ? (
            <span
              className="cursor-pointer select-none hover:text-th-accent whitespace-nowrap"
              onClick={() => handleHeaderClick("LENGTH")}
            >
              {t("trackList.time")}
              {sortColumn === "LENGTH" && sortDirection && (
                <SortIndicator direction={sortDirection} />
              )}
            </span>
          ) : (
            t("trackList.time")
          )}
        </span>
        <span /> {/* Actions column header */}
      </div>

      {sel && selectAllTotal && selectAllTotal.total > tracks.length && (
        <SelectAllBanner
          sel={sel}
          keys={keys}
          tracks={tracks}
          listId={listId}
          offer={selectAllTotal}
        />
      )}

      {/* Track Rows */}
      <div ref={listRef} className="relative flex flex-col">
        {reorder && (
          <div
            ref={lineRef}
            aria-hidden
            className="absolute left-0 right-0 top-0 h-0.5 rounded-full bg-th-accent pointer-events-none z-10"
            style={{ display: "none" }}
          />
        )}
        {drag && (
          <DragCard
            ref={cardRef}
            x={drag.x}
            y={drag.y}
            count={drag.count}
            title={drag.title}
          />
        )}
        {sortLoading ? (
          Array.from({ length: 20 }).map((_, i) => (
            <div
              key={i}
              className="grid gap-4 px-4 py-2.5"
              style={{ gridTemplateColumns: gridCols }}
            >
              <div className="flex items-center justify-end">
                <div className="h-4 w-5 bg-th-surface-hover rounded animate-pulse" />
              </div>
              <div className="flex items-center gap-3 min-w-0">
                {showCover && (
                  <div className="w-10 h-10 shrink-0 rounded bg-th-surface-hover animate-pulse" />
                )}
                <div className="flex flex-col gap-1.5 min-w-0 flex-1">
                  <div className="h-4 w-3/5 bg-th-surface-hover rounded animate-pulse" />
                  <div className="h-3 w-2/5 bg-th-surface-hover/60 rounded animate-pulse" />
                </div>
              </div>
              {showArtist && (
                <div className="flex items-center">
                  <div className="h-3.5 w-3/5 bg-th-surface-hover/60 rounded animate-pulse" />
                </div>
              )}
              {showAlbum && (
                <div className="flex items-center">
                  <div className="h-3.5 w-3/5 bg-th-surface-hover/60 rounded animate-pulse" />
                </div>
              )}
              {showDateAdded && (
                <div className="flex items-center">
                  <div className="h-3.5 w-2/5 bg-th-surface-hover/60 rounded animate-pulse" />
                </div>
              )}
              <div className="flex items-center justify-end">
                <div className="h-3.5 w-8 bg-th-surface-hover/60 rounded animate-pulse" />
              </div>
              <div />
            </div>
          ))
        ) : virtualize ? (
          <VirtualTrackRows
            tracks={tracks}
            gridCols={gridCols}
            showCover={showCover}
            showArtist={showArtist}
            showAlbum={showAlbum}
            showDateAdded={showDateAdded}
            local={local}
            context={context}
            onPlay={onPlay}
            trackDisplayNumbers={trackDisplayNumbers}
            playlistId={playlistId}
            isUserPlaylist={isUserPlaylist}
            onTrackRemoved={onTrackRemoved}
            onAddToCurrentPlaylist={onAddToCurrentPlaylist}
            onLoadMore={onLoadMore}
            hasMore={hasMore}
            loadingMore={loadingMore}
            rowKeys={keys}
            selectable={sel !== null}
            selecting={selecting}
            onDragPointerDown={onRowPointerDown}
          />
        ) : (
          tracks.map((track, index) => (
            <TrackRow
              key={local ? keys[index] : `${track.id}-${index}`}
              track={track}
              index={index}
              displayNumber={trackDisplayNumbers?.[index]}
              gridCols={gridCols}
              showCover={showCover}
              showArtist={showArtist}
              showAlbum={showAlbum}
              showDateAdded={showDateAdded}
              local={local}
              context={context}
              onPlay={onPlay}
              playlistId={playlistId}
              isUserPlaylist={isUserPlaylist}
              onTrackRemoved={onTrackRemoved}
              onAddToCurrentPlaylist={onAddToCurrentPlaylist}
              rowKey={keys[index]}
              selectable={sel !== null}
              selecting={selecting}
              onDragPointerDown={onRowPointerDown}
            />
          ))
        )}
      </div>

      {/* Infinite Scroll Sentinel (non-virtualized path only — virtualized
          path renders its own pagination skeletons inside VirtualTrackRows) */}
      {!virtualize && hasMore && (
        <div ref={sentinelRef}>
          {loadingMore ? (
            <div className="flex flex-col">
              {Array.from({ length: 5 }).map((_, i) => (
                <div
                  key={i}
                  className="grid gap-4 px-4 py-2.5"
                  style={{ gridTemplateColumns: gridCols }}
                >
                  <div className="flex items-center justify-end">
                    <div className="h-4 w-5 bg-th-surface-hover rounded animate-pulse" />
                  </div>
                  <div className="flex items-center gap-3 min-w-0">
                    {showCover && (
                      <div className="w-10 h-10 shrink-0 rounded bg-th-surface-hover animate-pulse" />
                    )}
                    <div className="flex flex-col gap-1.5 min-w-0 flex-1">
                      <div className="h-4 w-3/5 bg-th-surface-hover rounded animate-pulse" />
                      <div className="h-3 w-2/5 bg-th-surface-hover/60 rounded animate-pulse" />
                    </div>
                  </div>
                  {showArtist && (
                    <div className="flex items-center">
                      <div className="h-3.5 w-3/5 bg-th-surface-hover/60 rounded animate-pulse" />
                    </div>
                  )}
                  {showAlbum && (
                    <div className="flex items-center">
                      <div className="h-3.5 w-3/5 bg-th-surface-hover/60 rounded animate-pulse" />
                    </div>
                  )}
                  {showDateAdded && (
                    <div className="flex items-center">
                      <div className="h-3.5 w-2/5 bg-th-surface-hover/60 rounded animate-pulse" />
                    </div>
                  )}
                  <div className="flex items-center justify-end">
                    <div className="h-3.5 w-8 bg-th-surface-hover/60 rounded animate-pulse" />
                  </div>
                  <div />
                </div>
              ))}
            </div>
          ) : (
            <div className="h-8" />
          )}
        </div>
      )}
    </div>
  );
}
