import { memo } from "react";
import { useTranslation } from "react-i18next";
import { useAtomValue } from "jotai";
import { currentTrackAtom, streamInfoAtom } from "../atoms/playback";
import { formatKhz } from "../lib/localeFormat";
import { getAudioQualityBadge } from "../utils/itemHelpers";

interface QualityBadgeProps {
  onClick?: () => void;
}

const QualityBadge = memo(function QualityBadge({
  onClick,
}: QualityBadgeProps) {
  const { t } = useTranslation("browse");
  const currentTrack = useAtomValue(currentTrackAtom);
  const streamInfo = useAtomValue(streamInfoAtom);

  const badge = getAudioQualityBadge(
    streamInfo?.audioQuality || currentTrack?.audioQuality,
  );
  if (!badge) return null;

  const { label } = badge;
  const isMax = badge.tier === "max";
  const isHiFi = badge.tier === "hifi";

  const parts: string[] = [];
  if (streamInfo?.bitDepth) parts.push(`${streamInfo.bitDepth}-BIT`);
  if (streamInfo?.sampleRate) {
    const sr = streamInfo.sampleRate;
    parts.push(sr >= 1000 ? `${formatKhz(sr)}kHz` : `${sr}Hz`);
  }
  if (streamInfo?.codec) parts.push(streamInfo.codec);
  const detail = parts.join(" ");

  const content = (
    <>
      {detail && (
        <span className="text-[9px] text-th-text-faint font-medium tracking-wide inline group-data-narrow/extras:hidden">
          {detail}
        </span>
      )}
      <span
        className={`px-2 py-0.5 text-[9px] font-black rounded tracking-wider leading-none ${
          isMax
            ? "bg-th-accent text-th-on-accent"
            : isHiFi
              ? "bg-th-accent/70 text-th-on-accent"
              : "bg-th-button-hover text-th-text-primary"
        }`}
      >
        {label}
      </span>
    </>
  );

  if (onClick) {
    return (
      <button
        type="button"
        onClick={onClick}
        title={t("showSignalPath")}
        className="flex flex-col items-end gap-0.5 cursor-pointer hover:opacity-80 transition-opacity"
      >
        {content}
      </button>
    );
  }

  return <div className="flex flex-col items-end gap-0.5">{content}</div>;
});

export default QualityBadge;
