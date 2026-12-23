import type { Ref } from "react";
import { createPortal } from "react-dom";
import { Trans, useTranslation } from "react-i18next";
import { dragCardTransform } from "../hooks/useRowDrag";

/** The "N songs" card that follows the pointer during a row drag. */
export default function DragCard({
  ref,
  x,
  y,
  count,
  title,
}: {
  ref: Ref<HTMLDivElement>;
  x: number;
  y: number;
  count: number;
  title: string;
}) {
  const { t } = useTranslation("menus");
  return createPortal(
    <div
      ref={ref}
      data-drag-card
      aria-hidden
      className="fixed left-0 top-0 z-[9999] pointer-events-none flex items-center h-9 max-w-[320px] px-4 rounded-full bg-th-elevated border border-th-border-popover text-[13px] font-semibold text-th-text-primary whitespace-nowrap"
      style={{ transform: dragCardTransform(x, y) }}
    >
      {count === 1 ? (
        <span className="truncate">{title}</span>
      ) : (
        <span>
          <Trans
            t={t}
            i18nKey="reorder.dragCount"
            count={count}
            components={{ n: <span className="text-th-accent tabular-nums" /> }}
          />
        </span>
      )}
    </div>,
    document.body,
  );
}
