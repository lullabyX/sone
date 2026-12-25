import {
  createContext,
  useContext,
  useState,
  useCallback,
  useEffect,
  useSyncExternalStore,
  type CSSProperties,
  type ReactNode,
} from "react";
import { useAtomValue, type Atom } from "jotai";
import { Check, X, AlertCircle, Loader2 } from "lucide-react";
import { eqWindowAtom } from "../atoms/equalizer";
import { tvModeAtom } from "../atoms/tv";
import { maximizedPlayerAtom, selectionPillsAtom } from "../atoms/ui";
import { toastSpace } from "../components/equalizer/toastSpace";
import { rootZoom } from "../lib/containerColumns";

// ─── Types ─────────────────────────────────────────────────────

/** "loading" stays up until the returned function dismisses it. */
type ToastType = "success" | "error" | "info" | "loading";

interface ToastAction {
  label: string;
  onClick: () => void;
  /** The message goes once this is true. */
  isOver?: Atom<boolean>;
}

interface Toast {
  id: string;
  message: string;
  type: ToastType;
  duration: number;
  action?: ToastAction;
  slot?: string;
}

interface ToastContextType {
  showToast: (
    message: string,
    type?: ToastType,
    duration?: number,
    action?: ToastAction,
    /** A message replaces the one before it in the same slot. */
    slot?: string,
  ) => () => void;
}

// ─── Context ───────────────────────────────────────────────────

const ToastContext = createContext<ToastContextType | null>(null);

export function useToast() {
  const ctx = useContext(ToastContext);
  if (!ctx) throw new Error("useToast must be used within ToastProvider");
  return ctx;
}

// ─── Provider ──────────────────────────────────────────────────

const TOAST_DURATION = 3000;

export function ToastProvider({ children }: { children: ReactNode }) {
  const [toasts, setToasts] = useState<Toast[]>([]);

  const showToast = useCallback(
    (
      message: string,
      type: ToastType = "success",
      duration: number = TOAST_DURATION,
      action?: ToastAction,
      slot?: string,
    ) => {
      const id = Math.random().toString(36).slice(2, 10);
      setToasts((prev) => [
        ...prev.filter((t) => !slot || t.slot !== slot),
        { id, message, type, duration, action, slot },
      ]);
      return () => setToasts((prev) => prev.filter((t) => t.id !== id));
    },
    [],
  );

  const dismiss = useCallback((id: string) => {
    setToasts((prev) => prev.filter((t) => t.id !== id));
  }, []);

  return (
    <ToastContext.Provider value={{ showToast }}>
      {/* First, so that a dialog with the same z-index is above it. */}
      <Toaster toasts={toasts} onDismiss={dismiss} />
      {toasts.map(
        (toast) =>
          toast.type !== "loading" && (
            <Expiry key={toast.id} toast={toast} onEnd={dismiss} />
          ),
      )}
      {toasts.map(
        ({ id, action }) =>
          action?.isOver && (
            <ActionEnd
              key={id}
              id={id}
              isOver={action.isOver}
              onEnd={dismiss}
            />
          ),
      )}
      {children}
    </ToastContext.Provider>
  );
}

/** Counts the time of a message, also while it isn't shown. */
function Expiry({
  toast: { id, duration },
  onEnd,
}: {
  toast: Toast;
  onEnd: (id: string) => void;
}) {
  useEffect(() => {
    const timer = setTimeout(() => onEnd(id), duration);
    return () => clearTimeout(timer);
  }, [id, duration, onEnd]);
  return null;
}

/** Ends a message whose action is over, also while it isn't shown. */
function ActionEnd({
  id,
  isOver,
  onEnd,
}: {
  id: string;
  isOver: Atom<boolean>;
  onEnd: (id: string) => void;
}) {
  const isEnded = useAtomValue(isOver);
  useEffect(() => {
    if (isEnded) onEnd(id);
  }, [isEnded, id, onEnd]);
  return null;
}

const onLayoutWidth = (notify: () => void) => {
  window.addEventListener("resize", notify);
  // The zoom is set there.
  const zoom = new MutationObserver(notify);
  zoom.observe(document.documentElement, { attributeFilter: ["style"] });
  return () => {
    window.removeEventListener("resize", notify);
    zoom.disconnect();
  };
};
const layoutWidth = () => Math.round(window.innerWidth / rootZoom());

const LOW =
  "left-1/2 -translate-x-1/2 flex-col-reverse items-center gap-2 transition-transform duration-200 ease-out";

