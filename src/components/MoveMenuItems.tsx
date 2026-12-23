import { ArrowDownToLine, ArrowUpToLine } from "lucide-react";
import type { Track } from "../types";
import type { PlaylistReorder } from "../hooks/usePlaylistReorder";

const itemClass =
  "w-full flex items-center gap-3 px-4 py-2.5 transition-colors text-left text-[14px] text-th-text-secondary";

/** "Move to top" / "Move to bottom" for the song menus. */
export default function MoveMenuItems({
  reorder,
  tracks,
  onClose,
}: {
  reorder: PlaylistReorder;
  tracks: () => Track[];
  onClose: () => void;
}) {
  const items = [
    {
      label: "Move to top",
      Icon: ArrowUpToLine,
      move: reorder.moveToTop,
    },
    {
      label: "Move to bottom",
      Icon: ArrowDownToLine,
      move: reorder.moveToBottom,
    },
  ];
  return items.map(({ label, Icon, move }) => (
    <button
      key={label}
      className={`${itemClass} ${reorder.enabled ? "hover:bg-th-hl-faint hover:text-th-text-primary" : "opacity-40 cursor-default"}`}
      disabled={!reorder.enabled}
      title={reorder.blockedReason ?? undefined}
      onClick={() => {
        onClose();
        void move(tracks());
      }}
    >
      <Icon size={18} className="shrink-0 text-th-text-muted" />
      <span>{label}</span>
    </button>
  ));
}
