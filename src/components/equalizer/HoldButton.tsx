import {
  memo,
  useCallback,
  useEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { useTranslation } from "react-i18next";
import { useEqualizer } from "../../hooks/useEqualizer";
import { useAcrossSongs } from "./useAcrossSongs";

interface HoldButtonProps {
  output: string;
  /** How long until a change is heard. */
  delayMs: number;
  /** There is nothing to compare. */
  disabled: boolean;
  /** Called when the original starts and stops being heard. */
  onHeard: (dim: boolean) => void;
}

const isHoldKey = (key: string) => key === " " || key === "Enter";

/** Plays the original for as long as it is held. */
export default memo(function HoldButton({
  output,
  delayMs,
  disabled,
  onHeard,
}: HoldButtonProps) {
  const { t } = useTranslation("player");
  const { hold } = useEqualizer();
  const [isHeld, setIsHeld] = useState(false);
  /** Ends the hold; `atOnce` when the original can't be playing any more. */
  const endRef = useRef<((atOnce?: boolean) => void) | null>(null);
  const timers = useRef<ReturnType<typeof setTimeout>[]>([]);

  const start = useCallback(() => {
    if (endRef.current) return;
    const heardLater = (dim: boolean) =>
      timers.current.push(setTimeout(() => onHeard(dim), delayMs));
    const listeners = new AbortController();
    const end = (atOnce = false) => {
      if (endRef.current !== end) return;
      endRef.current = null;
      listeners.abort();
      setIsHeld(false);
      void hold(output, false);
      if (atOnce) {
        timers.current.splice(0).forEach(clearTimeout);
        onHeard(false);
      } else heardLater(false);
    };
    endRef.current = end;
    setIsHeld(true);
    heardLater(true);
    void hold(output, true).then((isOk) => {
      if (!isOk) end(true);
    });

    const on = <K extends keyof WindowEventMap>(
      type: K,
      isEnd: (e: WindowEventMap[K]) => boolean = () => true,
    ) =>
      window.addEventListener(type, (e) => isEnd(e) && end(), {
        signal: listeners.signal,
      });
    on("pointerup");
    on("pointercancel");
    on("pointermove", (e) => e.pointerType !== "touch" && e.buttons === 0);
    on("keyup", (e) => isHoldKey(e.key));
    on("blur");
  }, [output, delayMs, onHeard, hold]);

  useEffect(() => {
    if (disabled) endRef.current?.(true);
  }, [disabled]);
  useEffect(() => () => endRef.current?.(true), [output]);

  const onPointerDown = (e: ReactPointerEvent) => {
    if (!disabled && e.button === 0) start();
  };
  const onKeyDown = (e: KeyboardEvent) => {
    if (!isHoldKey(e.key)) return;
    e.preventDefault();
    if (!disabled && !e.repeat) start();
  };

  const isAvailable = useAcrossSongs(!disabled);
  return (
    <button
      type="button"
      aria-disabled={!isAvailable}
      aria-pressed={isHeld}
      onPointerDown={onPointerDown}
      onKeyDown={onKeyDown}
      className={`min-w-0 flex-1 h-9 px-3 truncate rounded-lg text-[13px] font-medium transition-colors duration-150 ${
        !isAvailable
          ? "bg-th-hl-faint text-th-text-disabled cursor-default"
          : isHeld
            ? "bg-th-accent text-th-on-accent"
            : "bg-th-button text-th-text-primary hover:bg-th-button-hover"
      }`}
    >
      {t("equalizer.hold")}
    </button>
  );
});
