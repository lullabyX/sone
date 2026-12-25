import {
  Play,
  ChevronRight,
  ListEnd,
  ListPlus,
  ListMusic,
  Heart,
  Loader2,
  UserPlus,
  UserCheck,
  Trash2,
  FolderInput,
  Link,
} from "lucide-react";
import {
  useState,
  useRef,
  useEffect,
  useCallback,
  startTransition,
} from "react";
import { useAtomValue, useSetAtom } from "jotai";
import { useTranslation } from "react-i18next";
import { useToast } from "../contexts/ToastContext";
import { type MediaItemType, type Track } from "../types";
import { fetchMediaTracks } from "../api/tidal";
import { usePlaybackActions } from "../hooks/usePlaybackActions";
import { useMediaPlay } from "../hooks/useMediaPlay";
import { useFavorites } from "../hooks/useFavorites";
import { usePlaylists } from "../hooks/usePlaylists";
import { useContextMenu } from "../hooks/useContextMenu";
import { useEscapeDismiss } from "../hooks/useEscapeDismiss";
import { DISMISS_PRIORITY } from "../lib/dismissStack";
import { userPlaylistsAtom } from "../atoms/playlists";
import { currentViewAtom } from "../atoms/navigation";
import { getShareUrl } from "../utils/itemHelpers";
import { replaceView } from "../lib/scrollMemory";
import { radioTitle } from "../lib/radioLabel";
import { refForMedia } from "../lib/saveForLater";
import {
  blockedMessage,
  contentBlockReason,
  isContentBlocked,
} from "../lib/contentFilter";
import { useContentPrefs } from "../hooks/useContentPrefs";
import AddToPlaylistMenu from "./AddToPlaylistMenu";
import MoveToFolderMenu from "./MoveToFolderMenu";
import MenuPortal from "./MenuPortal";
import SaveForLaterMenuItem from "./SaveForLaterMenuItem";

interface MediaContextMenuProps {
  item: MediaItemType;
  cursorPosition: { x: number; y: number };
  sourceFolderId?: string;
  onClose: () => void;
}

