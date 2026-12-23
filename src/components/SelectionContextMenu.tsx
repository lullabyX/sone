import {
  ChevronRight,
  Heart,
  ListEnd,
  ListMusic,
  ListPlus,
  Trash2,
} from "lucide-react";
import { useRef, useState } from "react";
import {
  useSelectionScopeOptions,
  useTrackSelection,
} from "../contexts/TrackSelectionContext";
import { useContextMenu } from "../hooks/useContextMenu";
import { useSelectionActions } from "../hooks/useSelectionActions";
import { formatNumber } from "../lib/localeFormat";
import AddToPlaylistMenu from "./AddToPlaylistMenu";
import MenuPortal from "./MenuPortal";

interface SelectionContextMenuProps {
  anchorRef: React.RefObject<HTMLButtonElement | null>;
  cursorPosition?: { x: number; y: number };
  onClose: () => void;
}

const menuItemClass =
  "w-full flex items-center gap-3 px-4 py-2.5 hover:bg-th-hl-faint transition-colors text-left text-[14px] text-th-text-secondary hover:text-th-text-primary";

/** The song menu for the whole selection of the enclosing scope. */
export default function SelectionContextMenu({
  anchorRef,
  cursorPosition,
  onClose,
}: SelectionContextMenuProps) {
  const { count } = useTrackSelection();
  const {
    playNext,
    addToQueue,
    love,
    unloveAll,
    remove,
    canRemove,
    playlistTrackIds,
  } = useSelectionActions(useSelectionScopeOptions());

  const [addIds, setAddIds] = useState<number[] | null>(null);
  const playlistBtnRef = useRef<HTMLButtonElement | null>(null);

  const { menuRef, style } = useContextMenu({
    cursorPosition,
    anchorRef,
    suppressClose: addIds !== null,
    onClose,
  });

  const run = (action: () => void) => () => {
    onClose();
    action();
  };

  return (
    <MenuPortal>
      <div
        ref={menuRef}
        className="z-[9999] w-[264px] bg-th-surface rounded-xl border border-th-border-popover shadow-2xl shadow-black/60 overflow-hidden flex flex-col py-1"
        style={style}
        onClick={(e) => e.stopPropagation()}
      >
        <div className="text-[12px] font-bold uppercase tracking-wider text-th-accent px-4 pt-2 pb-1">
          {`${formatNumber(count)} ${count === 1 ? "song" : "songs"}`}
        </div>

        <button className={menuItemClass} onClick={run(playNext)}>
          <ListEnd size={18} className="shrink-0 text-th-text-muted" />
          <span>Play next</span>
        </button>
        <button className={menuItemClass} onClick={run(addToQueue)}>
          <ListPlus size={18} className="shrink-0 text-th-text-muted" />
          <span>Add to play queue</span>
        </button>

        <div className="my-1 border-t border-th-inset" />

        <button
          ref={playlistBtnRef}
          className={`${menuItemClass} ${addIds ? "bg-th-hl-faint" : ""}`}
          onClick={() => setAddIds(playlistTrackIds())}
        >
          <ListMusic size={18} className="shrink-0 text-th-text-muted" />
          <span>Add to playlist</span>
          <ChevronRight
            size={16}
            className="ml-auto shrink-0 text-th-text-muted"
          />
        </button>
        <button className={menuItemClass} onClick={run(() => void love())}>
          <Heart
            size={18}
            className={`shrink-0 ${unloveAll ? "text-th-accent" : "text-th-text-muted"}`}
            fill={unloveAll ? "currentColor" : "none"}
          />
          <span>{unloveAll ? "Unlove all" : "Love all"}</span>
        </button>

        {canRemove && (
          <>
            <div className="my-1 border-t border-th-inset" />
            <button
              className="w-full flex items-center gap-3 px-4 py-2.5 hover:bg-th-hl-faint transition-colors text-left text-[14px] text-th-error hover:text-th-error"
              onClick={run(() => void remove())}
            >
              <Trash2 size={18} className="shrink-0" />
              <span>Remove from playlist</span>
            </button>
          </>
        )}
      </div>

      {addIds && (
        <AddToPlaylistMenu
          trackIds={addIds}
          anchorRef={playlistBtnRef}
          placement="side"
          onClose={() => {
            setAddIds(null);
            onClose();
          }}
        />
      )}
    </MenuPortal>
  );
}