const BOTTOM = "bottom-[104px]";

/** Where messages cover no controls: low in the middle, unless something else
 *  is there. */
function useToastPlace(): {
  className: string;
  style?: CSSProperties;
  isHigh?: boolean;
  /** There is room for one, the newest. */
  isSingle?: boolean;
} {
  const tvMode = useAtomValue(tvModeAtom);
  const isFullscreen = useAtomValue(maximizedPlayerAtom);
  const overPill = useAtomValue(selectionPillsAtom) > 0;
  const eqWindow = useAtomValue(eqWindowAtom);
  const width = useSyncExternalStore(onLayoutWidth, layoutWidth);

  const bottom = overPill ? "bottom-[164px]" : BOTTOM;
  if (tvMode) return { className: `${bottom} ${LOW} z-[10001]` };
  if (isFullscreen)
    return {
      className:
        "top-6 left-1/2 -translate-x-1/2 flex-col items-center gap-2 z-[10000]",
      isHigh: true,
    };
  if (eqWindow === "closed") return { className: `${bottom} ${LOW} z-[9900]` };
  const end = toastSpace(eqWindow, width);
  if (end === null)
    return {
      // On the title bar, beside the window's buttons.
      className: "top-1 left-2 flex-col items-start gap-2 z-[9900]",
      style: { maxWidth: width - 120 },
      isHigh: true,
      isSingle: true,
    };
  const right = `${end - width / 2}px`;
  const isSingle = eqWindow === "editor";
  return {
    // Higher up is the graph, so the pill moves nothing.
    className: `${isSingle ? BOTTOM : bottom} ${LOW} z-[9900]`,
    isSingle,
    // In the middle, or as far to the left as it must be.
    style: {
      maxWidth: end - 16,
      translate: `min(-50%, calc(${right} - 100%))`,
    },
  };
}

// ─── Toaster (renders the stack of toasts) ─────────────────────

function Toaster({
  toasts,
  onDismiss,
}: {
  toasts: Toast[];
  onDismiss: (id: string) => void;
}) {
  const tvMode = useAtomValue(tvModeAtom);
  const { className, style, isHigh, isSingle } = useToastPlace();
  if (toasts.length === 0) return null;

  return (
    <div
      // They come in again instead of jumping there.
      key={String(isHigh)}
      style={style}
      className={`sone-toasts fixed ${className} flex pointer-events-none`}
    >
      {(isSingle ? toasts.slice(-1) : toasts).map((toast) => (
        <div
          key={toast.id}
          className="pointer-events-auto flex items-center gap-2.5 pl-3.5 pr-2.5 py-2.5 bg-th-surface border border-th-inset rounded-xl shadow-2xl max-w-[380px] min-w-[220px]"
          style={{ animation: "toastIn 0.25s ease-out" }}
        >
          {/* Icon */}
          <div className="shrink-0">
            {toast.type === "success" && (
              <div className="w-5 h-5 rounded-full bg-th-accent/15 flex items-center justify-center">
                <Check size={12} className="text-th-accent" strokeWidth={3} />
              </div>
            )}
            {toast.type === "error" && (
              <div className="w-5 h-5 rounded-full bg-th-error/15 flex items-center justify-center">
                <AlertCircle
                  size={12}
                  className="text-th-error"
                  strokeWidth={3}
                />
              </div>
            )}
            {toast.type === "loading" && (
              <Loader2 size={18} className="text-th-accent animate-spin" />
            )}
            {toast.type === "info" && (
              <div className="w-5 h-5 rounded-full bg-white/10 flex items-center justify-center">
                <Check size={12} className="text-white" strokeWidth={3} />
              </div>
            )}
          </div>

          {/* Message */}
          <span className="min-w-0 break-words text-[13px] text-th-text-secondary font-medium flex-1 leading-snug">
            {toast.message}
          </span>

          {/* Action */}
          {!tvMode && toast.action && (
            <button
              onClick={() => {
                toast.action?.onClick();
                onDismiss(toast.id);
              }}
              className="shrink-0 text-[12px] font-semibold text-th-accent hover:underline px-1"
            >
              {toast.action.label}
            </button>
          )}

          {/* Dismiss */}
          {!tvMode && (
            <button
              onClick={() => onDismiss(toast.id)}
              className="shrink-0 p-0.5 text-th-text-faint hover:text-th-text-primary transition-colors rounded"
            >
              <X size={14} />
            </button>
          )}
        </div>
      ))}
    </div>
  );
}