export default function MediaContextMenu({
  item,
  cursorPosition,
  sourceFolderId,
  onClose,
}: MediaContextMenuProps) {
  const { t } = useTranslation(["menus", "common"]);
  const { addToQueue, playNextInQueue } = usePlaybackActions();
  const {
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
  const { showToast } = useToast();
  const contentPrefs = useContentPrefs();
  const { deletePlaylist } = usePlaylists();
  const currentView = useAtomValue(currentViewAtom);
  const setCurrentView = useSetAtom(currentViewAtom);
  const userPlaylists = useAtomValue(userPlaylistsAtom);

  const [loadingAction, setLoadingAction] = useState<string | null>(null);

  // "Add to playlist" sub-menu state
  const [showPlaylistSubmenu, setShowPlaylistSubmenu] = useState(false);
  const [playlistTrackIds, setPlaylistTrackIds] = useState<number[] | null>(
    null,
  );
  const [fetchingForPlaylist, setFetchingForPlaylist] = useState(false);
  const playlistBtnRef = useRef<HTMLButtonElement | null>(null);

  // Delete playlist confirmation state
  const [showDeleteConfirm, setShowDeleteConfirm] = useState(false);
  useEscapeDismiss(
    showDeleteConfirm,
    () => setShowDeleteConfirm(false),
    DISMISS_PRIORITY.modal,
  );

  // "Move to folder" sub-menu state
  const [showMoveToFolder, setShowMoveToFolder] = useState(false);
  const moveFolderBtnRef = useRef<HTMLButtonElement | null>(null);

  // Library favorite state
  const [isFav, setIsFav] = useState<boolean | null>(null);
  const [checkingFav, setCheckingFav] = useState(false);

  // Ownership check: is this a user-created playlist?
  const isUserPlaylist =
    item.type === "playlist" && userPlaylists.some((p) => p.uuid === item.uuid);

  // Derive favorite status from atoms (no API call needed)
  useEffect(() => {
    if (item.type === "album") {
      setIsFav(favoriteAlbumIds.has(item.id));
    } else if (item.type === "playlist") {
      setIsFav(favoritePlaylistUuids.has(item.uuid));
    } else if (item.type === "artist") {
      setIsFav(followedArtistIds.has(item.id));
    } else if (item.type === "mix") {
      setIsFav(favoriteMixIds.has(item.mixId));
    } else {
      setIsFav(null);
    }
    setCheckingFav(false);
  }, [
    item,
    favoriteAlbumIds,
    favoritePlaylistUuids,
    followedArtistIds,
    favoriteMixIds,
  ]);

  const { menuRef, style } = useContextMenu({
    cursorPosition,
    suppressClose: showPlaylistSubmenu || showDeleteConfirm || showMoveToFolder,
    onClose,
  });

  /** Short display label for the media item */
  const rawLabel =
    item.type === "artist"
      ? item.name
      : item.type === "mix" && item.radioOf
        ? radioTitle(item.radioOf)
        : item.title;
  const itemLabel =
    rawLabel.length > 30 ? rawLabel.slice(0, 28) + "…" : rawLabel;

  // Lightweight source tag for manual queue items
  const manualSource = (() => {
    if (item.type === "album")
      return {
        type: "album" as const,
        id: item.id,
        name: item.title,
        image: item.cover,
      };
    if (item.type === "playlist")
      return {
        type: "playlist" as const,
        id: item.uuid,
        name: item.title,
        image: item.image,
      };
    if (item.type === "mix")
      return {
        type: "mix" as const,
        id: item.mixId,
        name: item.title,
        image: item.image,
        subtitle: item.subtitle,
        radioOf: item.radioOf,
      };
    return undefined;
  })();

  // Helper: fetch tracks and perform an action
  const withTracks = useCallback(
    async (
      actionName: "playNext" | "addToQueue",
      action: (tracks: Track[]) => void,
    ) => {
      setLoadingAction(actionName);
      try {
        const all = await fetchMediaTracks(item);
        const tracks = all.filter((t) => !isContentBlocked(t, contentPrefs));
        if (tracks.length > 0) {
          action(tracks);
          showToast(
            actionName === "playNext"
              ? t("willPlayNext", { title: itemLabel })
              : t("common:addedToQueue", { title: itemLabel }),
          );
        } else if (all.length > 0) {
          const reason = contentBlockReason(all[0], contentPrefs);
          if (reason) showToast(blockedMessage(reason), "info");
        }
      } catch (err) {
        console.error(`Failed to ${actionName}:`, err);
        showToast(
          actionName === "playNext"
            ? t("media.playNextFailed")
            : t("media.addToQueueFailed"),
          "error",
        );
      }
      onClose();
    },
    [item, itemLabel, fetchMediaTracks, onClose, showToast, contentPrefs, t],
  );

  const playMedia = useMediaPlay();

  const handlePlayNow = useCallback(async () => {
    onClose();
    if (await playMedia(item))
      showToast(t("media.nowPlaying", { title: itemLabel }));
  }, [playMedia, item, itemLabel, showToast, onClose, t]);

  const handlePlayNext = useCallback(() => {
    withTracks("playNext", (tracks) => {
      // Insert tracks at the front of the queue in reverse order
      // so the first track of the album/playlist appears first
      for (let i = tracks.length - 1; i >= 0; i--) {
        playNextInQueue(tracks[i], manualSource);
      }
    });
  }, [withTracks, playNextInQueue, manualSource]);

  const handleAddToQueue = useCallback(() => {
    withTracks("addToQueue", (tracks) => {
      tracks.forEach((t) => addToQueue(t, manualSource));
    });
  }, [withTracks, addToQueue, manualSource]);

  const handleAddToPlaylist = useCallback(async () => {
    if (playlistTrackIds) {
      // Already fetched
      setShowPlaylistSubmenu(true);
      return;
    }
    setFetchingForPlaylist(true);
    try {
      const tracks = await fetchMediaTracks(item);
      const ids = tracks.map((t) => t.id);
      setPlaylistTrackIds(ids);
      setShowPlaylistSubmenu(true);
    } catch (err) {
      console.error("Failed to fetch tracks for playlist:", err);
    }
    setFetchingForPlaylist(false);
  }, [item, fetchMediaTracks, playlistTrackIds]);

  const handleToggleFavorite = useCallback(async () => {
    setLoadingAction("favorite");
    try {
      if (item.type === "album") {
        if (isFav) {
          await removeFavoriteAlbum(item.id);
          showToast(t("media.removedFromLibrary", { title: itemLabel }));
        } else {
          await addFavoriteAlbum(item.id);
          showToast(t("media.addedToLibrary", { title: itemLabel }));
        }
      } else if (item.type === "playlist") {
        if (isFav) {
          await removeFavoritePlaylist(item.uuid);
          showToast(t("media.removedFromLibrary", { title: itemLabel }));
        } else {
          await addFavoritePlaylist(item.uuid);
          showToast(t("media.addedToLibrary", { title: itemLabel }));
        }
      } else if (item.type === "artist") {
        if (isFav) {
          await unfollowArtist(item.id);
          showToast(t("media.unfollowed", { artist: itemLabel }));
        } else {
          await followArtist(item.id);
          showToast(t("media.followed", { artist: itemLabel }));
        }
      } else if (item.type === "mix") {
        if (isFav) {
          await removeFavoriteMix(item.mixId);
          showToast(t("media.removedFromLibrary", { title: itemLabel }));
        } else {
          await addFavoriteMix(item.mixId, {
            id: item.mixId,
            title: item.title,
            subTitle: item.subtitle || "",
            images: item.image
              ? { SMALL: { url: item.image }, MEDIUM: { url: item.image } }
              : undefined,
          });
          showToast(t("media.addedToLibrary", { title: itemLabel }));
        }
      }
    } catch (err) {
      console.error("Failed to toggle favorite:", err);
      showToast(t("media.libraryFailed"), "error");
    }
    setLoadingAction(null);
    onClose();
  }, [
    item,
    isFav,
    itemLabel,
    addFavoriteAlbum,
    removeFavoriteAlbum,
    addFavoritePlaylist,
    removeFavoritePlaylist,
    followArtist,
    unfollowArtist,
    addFavoriteMix,
    removeFavoriteMix,
    onClose,
    showToast,
    t,
  ]);

  const saveRef = refForMedia(item);

  const menuItemClass =
    "w-full flex items-center gap-3 px-4 py-2.5 hover:bg-th-hl-faint transition-colors text-left text-[14px] text-th-text-secondary hover:text-th-text-primary";

  const isLoading = (action: string) => loadingAction === action;

  const handleDeletePlaylist = useCallback(async () => {
    if (item.type !== "playlist") return;
    setLoadingAction("delete");
    try {
      await deletePlaylist(item.uuid);
      showToast(t("media.deleted", { title: itemLabel }));
      if (
        currentView.type === "playlist" &&
        currentView.playlistId === item.uuid
      ) {
        // Replace current history entry so back button doesn't return to deleted playlist
        const homeView = replaceView({ type: "home" });
        startTransition(() => setCurrentView(homeView));
      }
    } catch (err) {
      console.error("Failed to delete playlist:", err);
      showToast(t("media.deleteFailed"), "error");
    }
    setLoadingAction(null);
    onClose();
  }, [
    item,
    deletePlaylist,
    itemLabel,
    currentView,
    setCurrentView,
    onClose,
    showToast,
    t,
  ]);

  const handleShare = useCallback(async () => {
    try {
      await navigator.clipboard.writeText(getShareUrl(item));
      showToast(t("common:shareLinkCopied"));
    } catch {
      showToast(t("common:shareLinkFailed"), "error");
    }
    onClose();
  }, [item, showToast, onClose, t]);

  // Whether "Add to library" / "Follow" is supported for this item type
  const canFavorite =
    item.type === "album" ||
    item.type === "playlist" ||
    item.type === "artist" ||
    item.type === "mix";

  return (
    <MenuPortal>
      <div
        ref={menuRef}
        className="z-[9999] w-[264px] bg-th-surface rounded-xl border border-th-border-popover shadow-2xl shadow-black/60 overflow-hidden flex flex-col py-1"
        style={style}
        onClick={(e) => e.stopPropagation()}
        onContextMenu={(e) => e.stopPropagation()}
      >
        {/* Play now */}
        <button
          className={menuItemClass}
          onClick={handlePlayNow}
          disabled={!!loadingAction}
        >
          {isLoading("play") ? (
            <Loader2
              size={18}
              className="shrink-0 text-th-text-muted animate-spin"
            />
          ) : (
            <Play size={18} className="shrink-0 text-th-text-muted" />
          )}
          <span>{t("media.playNow")}</span>
        </button>

        {/* Play next */}
        <button
          className={menuItemClass}
          onClick={handlePlayNext}
          disabled={!!loadingAction}
        >
          {isLoading("playNext") ? (
            <Loader2
              size={18}
              className="shrink-0 text-th-text-muted animate-spin"
            />
          ) : (
            <ListEnd size={18} className="shrink-0 text-th-text-muted" />
          )}
          <span>{t("common:playNext")}</span>
        </button>

        {/* Add to queue */}
        <button
          className={menuItemClass}
          onClick={handleAddToQueue}
          disabled={!!loadingAction}
        >
          {isLoading("addToQueue") ? (
            <Loader2
              size={18}
              className="shrink-0 text-th-text-muted animate-spin"
            />
          ) : (
            <ListPlus size={18} className="shrink-0 text-th-text-muted" />
          )}
          <span>{t("addToPlayQueue")}</span>
        </button>

        {/* Divider */}
        <div className="my-1 border-t border-th-inset" />

        {/* Add to playlist */}
        <button
          ref={playlistBtnRef}
          className={`${menuItemClass} ${showPlaylistSubmenu ? "bg-th-hl-faint" : ""}`}
          onClick={handleAddToPlaylist}
          disabled={fetchingForPlaylist}
        >
          {fetchingForPlaylist ? (
            <Loader2
              size={18}
              className="shrink-0 text-th-text-muted animate-spin"
            />
          ) : (
            <ListMusic size={18} className="shrink-0 text-th-text-muted" />
          )}
          <span>{t("common:addToPlaylist")}</span>
          <ChevronRight
            size={16}
            className="ml-auto shrink-0 text-th-text-muted"
          />
        </button>

        {/* Move to folder */}
        {item.type === "playlist" && (
          <button
            ref={moveFolderBtnRef}
            className={`${menuItemClass} ${showMoveToFolder ? "bg-th-hl-faint" : ""}`}
            onClick={() => setShowMoveToFolder(true)}
          >
            <FolderInput size={18} className="shrink-0 text-th-text-muted" />
            <span>{t("common:moveToFolder")}</span>
            <ChevronRight
              size={16}
              className="ml-auto shrink-0 text-th-text-muted"
            />
          </button>
        )}

        {/* Add to / Remove from library / Follow artist */}
        {canFavorite && (
          <>
            <div className="my-1 border-t border-th-inset" />
            <button
              className={menuItemClass}
              onClick={handleToggleFavorite}
              disabled={!!loadingAction || checkingFav}
            >
              {isLoading("favorite") || checkingFav ? (
                <Loader2
                  size={18}
                  className="shrink-0 text-th-text-muted animate-spin"
                />
              ) : item.type === "artist" ? (
                isFav ? (
                  <UserCheck size={18} className="shrink-0 text-th-accent" />
                ) : (
                  <UserPlus size={18} className="shrink-0 text-th-text-muted" />
                )
              ) : (
                <Heart
                  size={18}
                  className={`shrink-0 ${isFav ? "text-th-accent" : "text-th-text-muted"}`}
                  fill={isFav ? "currentColor" : "none"}
                />
              )}
              <span>
                {item.type === "artist"
                  ? isFav
                    ? t("media.unfollowArtist")
                    : t("media.followArtist")
                  : isFav
                    ? t("media.removeFromLibrary")
                    : t("media.addToLibrary")}
              </span>
            </button>
          </>
        )}

        {saveRef && (
          <SaveForLaterMenuItem
            target={saveRef}
            label={itemLabel}
            className={menuItemClass}
            onDone={onClose}
          />
        )}

        {/* Share */}
        <div className="my-1 border-t border-th-inset" />
        <button className={menuItemClass} onClick={handleShare}>
          <Link size={18} className="shrink-0 text-th-text-muted" />
          <span>{t("common:share")}</span>
        </button>

        {/* Delete playlist (only for user-created playlists) */}
        {isUserPlaylist && (
          <>
            <div className="my-1 border-t border-th-inset" />
            <button
              className="w-full flex items-center gap-3 px-4 py-2.5 hover:bg-th-hl-faint transition-colors text-left text-[14px] text-th-error hover:text-th-error"
              onClick={() => setShowDeleteConfirm(true)}
              disabled={!!loadingAction}
            >
              <Trash2 size={18} className="shrink-0" />
              <span>{t("common:deletePlaylist")}</span>
            </button>
          </>
        )}
      </div>

      {/* Delete confirmation modal */}
      {showDeleteConfirm && (
        <div
          className="fixed inset-0 z-[10000] bg-black/60 backdrop-blur-sm flex items-center justify-center"
          onClick={() => setShowDeleteConfirm(false)}
        >
          <div
            className="bg-th-elevated rounded-xl shadow-2xl border border-th-modal-edge max-w-[400px] w-[90%] p-6"
            onClick={(e) => e.stopPropagation()}
          >
            <h3 className="text-lg font-semibold text-th-text-primary mb-2">
              {t("media.deleteTitle")}
            </h3>
            <p className="text-sm text-th-text-secondary mb-6">
              {t("media.deleteMessage", { title: rawLabel })}
            </p>
            <div className="flex justify-end gap-3">
              <button
                className="px-4 py-2 rounded-lg text-sm font-medium text-th-text-secondary hover:text-th-text-primary hover:bg-th-hl-med transition-colors"
                onClick={() => setShowDeleteConfirm(false)}
              >
                {t("common:cancel")}
              </button>
              <button
                className="px-4 py-2 rounded-lg text-sm font-medium bg-th-error text-white hover:brightness-110 transition-all disabled:opacity-50"
                onClick={handleDeletePlaylist}
                disabled={!!loadingAction}
              >
                {isLoading("delete") ? t("deleting") : t("common:delete")}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Add to playlist submenu */}
      {showPlaylistSubmenu && playlistTrackIds && (
        <AddToPlaylistMenu
          trackIds={playlistTrackIds}
          anchorRef={playlistBtnRef}
          placement="side"
          onClose={() => {
            setShowPlaylistSubmenu(false);
            onClose();
          }}
        />
      )}

      {/* Move to folder submenu */}
      {showMoveToFolder && item.type === "playlist" && (
        <MoveToFolderMenu
          playlistUuid={item.uuid}
          playlistTitle={item.title}
          playlistImage={item.image}
          playlistCreatorName={item.creatorName}
          anchorRef={moveFolderBtnRef}
          placement="side"
          sourceFolderId={sourceFolderId}
          onClose={() => {
            setShowMoveToFolder(false);
            onClose();
          }}
        />
      )}
    </MenuPortal>
  );
}
