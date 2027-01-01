import { Disc, FolderOpen, ListChecks, ListEnd, ListPlus } from "lucide-react";
import type { RefObject } from "react";
import { useTranslation } from "react-i18next";
import { showLocalSong } from "../../api/local";
import { useToast } from "../../contexts/ToastContext";
import {
  useIsRowSelected,
  useTrackSelectionActions,
} from "../../contexts/TrackSelectionContext";
import { useContentPrefs } from "../../hooks/useContentPrefs";
import { useContextMenu } from "../../hooks/useContextMenu";
import { useNavigation } from "../../hooks/useNavigation";
import { usePlaybackActions } from "../../hooks/usePlaybackActions";
import { trackSource } from "../../hooks/useSelectionActions";
import { isContentBlocked } from "../../lib/contentFilter";
import { isTrackUnavailable } from "../../lib/trackAvailability";
import { getTrackDisplayTitle, type Track } from "../../types";
import MenuPortal from "../MenuPortal";

interface LocalSongMenuProps {
  track: Track;
  anchorRef: RefObject<HTMLButtonElement | null>;
  cursorPosition?: { x: number; y: number };
  onClose: () => void;
  rowKey?: string;
}

const itemClass =
  "w-full flex items-center gap-3 px-4 py-2.5 hover:bg-th-hl-faint transition-colors text-left text-[14px] text-th-text-secondary hover:text-th-text-primary disabled:opacity-40 disabled:pointer-events-none";
const iconClass = "shrink-0 text-th-text-muted";

/** What TrackContextMenu shows for a local song: nothing that goes online. */
export default function LocalSongMenu({
  track,
  anchorRef,
  cursorPosition,
  onClose,
  rowKey,
}: LocalSongMenuProps) {
  const { t } = useTranslation(["menus", "common"]);
  const { addToQueue, playNextInQueue } = usePlaybackActions();
  const { navigateToLocalAlbum } = useNavigation();
  const { showToast } = useToast();
  const contentPrefs = useContentPrefs();
  const selection = useTrackSelectionActions();
  const rowSelected = useIsRowSelected(rowKey ?? "");
  const { menuRef, style } = useContextMenu({
    cursorPosition,
    anchorRef,
    onClose,
  });

  const unavailable =
    isTrackUnavailable(track) || isContentBlocked(track, contentPrefs);
  const albumId = track.album?.id;
  const title = getTrackDisplayTitle(track);
  const label = title.length > 30 ? `${title.slice(0, 28)}…` : title;

  const run = (action: () => void) => () => {
    action();
    onClose();
  };

  const showFile = async () => {
    try {
      await showLocalSong(track.id);
    } catch {
      showToast(t("track.showInFileManagerFailed"), "error");
    }
  };

  return (
    <MenuPortal>
      <div
        ref={menuRef}
        className="z-[9999] w-[264px] bg-th-surface rounded-xl border border-th-border-popover shadow-2xl shadow-black/60 overflow-hidden flex flex-col py-1"
        style={style}
        onClick={(e) => e.stopPropagation()}
      >
        <button
          className={itemClass}
          disabled={unavailable}
          onClick={run(() => {
            playNextInQueue(track, trackSource(track));
            showToast(t("willPlayNext", { title: label }));
          })}
        >
          <ListEnd size={18} className={iconClass} />
          <span>{t("common:playNext")}</span>
        </button>
        <button
          className={itemClass}
          disabled={unavailable}
          onClick={run(() => {
            addToQueue(track, trackSource(track));
            showToast(t("common:addedToQueue", { title: label }));
          })}
        >
          <ListPlus size={18} className={iconClass} />
          <span>{t("addToPlayQueue")}</span>
        </button>

        <div className="my-1 border-t border-th-inset" />

        {!!albumId && (
          <button
            className={itemClass}
            onClick={run(() => navigateToLocalAlbum(albumId))}
          >
            <Disc size={18} className={iconClass} />
            <span>{t("track.goToAlbum")}</span>
          </button>
        )}
        {selection && rowKey !== undefined && (rowSelected || !unavailable) && (
          <button
            className={itemClass}
            onClick={run(() => selection.toggle(rowKey, track))}
          >
            <ListChecks size={18} className={iconClass} />
            <span>
              {rowSelected ? t("track.deselect") : t("common:select")}
            </span>
            <span className="ml-auto text-th-text-faint text-[12px]">
              {t("track.selectClick")}
            </span>
          </button>
        )}
        <button className={itemClass} onClick={run(() => void showFile())}>
          <FolderOpen size={18} className={iconClass} />
          <span>{t("track.showInFileManager")}</span>
        </button>
      </div>
    </MenuPortal>
  );
}
