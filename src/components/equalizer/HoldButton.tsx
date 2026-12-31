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
import { useAtomValue } from "jotai";
import { isPlayingAtom } from "../../atoms/playback";
import { useEqActions } from "../../hooks/useEqualizer";
import { useAcrossSongs } from "./useAcrossSongs";

interface HoldButtonProps {
  output: string;
  /** How long until a change is heard. */
  delayMs: number;
  /** The equalizer is on. Says why there is nothing to compare. */
  isOn: boolean;
  /** There is nothing to compare. */
  disabled: boolean;
  /** `disabled` only because nothing plays for a moment, as between songs. */
  isShortGap: boolean;
  /** Called when the original starts and stops being heard. */
  onHeard: (dim: boolean) => void;
}

const isHoldKey = (key: string) => key === " " || key === "Enter";

/** Plays the original for as long as it is held. */
export default memo(function HoldButton({
  output,
  delayMs,
  isOn,
  disabled,
  isShortGap,
  onHeard,
}: HoldButtonProps) {
  const { t } = useTranslation("player");
  const { hold } = useEqActions();
  const [isHeld, setIsHeld] = useState(false);
  /** Ends the hold; `atOnce` when the original can't be playing any more. */
  const endRef = useRef<((atOnce?: boolean) => void) | null>(null);
  const timers = useRef<ReturnType<typeof setTimeout>[]>([]);

  /** Holds until the key or, without one, the mouse button is released. */
  const start = useCallback(
    (heldKey?: string) => {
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
      if (heldKey !== undefined) on("keyup", (e) => e.key === heldKey);
      else {
        on("pointerup");
        on("pointercancel");
        // The release was missed, or another button is still down.
        on("pointermove", (e) => e.pointerType !== "touch" && !(e.buttons & 1));
      }
      on("blur");
    },
    [output, delayMs, onHeard, hold],
  );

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
    if (!disabled && !e.repeat) start(e.key);
  };

  const wasAvailable = useAcrossSongs(!disabled);
  const isAvailable = !disabled || (isShortGap && wasAvailable);
  const isPlaying = useAtomValue(isPlayingAtom);
  const why = !isOn ? "off" : isPlaying ? "same" : "paused";
  return (
    <button
      type="button"
      title={isAvailable ? undefined : t(`equalizer.holdWhy.${why}`)}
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
