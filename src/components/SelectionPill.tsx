import {
  ArrowDownToLine,
  ArrowUpDown,
  ArrowUpToLine,
  Check,
  Heart,
  ListEnd,
  ListMusic,
  ListPlus,
  MoreHorizontal,
  Trash2,
  X,
} from "lucide-react";
import {
  Fragment,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { useAtomValue, useStore } from "jotai";
import { rowDragActiveAtom, selectionPillsAtom } from "../atoms/ui";
import { usePageOverlaySlot } from "../contexts/PageScrollContext";
import {
  useSelectionScopeOptions,
  useTrackSelection,
  useTrackSelectionActions,
} from "../contexts/TrackSelectionContext";
import { useContextMenu } from "../hooks/useContextMenu";
import { useSelectionActions } from "../hooks/useSelectionActions";
import AddToPlaylistMenu from "./AddToPlaylistMenu";
import MenuPortal from "./MenuPortal";

export type PillMode = "full" | "icons" | "compact";

/** `withLabels` is the width the bar needs to show every label. */
export function pillMode(available: number, withLabels: number): PillMode {
  if (available < 480) return "compact";
  return Math.ceil(withLabels) <= available ? "full" : "icons";
}

/** The scope's floating action bar, in the page's overlay slot (a sticky
 *  last child of the real scroller), so it rides the viewport's bottom edge
 *  and never covers the player. Renders nothing without that slot. */
export default function SelectionPill() {
  const actions = useTrackSelectionActions();
  const slot = usePageOverlaySlot();
  const count = useAtomValue(actions!.selectionAtom).order.length;
  const dragging = useAtomValue(rowDragActiveAtom);
  if (!slot || count === 0 || dragging) return null;
  return createPortal(<Pill />, slot);
}

const bar = "flex items-center gap-0.5 h-11 pl-4 pr-1.5 rounded-full border";
const btnBase =
  "flex items-center justify-center gap-2 h-8 rounded-full shrink-0 text-[13px] font-medium transition-colors";
const btn = `${btnBase} hover:bg-th-hl-faint`;
const plain = "text-th-text-secondary hover:text-th-text-primary";
const danger = "text-th-error";
const summary = "mr-2 text-[13px] font-semibold whitespace-nowrap";

function Pill() {
  const { t } = useTranslation(["menus", "common"]);
  const store = useStore();
  const selection = useTrackSelection();
  const options = useSelectionScopeOptions();
  const {
    playNext,
    addToQueue,
    love,
    unloveAll,
    remove,
    canRemove,
    playlistTrackIds,
    hasLocal,
  } = useSelectionActions(options);
  const { reorder } = options;
  useAtomValue(selection.listsAtom);
  const hidden = selection.hiddenCount();
  const filtered = selection.isFiltered();

  const stripRef = useRef<HTMLDivElement>(null);
  const labelledRef = useRef<HTMLDivElement>(null);
  const [mode, setMode] = useState<PillMode>("full");
  const measure = useCallback(() => {
    if (!stripRef.current || !labelledRef.current) return;
    const zoom = parseFloat(document.documentElement.style.zoom || "1");
    const widthOf = (el: HTMLElement) =>
      el.getBoundingClientRect().width / zoom;
    setMode(pillMode(widthOf(stripRef.current), widthOf(labelledRef.current)));
  }, []);
  // After every render, so new texts never show in a bar too narrow for them.
  useLayoutEffect(measure);
  useLayoutEffect(() => {
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(measure);
    ro.observe(stripRef.current!);
    ro.observe(labelledRef.current!);
    return () => ro.disconnect();
  }, [measure]);

  useEffect(() => {
    store.set(selectionPillsAtom, store.get(selectionPillsAtom) + 1);
    return () => {
      store.set(selectionPillsAtom, store.get(selectionPillsAtom) - 1);
    };
  }, [store]);

  const playlistBtnRef = useRef<HTMLButtonElement>(null);
  const moreBtnRef = useRef<HTMLButtonElement>(null);
  const moveBtnRef = useRef<HTMLButtonElement>(null);
  const [addIds, setAddIds] = useState<number[] | null>(null);
  const [moreOpen, setMoreOpen] = useState(false);
  const closeMore = useCallback(() => setMoreOpen(false), []);
  const [moveOpen, setMoveOpen] = useState(false);
  const closeMove = useCallback(() => setMoveOpen(false), []);

  const labels = mode === "full";
  const divider = (
    <div aria-hidden className="w-px h-5 mx-1 bg-th-border-subtle shrink-0" />
  );
  const compact = mode === "compact";
  const buttons: PillAction[] = [
    {
      id: "playNext",
      label: t("selection.playNext"),
      icon: <ListEnd size={16} />,
      onClick: playNext,
      inCompact: true,
    },
    {
      id: "addToQueue",
      label: t("selection.addToQueue"),
      icon: <ListPlus size={16} />,
      onClick: addToQueue,
      inCompact: hasLocal,
    },
  ];
  if (!hasLocal)
    buttons.push(
      {
        id: "addToPlaylist",
        label: t("common:addToPlaylist"),
        icon: <ListMusic size={16} />,
        onClick: () => setAddIds((ids) => (ids ? null : playlistTrackIds())),
        buttonRef: playlistBtnRef,
        inCompact: true,
      },
      {
        id: "love",
        label: unloveAll ? t("selection.unlove") : t("selection.love"),
        icon: (
          <Heart
            size={16}
            className={unloveAll ? "text-th-accent" : undefined}
            fill={unloveAll ? "currentColor" : "none"}
          />
        ),
        onClick: () => void love(),
        inCompact: true,
      },
    );
  if (reorder)
    buttons.push({
      id: "move",
      label: t("reorder.move"),
      icon: <ArrowUpDown size={16} />,
      onClick: () => setMoveOpen((o) => !o),
      buttonRef: moveBtnRef,
      disabled: !reorder.enabled,
      title: reorder.blockedReason ?? undefined,
      divided: true,
    });
  if (canRemove)
    buttons.push({
      id: "remove",
      label: t("common:remove"),
      icon: <Trash2 size={16} />,
      onClick: () => void remove(),
      tone: danger,
      divided: !reorder,
    });
  const selectedText = t("selection.selected", { count: selection.count });
  const hint =
    hidden === 0
      ? null
      : filtered
        ? t("selection.hiddenByFilter", { count: hidden })
        : t("selection.notShown", { count: hidden });
  const canMove = !compact && !!reorder?.enabled;
  if (moveOpen && !canMove) setMoveOpen(false);
  const moveItems: MenuEntry[] = reorder
    ? [
        {
          label: t("reorder.moveToTop"),
          icon: <ArrowUpToLine size={16} />,
          run: () => void reorder.moveToTop(selection.selectedTracks()),
          disabled: !reorder.enabled,
          title: reorder.blockedReason ?? undefined,
        },
        {
          label: t("reorder.moveToBottom"),
          icon: <ArrowDownToLine size={16} />,
          run: () => void reorder.moveToBottom(selection.selectedTracks()),
          disabled: !reorder.enabled,
          title: reorder.blockedReason ?? undefined,
        },
        { hint: t("reorder.nudgeHint") },
      ]
    : [];

  return (
    <div
      ref={stripRef}
      className="relative flex justify-center px-4 pb-4 pointer-events-none"
    >
      {/* Never seen: the bar with its labels, whatever mode is showing, to
          measure whether they fit. Keep its parts as wide as the real ones. */}
      <div aria-hidden className="absolute w-0 h-0 overflow-hidden invisible">
        <div ref={labelledRef} className="w-max px-4">
          <div className={bar}>
            <span className={summary}>
              {selectedText}
              {hint && <span className="font-normal">{` · ${hint}`}</span>}
            </span>
            {buttons.map(({ id, label, divided }) => (
              <Fragment key={id}>
                {divided && divider}
                <LabelWidth label={label} />
              </Fragment>
            ))}
            {divider}
            <span className={`${btn} w-8`} />
          </div>
        </div>
      </div>

      <div
        data-selection-pill
        role="toolbar"
        aria-label={t("selection.label")}
        className={`${bar} pointer-events-auto max-w-full bg-th-elevated border-th-border-popover`}
      >
        {compact ? (
          <span
            className="flex items-center gap-1.5 mr-1 text-[13px] font-semibold text-th-text-primary tabular-nums shrink-0"
            title={selectedText}
          >
            <span className="flex items-center justify-center w-4 h-4 rounded-[4px] bg-th-accent text-black">
              <Check size={11} strokeWidth={3} />
            </span>
            {selection.count}
          </span>
        ) : (
          <span className={`${summary} text-th-text-primary truncate min-w-0`}>
            {selectedText}
            {hint && (
              <span className="font-normal text-th-text-muted">
                {` · ${hint}`}
              </span>
            )}
          </span>
        )}

        {buttons
          .filter(({ inCompact }) => inCompact || !compact)
          .map(({ id, divided, inCompact: _, ...button }) => (
            <Fragment key={id}>
              {divided && divider}
              <PillButton {...button} labels={labels} />
            </Fragment>
          ))}
        {compact && !hasLocal && (
          <PillButton
            label={t("selection.moreActions")}
            icon={<MoreHorizontal size={16} />}
            labels={false}
            buttonRef={moreBtnRef}
            onClick={() => setMoreOpen((o) => !o)}
          />
        )}
        {divider}
        <button
          type="button"
          aria-label={t("selection.clear")}
          title={t("selection.clearHint")}
          className={`${btn} ${plain} w-8`}
          onClick={selection.clear}
        >
          <X size={16} />
        </button>
      </div>

      {addIds && (
        <AddToPlaylistMenu
          trackIds={addIds}
          anchorRef={playlistBtnRef}
          onClose={() => setAddIds(null)}
        />
      )}
      {moveOpen && canMove && (
        <PillMenu
          anchorRef={moveBtnRef}
          onClose={closeMove}
          items={moveItems}
        />
      )}
      {moreOpen && (
        <PillMenu
          anchorRef={moreBtnRef}
          onClose={closeMore}
          items={[
            {
              label: t("common:addToQueue"),
              icon: <ListPlus size={16} />,
              run: addToQueue,
            },
            ...moveItems,
            ...(canRemove
              ? [
                  {
                    label: t("common:remove"),
                    icon: <Trash2 size={16} />,
                    run: () => void remove(),
                    tone: danger,
                  },
                ]
              : []),
          ]}
        />
      )}
    </div>
  );
}

interface PillAction {
  id: string;
  label: string;
  icon: ReactNode;
  onClick: () => void;
  tone?: string;
  buttonRef?: RefObject<HTMLButtonElement | null>;
  disabled?: boolean;
  title?: string;
  /** Set off from the button before it. */
  divided?: boolean;
  /** Stays a button of its own when the bar is compact. */
  inCompact?: boolean;
}

/** As wide as a PillButton with its label. */
function LabelWidth({ label }: { label: string }) {
  return (
    <span className={`${btn} px-3`}>
      <span className="w-4 shrink-0" />
      <span>{label}</span>
    </span>
  );
}

function PillButton({
  label,
  icon,
  labels,
  onClick,
  tone = plain,
  buttonRef,
  disabled,
  title,
}: {
  label: string;
  icon: ReactNode;
  labels: boolean;
  onClick: () => void;
  tone?: string;
  buttonRef?: RefObject<HTMLButtonElement | null>;
  disabled?: boolean;
  title?: string;
}) {
  return (
    <button
      ref={buttonRef}
      type="button"
      aria-label={label}
      title={title ?? (labels ? undefined : label)}
      disabled={disabled}
      className={`${disabled ? `${btnBase} text-th-text-secondary opacity-40 cursor-default` : `${btn} ${tone}`} ${labels ? "px-3" : "w-8"}`}
      onClick={onClick}
    >
      {icon}
      {labels && <span>{label}</span>}
    </button>
  );
}

type MenuEntry =
  | {
      label: string;
      icon: ReactNode;
      run: () => void;
      tone?: string;
      disabled?: boolean;
      title?: string;
    }
  | { hint: string };

function PillMenu({
  anchorRef,
  onClose,
  items,
}: {
  anchorRef: RefObject<HTMLButtonElement | null>;
  onClose: () => void;
  items: MenuEntry[];
}) {
  const { menuRef, style } = useContextMenu({
    anchorRef,
    anchorGap: 8,
    placement: "above",
    onClose,
  });
  return (
    <MenuPortal>
      <div
        ref={menuRef}
        role="menu"
        className="z-[9999] w-max min-w-[200px] bg-th-surface rounded-xl border border-th-border-popover shadow-2xl shadow-black/60 overflow-hidden flex flex-col py-1"
        style={style}
      >
        {items.map((item) =>
          "hint" in item ? (
            <div
              key={item.hint}
              className="px-4 pt-1 pb-2 text-[12px] text-th-text-faint"
            >
              {item.hint}
            </div>
          ) : (
            <button
              key={item.label}
              type="button"
              role="menuitem"
              disabled={item.disabled}
              title={item.title}
              className={`w-full flex items-center gap-3 px-4 py-2.5 transition-colors text-left text-[14px] ${item.disabled ? "text-th-text-secondary opacity-40 cursor-default" : `hover:bg-th-hl-faint ${item.tone ?? "text-th-text-secondary hover:text-th-text-primary"}`}`}
              onClick={() => {
                onClose();
                item.run();
              }}
            >
              {item.icon}
              <span>{item.label}</span>
            </button>
          ),
        )}
      </div>
    </MenuPortal>
  );
}
