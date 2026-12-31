import { memo, useCallback, useLayoutEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { X } from "lucide-react";
import type { Band } from "../../api/equalizer";
import type { Field, FieldProblem } from "./bandFields";
import NumberField from "./NumberField";
import ShapePicker from "./ShapePicker";

interface BandTableProps {
  bands: Band[];
  /** The one that is marked on the graph. */
  marked: number | null;
  disabled: boolean;
  /** The element that says what is wrong. */
  problemId: string;
  /** With null, the row isn't pointed at any more. */
  onPoint: (index: number | null) => void;
  onFocusRow: (index: number | null) => void;
  onChange: (index: number, change: Partial<Band>) => void;
  onRemove: (index: number) => void;
  onProblem: (field: Field, problem: FieldProblem | null) => void;
}

// 212px: the other columns and the gaps. All of it fits at 200% zoom that way.
const columns =
  "grid grid-cols-[minmax(min(120px,calc(100%-212px)),1.5fr)_minmax(56px,1fr)_minmax(52px,1fr)_minmax(52px,1fr)_28px] items-center gap-x-1.5 px-1.5";
const FIELDS: readonly Field[] = ["freq", "gain", "q"];

/** All adjustments of a correction, in the preset's order. */
export default memo(function BandTable({
  bands,
  marked,
  disabled,
  problemId,
  onPoint,
  onFocusRow,
  onChange,
  onRemove,
  onProblem,
}: BandTableProps) {
  const { t } = useTranslation("player");
  const listRef = useRef<HTMLDivElement>(null);
  const fadeRef = useRef<HTMLDivElement>(null);
  /** Says whether rows follow below. Set by hand, so scrolling needs no render. */
  const look = useCallback(() => {
    const [list, fade] = [listRef.current, fadeRef.current];
    if (!list || !fade) return;
    const hasMore = list.scrollHeight - list.scrollTop - list.clientHeight > 1;
    fade.dataset.more = String(hasMore);
  }, []);
  const isEmpty = bands.length === 0;
  useLayoutEffect(look);
  useLayoutEffect(() => {
    const list = listRef.current;
    if (!list || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(look);
    observer.observe(list);
    return () => observer.disconnect();
    // The list is another element after there was none.
  }, [look, isEmpty]);
  if (isEmpty)
    return (
      <p className="flex-1 grid place-items-center px-4 text-center text-balance text-[13px] text-th-text-muted">
        {t("equalizer.editor.empty")}
      </p>
    );
  return (
    <>
      <div
        aria-hidden="true"
        className={`shrink-0 h-6 pr-4 text-[12px] text-th-text-muted ${columns}`}
      >
        <span className="pl-2">{t("equalizer.editor.shape")}</span>
        <span className="pl-2">Hz</span>
        <span className="pl-2">dB</span>
        <span className="pl-2">Q</span>
      </div>
      <div className="relative flex-1 min-h-0 flex flex-col">
        <div
          ref={listRef}
          onScroll={look}
          className="flex-1 min-h-0 overflow-x-hidden overflow-y-scroll custom-scrollbar"
        >
          {bands.map((band, index) => {
            const number = index + 1;
            const labels = {
              freq: t("equalizer.editor.frequency", { number }),
              gain: t("equalizer.editor.gain", { number }),
              q: `Q ${number}`,
            };
            return (
              <div
                key={index}
                data-band={index}
                onPointerEnter={() => onPoint(index)}
                onPointerLeave={() => onPoint(null)}
                onFocus={() => onFocusRow(index)}
                onBlur={() => onFocusRow(null)}
                className={`h-9 rounded-lg ${columns} ${marked === index ? "bg-th-hl-faint" : ""}`}
              >
                <ShapePicker
                  shape={band.shape}
                  label={t("equalizer.editor.shapeOf", { number })}
                  disabled={disabled}
                  onChange={(shape) => onChange(index, { shape })}
                />
                {FIELDS.map((field) => (
                  <NumberField
                    key={field}
                    field={field}
                    value={band[field]}
                    label={labels[field]}
                    disabled={disabled}
                    describedBy={problemId}
                    onChange={(value) => onChange(index, { [field]: value })}
                    onProblem={(problem) => onProblem(field, problem)}
                  />
                ))}
                <button
                  type="button"
                  data-remove
                  aria-label={t("equalizer.editor.remove", { number })}
                  title={t("equalizer.editor.remove", { number })}
                  aria-disabled={disabled}
                  // The next row moves up under a double click.
                  onClick={(e) =>
                    !disabled && e.detail !== 2 && onRemove(index)
                  }
                  className={`w-7 h-7 grid place-items-center rounded-md transition-colors duration-150 ${
                    disabled
                      ? "text-th-text-disabled cursor-default"
                      : "text-th-text-muted hover:text-th-text-primary hover:bg-th-hl-faint"
                  }`}
                >
                  <X size={14} />
                </button>
              </div>
            );
          })}
        </div>
        {/* A row cut in half would look like a mistake. */}
        <div
          ref={fadeRef}
          aria-hidden="true"
          data-more="false"
          className="pointer-events-none absolute left-0 right-3 bottom-0 h-7 bg-gradient-to-t from-th-surface to-transparent transition-opacity duration-150 data-[more=false]:opacity-0"
        />
      </div>
    </>
  );
});
