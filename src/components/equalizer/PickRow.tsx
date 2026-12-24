import { useId, type KeyboardEvent, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Check, Loader2 } from "lucide-react";

interface PickRowProps {
  title: ReactNode;
  detail?: ReactNode;
  /** What it is called where the title alone says too little. */
  name?: ReactNode;
  /** A short remark at the end. */
  tag?: string;
  isInUse: boolean;
  isWaiting?: boolean;
  onPick: () => void;
  /** In a list that is walked through from a field. */
  option?: { id: string; isActive: boolean };
  /** Buttons at the end. */
  children?: ReactNode;
}

/** For a button at the end of a row, which shows while the row is used. */
export const rowButtonClass =
  "p-1.5 rounded-md text-th-text-muted hover:text-th-text-primary hover:bg-th-hl-med opacity-0 group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100";

/** One thing to choose. The button lies under the text, so links in the text
 *  and buttons beside it keep working. */
export default function PickRow({
  title,
  detail,
  name,
  tag,
  isInUse,
  isWaiting = false,
  onPick,
  option,
  children,
}: PickRowProps) {
  const { t } = useTranslation("player");
  const id = useId();
  const asOption = option && {
    id: option.id,
    role: "option",
    tabIndex: -1,
    "aria-selected": isInUse,
  };
  return (
    <div
      role="presentation"
      className={`group relative flex items-center gap-2 min-h-10 px-2.5 py-1.5 rounded-lg ${
        option?.isActive ? "bg-th-hl-med" : "hover:bg-th-hl-faint"
      }`}
    >
      <button
        type="button"
        data-row
        aria-labelledby={name ? `${id}-name` : `${id}-title`}
        aria-describedby={detail && !name ? `${id}-detail` : undefined}
        aria-busy={isWaiting}
        aria-current={!option && isInUse ? "true" : undefined}
        onClick={onPick}
        className="absolute inset-0 rounded-lg"
        {...asOption}
      >
        {name && (
          <span id={`${id}-name`} className="sr-only">
            {name}
          </span>
        )}
      </button>
      <div className="relative min-w-0 flex-1 pointer-events-none [&_[role=link]]:pointer-events-auto">
        <div
          id={`${id}-title`}
          className={`text-[13px] leading-[18px] font-medium break-words ${isInUse ? "text-th-accent" : "text-th-text-primary"}`}
        >
          {title}
        </div>
        {detail && (
          <div
            id={`${id}-detail`}
            className="text-[12px] leading-4 text-th-text-muted break-words"
          >
            {detail}
          </div>
        )}
      </div>
      {children && (
        <div className="relative shrink-0 flex items-center">{children}</div>
      )}
      {tag && (
        <span className="relative shrink-0 text-[11px] text-th-text-muted pointer-events-none">
          {tag}
        </span>
      )}
      <span className="relative shrink-0 w-4 pointer-events-none">
        {isWaiting ? (
          <Loader2 size={16} className="animate-spin text-th-text-muted" />
        ) : (
          isInUse && (
            <Check
              size={16}
              role="img"
              aria-label={t("equalizer.choose.inUse")}
              className="text-th-accent"
            />
          )
        )}
      </span>
    </div>
  );
}

/** ↑ and ↓ between rows that have the focus themselves. */
function walk(e: KeyboardEvent<HTMLElement>) {
  if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
  const rows = [...e.currentTarget.querySelectorAll<HTMLElement>("[data-row]")];
  const at = rows.indexOf(document.activeElement as HTMLElement);
  if (at < 0) return;
  e.preventDefault();
  rows[at + (e.key === "ArrowDown" ? 1 : -1)]?.focus();
}

/** Has the same height whatever is in it, and gives way in a short window. */
export function RowArea({
  children,
  isWalkable,
}: {
  children: ReactNode;
  isWalkable?: boolean;
}) {
  return (
    <div
      onKeyDown={isWalkable ? walk : undefined}
      className="-mx-2 min-h-[120px] overflow-x-hidden overflow-y-auto custom-scrollbar flex flex-col"
      style={{ flex: "0 1 300px" }}
    >
      {children}
    </div>
  );
}

interface ListMessageProps {
  title?: string;
  children?: ReactNode;
  isBusy?: boolean;
}

/** In the middle of the list, instead of rows. */
export function ListMessage({ title, children, isBusy }: ListMessageProps) {
  return (
    <div
      role="status"
      className="flex-1 flex flex-col items-center justify-center gap-1 px-4 py-2 text-center text-balance text-[12px] leading-[18px] text-th-text-muted"
    >
      {isBusy && <Loader2 size={20} className="mb-1 animate-spin" />}
      {title && (
        <p className="max-w-full text-[14px] leading-5 font-semibold text-th-text-primary break-words">
          {title}
        </p>
      )}
      {children}
    </div>
  );
}

interface MessageButtonProps {
  onClick: () => void;
  /** It stays while that is being done, and keeps the focus. */
  isBusy?: boolean;
  children: ReactNode;
}

export const MessageButton = ({
  onClick,
  isBusy = false,
  children,
}: MessageButtonProps) => (
  <button
    type="button"
    aria-disabled={isBusy}
    onClick={onClick}
    className="inline-flex items-center gap-1.5 h-8 px-3 rounded-lg text-[12px] font-medium bg-th-button text-th-text-primary hover:bg-th-button-hover transition-colors duration-150"
  >
    {isBusy && <Loader2 size={14} className="animate-spin" />}
    {children}
  </button>
);
