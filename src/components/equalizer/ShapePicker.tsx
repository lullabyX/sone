import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type RefObject,
} from "react";
import { useTranslation } from "react-i18next";
import { Check, ChevronDown } from "lucide-react";
import type { Shape } from "../../api/equalizer";
import { useContextMenu } from "../../hooks/useContextMenu";
import MenuPortal from "../MenuPortal";

const SHAPES: readonly Shape[] = ["peak", "lowShelf", "highShelf"];

type KeyParts = "key" | "ctrlKey" | "altKey" | "metaKey" | "preventDefault";

interface ShapePickerProps {
  shape: Shape;
  label: string;
  disabled: boolean;
  onChange: (shape: Shape) => void;
}

/** Shows the shape in words and opens a list to choose another. */
export default function ShapePicker({
  shape,
  label,
  disabled,
  onChange,
}: ShapePickerProps) {
  const { t } = useTranslation("player");
  const id = useId();
  const buttonRef = useRef<HTMLButtonElement>(null);
  /** The marked shape while the list is open. */
  const [active, setActive] = useState<Shape | null>(null);
  const isOpen = active !== null;
  if (disabled && isOpen) setActive(null);
  const close = useCallback(() => setActive(null), []);
  const choose = (next: Shape) => {
    close();
    if (next !== shape) onChange(next);
  };

  /** The next one with that first letter. */
  const startingWith = (letter: string) => {
    const at = SHAPES.indexOf(active ?? shape) + 1;
    const others = [...SHAPES.slice(at), ...SHAPES.slice(0, at)];
    return others.find((s) =>
      t(`equalizer.shapes.${s}`).toLowerCase().startsWith(letter.toLowerCase()),
    );
  };

  const takeKey = (e: Pick<KeyboardEvent, KeyParts>) => {
    if (disabled || e.ctrlKey || e.altKey || e.metaKey) return;
    if (e.key === "Tab") return close();
    // On the button, it is a click.
    if (e.key === "Enter" && document.activeElement !== buttonRef.current) {
      e.preventDefault();
      return choose(active ?? shape);
    }
    const last = SHAPES.length - 1;
    const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
    let next: Shape | undefined;
    if (e.key === "Home") next = SHAPES[0];
    else if (e.key === "End") next = SHAPES[last];
    else if (step && !active) next = shape;
    else if (step && active)
      next = SHAPES[Math.max(0, Math.min(last, SHAPES.indexOf(active) + step))];
    // Space chooses on the button, and pauses elsewhere.
    else if (e.key.length === 1 && e.key !== " ") next = startingWith(e.key);
    else return;
    // Not for a shortcut either.
    e.preventDefault();
    if (next) setActive(next);
  };

  // Opened with the mouse, the button doesn't have the focus.
  const takeKeyRef = useRef(takeKey);
  useLayoutEffect(() => {
    takeKeyRef.current = takeKey;
  });
  useEffect(() => {
    if (!isOpen) return;
    const onKey = (e: globalThis.KeyboardEvent) => takeKeyRef.current(e);
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [isOpen]);

  return (
    <>
      <button
        ref={buttonRef}
        type="button"
        // Its text is then read as its value.
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded={isOpen}
        aria-controls={isOpen ? id : undefined}
        aria-activedescendant={isOpen ? `${id}-${active}` : undefined}
        aria-label={label}
        aria-disabled={disabled}
        onClick={(e) => {
          if (disabled) return;
          if (!active) setActive(shape);
          // Without a mouse, `detail` is 0.
          else if (e.detail === 0) choose(active);
          else close();
        }}
        onKeyDown={(e) => {
          if (!isOpen) takeKey(e);
        }}
        onBlur={close}
        className={`flex w-full min-w-0 h-[30px] items-center justify-between gap-1 pl-2 pr-1.5 rounded-md bg-th-inset border border-th-border-subtle text-[13px] text-left outline-none focus-visible:border-th-accent ${
          disabled
            ? "text-th-text-disabled cursor-default"
            : "text-th-text-primary hover:bg-th-inset-hover"
        }`}
      >
        <span className="truncate">{t(`equalizer.shapes.${shape}`)}</span>
        <ChevronDown size={14} className="shrink-0 text-th-text-muted" />
      </button>
      {isOpen && (
        <ShapeList
          id={id}
          shape={shape}
          active={active}
          label={label}
          anchorRef={buttonRef}
          onActive={setActive}
          onChoose={choose}
          onClose={close}
        />
      )}
    </>
  );
}

interface ShapeListProps {
  id: string;
  shape: Shape;
  active: Shape;
  label: string;
  anchorRef: RefObject<HTMLButtonElement | null>;
  onActive: (shape: Shape) => void;
  onChoose: (shape: Shape) => void;
  onClose: () => void;
}

function ShapeList({
  id,
  shape,
  active,
  label,
  anchorRef,
  onActive,
  onChoose,
  onClose,
}: ShapeListProps) {
  const { t } = useTranslation("player");
  const { menuRef, style } = useContextMenu({ anchorRef, onClose });
  // It would stay where it is while its button moves away.
  useEffect(() => {
    const onScroll = (e: Event) => {
      if ((e.target as Node).contains(anchorRef.current)) onClose();
    };
    window.addEventListener("scroll", onScroll, true);
    return () => window.removeEventListener("scroll", onScroll, true);
  }, [anchorRef, onClose]);
  return (
    <MenuPortal>
      <div
        ref={menuRef}
        id={id}
        role="listbox"
        aria-label={label}
        onMouseDown={(e) => e.preventDefault()}
        style={style}
        className="z-[9999] min-w-[132px] py-1 rounded-lg bg-th-elevated border border-th-border-popover shadow-xl"
      >
        {SHAPES.map((s) => (
          <div
            key={s}
            id={`${id}-${s}`}
            role="option"
            aria-selected={s === shape}
            onPointerMove={() => onActive(s)}
            onClick={() => onChoose(s)}
            className={`flex h-8 items-center justify-between gap-3 px-3 text-[13px] whitespace-nowrap text-th-text-primary ${
              s === active ? "bg-th-hl-med" : ""
            }`}
          >
            {t(`equalizer.shapes.${s}`)}
            {s === shape && <Check size={14} className="text-th-accent" />}
          </div>
        ))}
      </div>
    </MenuPortal>
  );
}
