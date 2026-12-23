import { useRef } from "react";
import { useTranslation } from "react-i18next";
import { Camera } from "lucide-react";
import { getTidalImageUrl } from "../types";
import TidalImage from "./TidalImage";

interface PlaylistCoverFieldProps {
  /** The cover the playlist has now. */
  image?: string;
  /** A cropped JPEG (base64) to save, null to save the automatic cover,
   *  undefined to leave the cover as it is. */
  pick: string | null | undefined;
  canRemove: boolean;
  disabled: boolean;
  onFile: (file: File) => void;
  onRemove: () => void;
}

export default function PlaylistCoverField({
  image,
  pick,
  canRemove,
  disabled,
  onFile,
  onRemove,
}: PlaylistCoverFieldProps) {
  const { t } = useTranslation(["menus", "common"]);
  const inputRef = useRef<HTMLInputElement>(null);
  const choose = () => inputRef.current?.click();

  return (
    <div className="w-44 shrink-0">
      <input
        ref={inputRef}
        type="file"
        accept="image/*"
        aria-label={t("playlistCover.image")}
        className="hidden"
        onChange={(e) => {
          const file = e.target.files?.[0];
          e.target.value = "";
          if (file) onFile(file);
        }}
      />
      <button
        type="button"
        onClick={choose}
        disabled={disabled}
        aria-label={t("playlistCover.changeCover")}
        className="group relative block w-44 h-44 rounded-lg overflow-hidden bg-th-inset"
      >
        {pick === null ? (
          <span className="flex w-full h-full items-center justify-center px-4 text-[12px] text-th-text-muted">
            {t("playlistCover.automatic")}
          </span>
        ) : pick ? (
          <img
            src={`data:image/jpeg;base64,${pick}`}
            alt={t("playlistCover.new")}
            draggable={false}
            className="w-full h-full object-cover"
          />
        ) : (
          <TidalImage
            src={getTidalImageUrl(image, 320)}
            alt={t("playlistCover.current")}
            type="playlist"
            className="w-full h-full"
          />
        )}
        {!disabled && (
          <span className="absolute inset-0 flex flex-col items-center justify-center gap-1.5 bg-black/60 text-white text-[13px] font-semibold opacity-0 group-hover:opacity-100 group-focus-visible:opacity-100 transition-opacity">
            <Camera size={28} />
            {t("playlistCover.changeCover")}
          </span>
        )}
      </button>
      {canRemove && (
        <button
          type="button"
          onClick={onRemove}
          disabled={disabled}
          className="block mt-2 text-[13px] leading-5 text-th-error hover:underline disabled:opacity-40"
        >
          {t("common:remove")}
        </button>
      )}
    </div>
  );
}
