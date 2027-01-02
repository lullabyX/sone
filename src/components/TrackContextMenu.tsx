import {
  Ban,
  ChevronRight,
  ListEnd,
  ListPlus,
  Heart,
  Radio,
  Trash2,
  ListMusic,
  Link,
  ListChecks,
} from "lucide-react";
import { useState, useRef, useCallback } from "react";
import { useTranslation } from "react-i18next";
import { useAtom } from "jotai";
import { blockedAtom } from "../atoms/playback";
import { useToast } from "../contexts/ToastContext";
import { usePlaybackActions } from "../hooks/usePlaybackActions";
import { useFavorites } from "../hooks/useFavorites";
import { useNavigation } from "../hooks/useNavigation";
import { usePlaylists } from "../hooks/usePlaylists";
import { useContextMenu } from "../hooks/useContextMenu";
import { getTidalImageUrl, getTrackDisplayTitle, type Track } from "../types";
import { getTrackShareUrl, getVideoShareUrl } from "../utils/itemHelpers";
import { isTrackUnavailable } from "../lib/trackAvailability";
import { refForTrack } from "../lib/saveForLater";
import { isContentBlocked } from "../lib/contentFilter";
import { useContentPrefs } from "../hooks/useContentPrefs";
import AddToPlaylistMenu from "./AddToPlaylistMenu";
import MenuPortal from "./MenuPortal";
import SaveForLaterMenuItem from "./SaveForLaterMenuItem";
import { getTrack } from "../api/tidal";
import {
  useIsRowSelected,
  useSelectionScopeOptions,
  useTrackSelectionActions,
} from "../contexts/TrackSelectionContext";
import MoveMenuItems from "./MoveMenuItems";

interface TrackContextMenuProps {
  track: Track;
  index: number;
  anchorRef: React.RefObject<HTMLButtonElement | null>;
  /** When provided (right-click), the menu opens at the cursor position */
  cursorPosition?: { x: number; y: number };
  onClose: () => void;
  /** If set, shows "Remove from playlist" option */
  playlistId?: string;
  isUserPlaylist?: boolean;
  onTrackRemoved?: (index: number) => void;
  /** The row's selection key; offers "Select" inside a selection scope. */
  rowKey?: string;
}

