import {
  createContext,
  useContext,
  useState,
  useCallback,
  type ReactNode,
} from "react";
import { useAtomValue } from "jotai";
import { Check, X, AlertCircle, Loader2 } from "lucide-react";
import { tvModeAtom } from "../atoms/tv";
import { selectionPillsAtom } from "../atoms/ui";

// ─── Types ─────────────────────────────────────────────────────

/** "loading" stays up until the returned function dismisses it. */
type ToastType = "success" | "error" | "info" | "loading";

interface Toast {
  id: string;
  message: string;
  type: ToastType;
  action?: { label: string; onClick: () => void };
}

interface ToastContextType {
  showToast: (
    message: string,
    type?: ToastType,
    duration?: number,
    action?: { label: string; onClick: () => void },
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
      action?: { label: string; onClick: () => void },
    ) => {
      const id = Math.random().toString(36).slice(2, 10);
      const remove = () => setToasts((prev) => prev.filter((t) => t.id !== id));
      setToasts((prev) => [...prev, { id, message, type, action }]);
      if (type !== "loading") setTimeout(remove, duration);
      return remove;
    },
    [],
  );

  const dismiss = useCallback((id: string) => {
    setToasts((prev) => prev.filter((t) => t.id !== id));
  }, []);

  return (
    <ToastContext.Provider value={{ showToast }}>
      {children}
      <Toaster toasts={toasts} onDismiss={dismiss} />
    </ToastContext.Provider>
  );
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
  const overPill = useAtomValue(selectionPillsAtom) > 0;
  if (toasts.length === 0) return null;

  return (
    <div
      className={`sone-toasts fixed ${overPill ? "bottom-[164px]" : "bottom-[104px]"} left-1/2 -translate-x-1/2 ${tvMode ? "z-[10001]" : "z-[9900]"} flex flex-col-reverse items-center gap-2 pointer-events-none`}
    >
      {toasts.map((toast) => (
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
          <span className="text-[13px] text-th-text-secondary font-medium flex-1 leading-snug">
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
