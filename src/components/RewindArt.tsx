import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Rewind } from "lucide-react";
import { getRewindYear, getRewindCoverUrl } from "../utils/itemHelpers";

/** Rewind shortcut artwork: the feed omits it, so use the yearly cover the
 *  Rewind mix carries, and draw a tile if that fails to load. */
export default function RewindArt({ item }: { item: unknown }) {
  const { t } = useTranslation("browse");
  const year = getRewindYear(item);
  const [failed, setFailed] = useState(false);

  if (year && !failed) {
    return (
      <img
        src={getRewindCoverUrl(year, 267)}
        alt={t("rewindCover", { year })}
        className="w-full h-full object-cover"
        loading="lazy"
        onError={() => setFailed(true)}
      />
    );
  }

  return (
    <div className="w-full h-full bg-black flex flex-col items-center justify-center gap-1 text-white leading-none">
      <Rewind size={16} fill="white" strokeWidth={0} />
      {year && (
        <span className="text-[15px] font-black tracking-tight">{year}</span>
      )}
    </div>
  );
}