export default function TrackContextMenu({
  track,
  index,
  anchorRef,
  cursorPosition,
  onClose,
  playlistId,
  isUserPlaylist,
  onTrackRemoved,
  rowKey,
}: TrackContextMenuProps) {
  const { t } = useTranslation(["menus", "common"]);
  const { addToQueue, playNextInQueue } = usePlaybackActions();
  const { favoriteTrackIds, addFavoriteTrack, removeFavoriteTrack } =
    useFavorites();
  const { navigateToMix } = useNavigation();
  const { removeTrackFromPlaylist } = usePlaylists();
  const { showToast } = useToast();

  const [showPlaylistSubmenu, setShowPlaylistSubmenu] = useState(false);
  const [radioLoading, setRadioLoading] = useState(false);

  // Fake anchor ref for AddToPlaylistMenu positioning — we'll use the menu itself
  const playlistBtnRef = useRef<HTMLButtonElement | null>(null);

  const isFav = favoriteTrackIds.has(track.id);
  const canRemoveFromPlaylist = !!playlistId && !!isUserPlaylist;
  const scope = useSelectionScopeOptions();
  const reorder =
    canRemoveFromPlaylist && scope.playlistId === playlistId
      ? scope.reorder
      : undefined;
  const contentPrefs = useContentPrefs();
  const unavailable =
    isTrackUnavailable(track) || isContentBlocked(track, contentPrefs);
  const selection = useTrackSelectionActions();
  const rowSelected = useIsRowSelected(rowKey ?? "");
  const canSelect =
    !!selection && rowKey !== undefined && (rowSelected || !unavailable);

  const { menuRef, style } = useContextMenu({
    cursorPosition,
    anchorRef,
    suppressClose: showPlaylistSubmenu,
    onClose,
  });

  const trackTitle = getTrackDisplayTitle(track) || (track as any).name || "";
  const trackLabel =
    trackTitle.length > 30 ? trackTitle.slice(0, 28) + "…" : trackTitle;

  const trackSource = track.album
    ? {
        type: "album" as const,
        id: track.album.id,
        name: track.album.title,
        image: track.album.cover,
      }
    : undefined;

  const handlePlayNext = useCallback(() => {
    playNextInQueue(track, trackSource);
    showToast(t("willPlayNext", { title: trackLabel }));
    onClose();
  }, [track, trackLabel, trackSource, playNextInQueue, showToast, onClose, t]);

  const handleAddToQueue = useCallback(() => {
    addToQueue(track, trackSource);
    showToast(t("common:addedToQueue", { title: trackLabel }));
    onClose();
  }, [track, trackLabel, trackSource, addToQueue, showToast, onClose, t]);

  const handleToggleFavorite = useCallback(async () => {
    try {
      if (isFav) {
        await removeFavoriteTrack(track.id);
        showToast(
          t("common:removedTitleFromLovedTracks", { title: trackLabel }),
        );
      } else {
        await addFavoriteTrack(track.id, track);
        showToast(t("common:addedTitleToLovedTracks", { title: trackLabel }));
      }
    } catch (err) {
      console.error("Failed to toggle favorite:", err);
      showToast(t("common:lovedTracksFailed"), "error");
    }
    onClose();
  }, [
    track,
    trackLabel,
    isFav,
    addFavoriteTrack,
    removeFavoriteTrack,
    showToast,
    onClose,
    t,
  ]);

  const handleGoToTrackRadio = useCallback(async () => {
    if (radioLoading) return; // guard against double-click during fetch
    let mixId = track.mixes?.TRACK_MIX;
    if (!mixId) {
      // Tracks loaded into playback often lack `mixes`; the track-detail
      // endpoint (/tracks/{id}) carries it.
      setRadioLoading(true);
      try {
        const detail = await getTrack(track.id);
        mixId = detail.mixes?.TRACK_MIX;
      } catch {
        /* fall through to the unavailable toast */
      } finally {
        setRadioLoading(false);
      }
    }
    if (!mixId) {
      showToast(t("track.radioUnavailable"), "info");
      onClose();
      return;
    }
    // The title and subtitle are saved with the queue, so they stay English.
    navigateToMix(mixId, {
      title: `${track.title} Radio`,
      image: track.album?.cover
        ? getTidalImageUrl(track.album.cover, 640)
        : undefined,
      subtitle: `Based on ${track.artist?.name ?? ""}`,
      mixType: "TRACK_MIX",
      radioOf: {
        kind: "track",
        name: track.title,
        artistName: track.artist?.name,
      },
      artistId: track.artist?.id,
      artistName: track.artist?.name,
      artistPicture: track.artist?.picture,
    });
    onClose();
  }, [radioLoading, track, navigateToMix, showToast, onClose, t]);

  const handleRemoveFromPlaylist = useCallback(async () => {
    if (!playlistId) return;
    // A pending move goes out before the removal, in the order made.
    await reorder?.flush();
    // Optimistic: a failed write makes the page reload its rows. An entry
    // without an id is never sent, so it stays.
    if (track.itemUuid) {
      if (rowKey) selection?.forget([rowKey]);
      onTrackRemoved?.(index);
    }
    try {
      await removeTrackFromPlaylist(playlistId, track);
      showToast(t("track.removedFromPlaylist", { title: trackLabel }));
    } catch (err) {
      console.error("Failed to remove track from playlist:", err);
      showToast(t("track.removeFailed"), "error");
    }
    onClose();
  }, [
    playlistId,
    index,
    track,
    trackLabel,
    removeTrackFromPlaylist,
    onTrackRemoved,
    rowKey,
    selection,
    reorder,
    showToast,
    onClose,
    t,
  ]);

  const handleShare = useCallback(async () => {
    try {
      const url =
        track.itemType === "video"
          ? getVideoShareUrl(track.id)
          : getTrackShareUrl(track.id);
      await navigator.clipboard.writeText(url);
      showToast(t("common:shareLinkCopied"));
    } catch {
      showToast(t("common:shareLinkFailed"), "error");
    }
    onClose();
  }, [track.id, track.itemType, showToast, onClose, t]);

  const [blocked, setBlocked] = useAtom(blockedAtom);
  const isVideo = track.itemType === "video";
  const artistId = track.artist?.id ?? track.artists?.[0]?.id;
  const toggleBlocked = (kind: "tracks" | "artists", id: number) => {
    setBlocked((prev) => ({
      ...prev,
      [kind]: prev[kind].includes(id)
        ? prev[kind].filter((other) => other !== id)
        : [...prev[kind], id],
    }));
    onClose();
  };

  const handleSelect = useCallback(() => {
    if (selection && rowKey !== undefined) selection.toggle(rowKey, track);
    onClose();
  }, [selection, rowKey, track, onClose]);

  const menuItemClass =
    "w-full flex items-center gap-3 px-4 py-2.5 hover:bg-th-hl-faint transition-colors text-left text-[14px] text-th-text-secondary hover:text-th-text-primary";

  return (
    <MenuPortal>
      <div
        ref={menuRef}
        className="z-[9999] w-[264px] bg-th-surface rounded-xl border border-th-border-popover shadow-2xl shadow-black/60 overflow-hidden flex flex-col py-1"
        style={style}
        onClick={(e) => e.stopPropagation()}
      >
        {/* Play next — disabled when track is unavailable */}
        <button
          className={`${menuItemClass} ${unavailable ? "opacity-40 cursor-default pointer-events-none" : ""}`}
          onClick={handlePlayNext}
          disabled={unavailable}
        >
          <ListEnd size={18} className="shrink-0 text-th-text-muted" />
          <span>{t("common:playNext")}</span>
        </button>

        {/* Add to queue — disabled when track is unavailable */}
        <button
          className={`${menuItemClass} ${unavailable ? "opacity-40 cursor-default pointer-events-none" : ""}`}
          onClick={handleAddToQueue}
          disabled={unavailable}
        >
          <ListPlus size={18} className="shrink-0 text-th-text-muted" />
          <span>{t("addToPlayQueue")}</span>
        </button>

        {canSelect && (
          <>
            <div className="my-1 border-t border-th-inset" />
            <button className={menuItemClass} onClick={handleSelect}>
              <ListChecks size={18} className="shrink-0 text-th-text-muted" />
              <span>
                {rowSelected ? t("track.deselect") : t("common:select")}
              </span>
              <span className="ml-auto text-th-text-faint text-[12px]">
                {t("track.selectClick")}
              </span>
            </button>
          </>
        )}

        {/* Divider */}
        <div className="my-1 border-t border-th-inset" />

        {/* Add to playlist */}
        <button
          ref={playlistBtnRef}
          className={`${menuItemClass} ${showPlaylistSubmenu ? "bg-th-hl-faint" : ""}`}
          onClick={() => setShowPlaylistSubmenu(true)}
        >
          <ListMusic size={18} className="shrink-0 text-th-text-muted" />
          <span>{t("common:addToPlaylist")}</span>
          <ChevronRight
            size={16}
            className="ml-auto shrink-0 text-th-text-muted"
          />
        </button>

        {/* Add to / Remove from Loved Tracks */}
        <button className={menuItemClass} onClick={handleToggleFavorite}>
          <Heart
            size={18}
            className={`shrink-0 ${isFav ? "text-th-accent" : "text-th-text-muted"}`}
            fill={isFav ? "currentColor" : "none"}
          />
          <span>
            {isFav
              ? t("common:removeFromLovedTracks")
              : t("common:addToLovedTracks")}
          </span>
        </button>

        <SaveForLaterMenuItem
          target={refForTrack(track)}
          label={trackLabel}
          className={menuItemClass}
          onDone={onClose}
        />

        {/* Go to track radio (not for videos; hidden if mixes is populated but TRACK_MIX is absent) */}
        {track.itemType !== "video" &&
          (!track.mixes || !!track.mixes?.TRACK_MIX) && (
            <>
              <div className="my-1 border-t border-th-inset" />
              <button
                className={`${menuItemClass} ${radioLoading ? "opacity-60 pointer-events-none" : ""}`}
                onClick={handleGoToTrackRadio}
                disabled={radioLoading}
              >
                <Radio size={18} className="shrink-0 text-th-text-muted" />
                <span>
                  {radioLoading
                    ? t("track.loadingRadio")
                    : t("track.goToRadio")}
                </span>
              </button>
            </>
          )}

        {/* Share */}
        <div className="my-1 border-t border-th-inset" />
        <button className={menuItemClass} onClick={handleShare}>
          <Link size={18} className="shrink-0 text-th-text-muted" />
          <span>{t("common:share")}</span>
        </button>

        {/* Block: skipped and dimmed like content turned off in Settings */}
        {(!isVideo || artistId !== undefined) && (
          <div className="my-1 border-t border-th-inset" />
        )}
        {!isVideo && (
          <button
            className={menuItemClass}
            onClick={() => toggleBlocked("tracks", track.id)}
          >
            <Ban size={18} className="shrink-0 text-th-text-muted" />
            <span>
              {blocked.tracks.includes(track.id)
                ? t("track.unblock")
                : t("track.block")}
            </span>
          </button>
        )}
        {artistId !== undefined && (
          <button
            className={menuItemClass}
            onClick={() => toggleBlocked("artists", artistId)}
          >
            <Ban size={18} className="shrink-0 text-th-text-muted" />
            <span>
              {blocked.artists.includes(artistId)
                ? t("track.unblockArtist")
                : t("track.blockArtist")}
            </span>
          </button>
        )}

        {/* Remove from playlist (only for user's own playlist) */}
        {canRemoveFromPlaylist && (
          <>
            <div className="my-1 border-t border-th-inset" />
            {reorder && (
              <MoveMenuItems
                reorder={reorder}
                tracks={() => [track]}
                onClose={onClose}
              />
            )}
            <button
              className="w-full flex items-center gap-3 px-4 py-2.5 hover:bg-th-hl-faint transition-colors text-left text-[14px] text-th-error hover:text-th-error"
              onClick={handleRemoveFromPlaylist}
            >
              <Trash2 size={18} className="shrink-0" />
              <span>{t("removeFromPlaylist")}</span>
            </button>
          </>
        )}
      </div>

      {/* Add to playlist submenu */}
      {showPlaylistSubmenu && (
        <AddToPlaylistMenu
          trackIds={[track.id]}
          anchorRef={playlistBtnRef}
          placement="side"
          onClose={() => {
            setShowPlaylistSubmenu(false);
            onClose();
          }}
        />
      )}
    </MenuPortal>
  );
}
