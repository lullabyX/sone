import { memo, useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { useAtomValue, useStore } from "jotai";
import { Volume2, VolumeX, Volume1 } from "lucide-react";
import { toggleMute, volumeAtom } from "../atoms/playback";
import { usePlaybackActions } from "../hooks/usePlaybackActions";
import { useVolumeLocked } from "../hooks/useVolumeLocked";
import { castTargetAtom } from "../atoms/cast";
import { castVolumeStep, stepCastLevel } from "../lib/castVolume";

interface VolumeSliderProps {
  /** Container width class (default "w-[120px]") */
  widthClass?: string;
  /** Ref to signal parent that a drag is in progress */
  isDraggingRef?: React.MutableRefObject<boolean>;
  /** Callback when drag ends */
  onDragEnd?: () => void;
}

const VolumeSlider = memo(function VolumeSlider({
  widthClass = "w-[120px]",
  isDraggingRef,
  onDragEnd,
}: VolumeSliderProps) {
  const { t } = useTranslation(["player", "common"]);
  const volume = useAtomValue(volumeAtom);
  const store = useStore();
  const { setVolume } = usePlaybackActions();
  const locked = useVolumeLocked();
  const castTarget = useAtomValue(castTargetAtom);
  const displayVolume = locked ? 1 : volume;

  const containerRef = useRef<HTMLDivElement>(null);
  const volumeRef = useRef(volume);
  const lockedRef = useRef(locked);

  useEffect(() => {
    volumeRef.current = volume;
    lockedRef.current = locked;
  });

  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const WHEEL_STEP = 0.05;
    const handleWheel = (e: WheelEvent) => {
      if (lockedRef.current) return;
      e.preventDefault();
      const castStep = castVolumeStep(store);
      if (castStep !== null) {
        const by = e.deltaY < 0 ? castStep : -castStep;
        setVolume(stepCastLevel(volumeRef.current, by));
        return;
      }
      const delta = e.deltaY < 0 ? WHEEL_STEP : -WHEEL_STEP;
      const next = Math.min(1, Math.max(0, volumeRef.current + delta));
      setVolume(Math.round(next * 100) / 100);
    };
    // passive: false is required for preventDefault to take effect.
    el.addEventListener("wheel", handleWheel, { passive: false });
    return () => el.removeEventListener("wheel", handleWheel);
  }, [setVolume, store]);

  const handleVolumeChange = (e: React.ChangeEvent<HTMLInputElement>) => {
    if (locked) return;
    setVolume(parseFloat(e.target.value));
  };

  const VolumeIcon =
    displayVolume === 0 ? VolumeX : displayVolume < 0.5 ? Volume1 : Volume2;

  return (
    <div
      ref={containerRef}
      className={`flex items-center gap-2 group/vol ${widthClass} ${locked ? "opacity-40 cursor-not-allowed" : ""}`}
      title={
        locked && castTarget
          ? t("volume.deviceFixed", { device: castTarget.name })
          : undefined
      }
    >
      <button
        onClick={() => {
          if (!locked) toggleMute(store, setVolume);
        }}
        className={`flex-shrink-0 transition-colors duration-150 ${
          locked
            ? "text-th-text-faint cursor-not-allowed"
            : "text-th-text-secondary hover:text-th-text-primary"
        }`}
        disabled={locked}
        aria-label={volume > 0 ? t("volume.mute") : t("volume.unmute")}
      >
        <VolumeIcon size={16} strokeWidth={2} />
      </button>
      <div
        className={`flex-1 relative rounded-full ${locked ? "cursor-not-allowed" : "cursor-pointer"}`}
      >
        <input
          type="range"
          min="0"
          max="1"
          step="0.01"
          value={displayVolume}
          onChange={handleVolumeChange}
          onMouseDown={
            isDraggingRef
              ? () => {
                  isDraggingRef.current = true;
                  const onUp = () => {
                    isDraggingRef.current = false;
                    onDragEnd?.();
                    document.removeEventListener("mouseup", onUp);
                  };
                  document.addEventListener("mouseup", onUp);
                }
              : undefined
          }
          disabled={locked}
          data-control="volume"
          aria-label={t("common:volume")}
          className={`absolute inset-0 w-full h-full opacity-0 z-10 ${locked ? "cursor-not-allowed" : "cursor-pointer"}`}
        />
        <div className="relative h-[3px] group-hover/vol:h-[4px] transition-[height] duration-100 rounded-full">
          <div className="absolute inset-0 bg-th-slider-track rounded-full" />
          <div
            className="absolute h-full bg-th-slider-fill group-hover/vol:bg-th-accent rounded-full transition-colors duration-100"
            style={{ width: `${displayVolume * 100}%` }}
          />
          <div
            className="absolute top-1/2 -translate-y-1/2 w-[10px] h-[10px] bg-th-text-primary rounded-full shadow-sm opacity-0 group-hover/vol:opacity-100 transition-opacity duration-100"
            style={{ left: `calc(${displayVolume * 100}% - 5px)` }}
          />
        </div>
      </div>
    </div>
  );
});

export default VolumeSlider;
