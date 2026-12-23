import {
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
import { selectionPillsAtom } from "../atoms/ui";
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

export function pillMode(width: number): PillMode {
  if (width >= 820) return "full";
  if (width >= 480) return "icons";
  return "compact";
}

/** The scope's floating action bar, in the page's overlay slot (a sticky
 *  last child of the real scroller), so it rides the viewport's bottom edge
 *  and never covers the player. Renders nothing without that slot. */
export default function SelectionPill() {
  const actions = useTrackSelectionActions();
  const slot = usePageOverlaySlot();
  const count = useAtomValue(actions!.selectionAtom).order.length;
  if (!slot || count === 0) return null;
  return createPortal(<Pill />, slot);
}

const btn =
  "flex items-center justify-center gap-2 h-8 rounded-full shrink-0 text-[13px] font-medium transition-colors hover:bg-th-hl-faint";
const plain = "text-th-text-secondary hover:text-th-text-primary";
const danger = "text-th-error";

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
  } = useSelectionActions(options);
  useAtomValue(selection.listsAtom);
  const hidden = selection.hiddenCount();
  const filtered = selection.isFiltered();

  const stripRef = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState<number | null>(null);
  useLayoutEffect(() => {
    const el = stripRef.current;
    if (!el) return;
    const measure = () => {
      const zoom = parseFloat(document.documentElement.style.zoom || "1");
      setWidth(el.getBoundingClientRect().width / zoom);
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  const mode = width === null ? "full" : pillMode(width);

  useEffect(() => {
    store.set(selectionPillsAtom, store.get(selectionPillsAtom) + 1);
    return () => {
      store.set(selectionPillsAtom, store.get(selectionPillsAtom) - 1);
    };
  }, [store]);

  const playlistBtnRef = useRef<HTMLButtonElement>(null);
  const moreBtnRef = useRef<HTMLButtonElement>(null);
  const [addIds, setAddIds] = useState<number[] | null>(null);
  const [moreOpen, setMoreOpen] = useState(false);
  const closeMore = useCallback(() => setMoreOpen(false), []);

  const labels = mode === "full";
  const divider = (
    <div aria-hidden className="w-px h-5 mx-1 bg-th-border-subtle shrink-0" />
  );
  const loveLabel = unloveAll ? t("selection.unlove") : t("selection.love");
  const loveIcon = (
    <Heart
      size={16}
      className={unloveAll ? "text-th-accent" : undefined}
      fill={unloveAll ? "currentColor" : "none"}
    />
  );
  const compact = mode === "compact";

  return (
    <div
      ref={stripRef}
      className="flex justify-center px-4 pb-4 pointer-events-none"
    >
      <div
        data-selection-pill
        role="toolbar"
        aria-label={t("selection.label")}
        className="pointer-events-auto flex items-center gap-0.5 h-11 pl-4 pr-1.5 max-w-full rounded-full bg-th-elevated border border-th-border-popover"
      >
        {compact ? (
          <span
            className="flex items-center gap-1.5 mr-1 text-[13px] font-semibold text-th-text-primary tabular-nums shrink-0"
            title={t("selection.selected", { count: selection.count })}
          >
            <span className="flex items-center justify-center w-4 h-4 rounded-[4px] bg-th-accent text-black">
              <Check size={11} strokeWidth={3} />
            </span>
            {selection.count}
          </span>
        ) : (
          <span className="mr-2 text-[13px] font-semibold text-th-text-primary whitespace-nowrap truncate min-w-0">
            {t("selection.selected", { count: selection.count })}
            {hidden > 0 && (
              <span className="font-normal text-th-text-muted">
                {" · "}
                {filtered
                  ? t("selection.hiddenByFilter", { count: hidden })
                  : t("selection.notShown", { count: hidden })}
              </span>
            )}
          </span>
        )}

        <PillButton
          label={t("common:playNext")}
          icon={<ListEnd size={16} />}
          labels={labels}
          onClick={playNext}
        />
        {!compact && (
          <PillButton
            label={t("common:addToQueue")}
            icon={<ListPlus size={16} />}
            labels={labels}
            onClick={addToQueue}
          />
        )}
        <PillButton
          label={t("common:addToPlaylist")}
          icon={<ListMusic size={16} />}
          labels={labels}
          buttonRef={playlistBtnRef}
          onClick={() => setAddIds((ids) => (ids ? null : playlistTrackIds()))}
        />
        <PillButton
          label={loveLabel}
          icon={loveIcon}
          labels={labels}
          onClick={() => void love()}
        />
        {!compact && canRemove && (
          <>
            {divider}
            <PillButton
              label={t("common:remove")}
              icon={<Trash2 size={16} />}
              labels={labels}
              tone={danger}
              onClick={() => void remove()}
            />
          </>
        )}
        {compact && (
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
      {moreOpen && (
        <MoreMenu
          anchorRef={moreBtnRef}
          onClose={closeMore}
          items={[
            {
              label: t("common:addToQueue"),
              icon: <ListPlus size={16} />,
              run: addToQueue,
            },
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

function PillButton({
  label,
  icon,
  labels,
  onClick,
  tone = plain,
  buttonRef,
}: {
  label: string;
  icon: ReactNode;
  labels: boolean;
  onClick: () => void;
  tone?: string;
  buttonRef?: RefObject<HTMLButtonElement | null>;
}) {
  return (
    <button
      ref={buttonRef}
      type="button"
      aria-label={label}
      title={labels ? undefined : label}
      className={`${btn} ${tone} ${labels ? "px-3" : "w-8"}`}
      onClick={onClick}
    >
      {icon}
      {labels && <span>{label}</span>}
    </button>
  );
}

function MoreMenu({
  anchorRef,
  onClose,
  items,
}: {
  anchorRef: RefObject<HTMLButtonElement | null>;
  onClose: () => void;
  items: { label: string; icon: ReactNode; run: () => void; tone?: string }[];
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
        className="z-[9999] w-[200px] bg-th-surface rounded-xl border border-th-border-popover shadow-2xl shadow-black/60 overflow-hidden flex flex-col py-1"
        style={style}
      >
        {items.map((item) => (
          <button
            key={item.label}
            type="button"
            role="menuitem"
            className={`w-full flex items-center gap-3 px-4 py-2.5 hover:bg-th-hl-faint transition-colors text-left text-[14px] ${item.tone ?? "text-th-text-secondary hover:text-th-text-primary"}`}
            onClick={() => {
              onClose();
              item.run();
            }}
          >
            {item.icon}
            <span>{item.label}</span>
          </button>
        ))}
      </div>
    </MenuPortal>
  );
}
