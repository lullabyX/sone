import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Play, User, Music, Heart, MoreHorizontal, X } from "lucide-react";
import { getTidalImageUrl } from "../types";
import {
  getItemImage,
  getItemTitle,
  getItemSubtitle,
} from "../utils/itemHelpers";
import ExplicitBadge from "./ExplicitBadge";
import AiBadge from "./AiBadge";
import { useContentPrefs } from "../hooks/useContentPrefs";

interface MediaCardProps {
  item: any;
  onClick: () => void;
  onContextMenu?: (e: React.MouseEvent) => void;
  onPlay?: (e: React.MouseEvent) => void;
  onMoreClick?: (e: React.MouseEvent) => void;
  isFavorited?: boolean;
  onFavoriteToggle?: (e: React.MouseEvent) => void;
  showFavorite?: boolean;
  isArtist?: boolean;
  /** Thumbnail aspect — "square" (default), "video" (16:9), or "promo" (a bit taller, for Featured cards). */
  aspect?: "square" | "video" | "promo";
  showPlayButton?: boolean;
  /** Show an explicit badge beside the title when `item.explicit` is set.
   *  Off by default: badges are otherwise a list-row convention here, and most
   *  card surfaces (favorites, library) deliberately go without. */
  showExplicit?: boolean;
  /** Card width class — defaults to full-width (grid-controlled). Use "card-scroll-item" for horizontal scroll rows. */
  widthClass?: string;
  /** Pass current user ID to show "By You" for own playlists */
  userId?: number;
  /** Override the displayed title */
  titleOverride?: string;
  /** Override the displayed subtitle */
  subtitleOverride?: string;
  /** Small accent-colored label above the title (e.g. Featured "MIRA"). */
  eyebrow?: string;
  /** Custom image element to render instead of the default img/fallback */
  imageOverride?: React.ReactNode;
  /** Shows a × in the top-right corner on hover; `removeLabel` is its tooltip. */
  onRemove?: (e: React.MouseEvent) => void;
  removeLabel?: string;
}

export default function MediaCard({
  item,
  onClick,
  onContextMenu,
  onPlay,
  onMoreClick,
  isFavorited,
  onFavoriteToggle,
  showFavorite = true,
  isArtist = false,
  aspect = "square",
  showPlayButton = true,
  showExplicit = false,
  widthClass,
  userId,
  titleOverride,
  subtitleOverride,
  eyebrow,
  imageOverride,
  onRemove,
  removeLabel,
}: MediaCardProps) {
  const { t } = useTranslation("browse");
  const isVideo = aspect === "video";
  const aspectClass =
    aspect === "video"
      ? "aspect-video"
      : aspect === "promo"
        ? "aspect-[11/8]"
        : "aspect-square";
  // Hover zoom by layout, centred: vertical margin percentages resolve
  // against the width, so they're scaled by the box's aspect ratio.
  const zoomMargin =
    aspect === "video"
      ? "group-hover:-mx-[2.5%] group-hover:-my-[1.40625%]"
      : aspect === "promo"
        ? "group-hover:-mx-[2.5%] group-hover:-my-[1.8182%]"
        : "group-hover:-m-[2.5%]";
  const image = isVideo ? getTidalImageUrl(item.imageId, 640) : getItemImage(item);
  const title = titleOverride || getItemTitle(item);
  const subtitle = subtitleOverride ?? getItemSubtitle(item, userId);
  const { allowAi } = useContentPrefs();
  const restricted = !allowAi && item?.ai === true;
  const [hot, setHot] = useState(false);

  return (
    <div
      onClick={onClick}
      onContextMenu={onContextMenu}
      onMouseEnter={() => setHot(true)}
      onMouseLeave={() => setHot(false)}
      onFocus={() => setHot(true)}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null))
          setHot(false);
      }}
      className={`relative p-3 bg-th-elevated hover:bg-th-surface-hover rounded-lg cursor-pointer group transition-[background-color] duration-300 ${
        widthClass ?? ""
      }${restricted ? " opacity-50" : ""}`}
    >
      {/* Image */}
      <div
        className={`w-full ${aspectClass} mb-3 relative overflow-hidden ring-1 ring-th-card-edge bg-th-surface-hover ${
          isArtist ? "rounded-full" : "rounded-md"
        }`}
      >
        {imageOverride ? (
          imageOverride
        ) : image ? (
          <img
            src={image}
            alt={title}
            className={`w-full max-w-none h-full object-cover transition-[width,height,margin] duration-500 ease-out group-hover:w-[105%] group-hover:h-[105%] ${zoomMargin}`}
            loading="lazy"
            onError={(e) => {
              (e.target as HTMLImageElement).style.display = "none";
            }}
          />
        ) : (
          <div className="w-full h-full flex items-center justify-center bg-gradient-to-br from-th-button to-th-surface">
            {isArtist ? (
              <User size={40} className="text-th-text-faint" />
            ) : (
              <Music size={40} className="text-th-text-faint" />
            )}
          </div>
        )}
        {showPlayButton && (
          <>
            {isArtist ? (
              /* Artist: dark overlay on hover + centered play button */
              <>
                <div className="absolute inset-0 rounded-full bg-black/20 opacity-0 group-hover:opacity-100 transition-opacity duration-300" />
                <button
                  onClick={(e) => {
                    e.stopPropagation();
                    if (restricted) return;
                    if (onPlay) onPlay(e);
                    else onClick();
                  }}
                  className="absolute top-1/2 left-1/2 -translate-x-1/2 -translate-y-1/2 w-12 h-12 rounded-full flex items-center justify-center opacity-0 group-hover:opacity-100 transition-all duration-300 cursor-pointer"
                >
                  <Play
                    size={28}
                    fill="white"
                    className="text-white ml-0.5 transition-transform duration-200 hover:scale-110"
                  />
                </button>
              </>
            ) : (
              <>
                <div className="absolute inset-0 bg-black/20 opacity-0 group-hover:opacity-100 transition-opacity duration-300" />
                {/* Play button — bottom-left */}
                <button
                  onClick={(e) => {
                    e.stopPropagation();
                    if (restricted) return;
                    if (onPlay) onPlay(e);
                    else onClick();
                  }}
                  aria-label={t("playItem", { title })}
                  className="absolute bottom-2 left-2 w-10 h-10 bg-th-accent rounded-full flex items-center justify-center shadow-xl opacity-0 group-hover:opacity-100 translate-y-2 group-hover:translate-y-0 transition-all duration-300 ease-out hover:brightness-110 hover:scale-110 hover:shadow-2xl"
                >
                  <Play
                    size={20}
                    fill="currentColor"
                    className="text-th-on-accent ml-0.5"
                  />
                </button>
              </>
            )}
            {/* Right side icons — non-artist only */}
            {!isArtist && hot && (showFavorite || onMoreClick) && (
              <div className="absolute bottom-2 right-2 flex items-center gap-1 animate-fadeIn [animation-duration:300ms]!">
                {onMoreClick && (
                  <button
                    onClick={(e) => {
                      e.stopPropagation();
                      onMoreClick(e);
                    }}
                    className="w-8 h-8 rounded-full bg-black/50 backdrop-blur-sm flex items-center justify-center hover:bg-black/70 transition-colors"
                  >
                    <MoreHorizontal size={16} className="text-white" />
                  </button>
                )}
                {showFavorite && (
                  <button
                    onClick={(e) => {
                      e.stopPropagation();
                      if (onFavoriteToggle) onFavoriteToggle(e);
                    }}
                    className="w-8 h-8 rounded-full bg-black/50 backdrop-blur-sm flex items-center justify-center hover:bg-black/70 transition-colors"
                  >
                    <Heart
                      size={16}
                      className={isFavorited ? "text-th-accent" : "text-white"}
                      fill={isFavorited ? "currentColor" : "none"}
                      strokeWidth={isFavorited ? 0 : 2}
                    />
                  </button>
                )}
              </div>
            )}
          </>
        )}
      </div>
      {onRemove && hot && (
        <button
          onClick={(e) => {
            e.stopPropagation();
            onRemove(e);
          }}
          aria-label={removeLabel}
          title={removeLabel}
          className="absolute top-4 right-4 z-10 w-7 h-7 rounded-full bg-black/50 backdrop-blur-sm flex items-center justify-center hover:bg-black/70 transition-colors animate-fadeIn [animation-duration:300ms]!"
        >
          <X size={16} className="text-white" />
        </button>
      )}
      {/* Eyebrow (e.g. Featured "MIRA") */}
      {eyebrow && (
        <p className="text-[11px] font-bold text-th-accent uppercase tracking-wide truncate mb-0.5">
          {eyebrow}
        </p>
      )}
      {/* Title */}
      {(showExplicit && item.explicit) || item.ai === true ? (
        <div
          className={`flex items-center gap-1.5 min-w-0 mb-1 ${
            isArtist ? "justify-center" : ""
          }`}
        >
          <h4 className="font-bold text-[14px] text-th-text-primary truncate">
            {title}
          </h4>
          {showExplicit && item.explicit && <ExplicitBadge />}
          {item.ai === true && <AiBadge />}
        </div>
      ) : (
        <h4
          className={`font-bold text-[14px] text-th-text-primary truncate mb-1 ${
            isArtist ? "text-center" : ""
          }`}
        >
          {title}
        </h4>
      )}
      {/* Subtitle */}
      {subtitle && (
        <p
          className={`text-[12px] text-th-text-muted line-clamp-2 ${
            isArtist ? "text-center" : ""
          }`}
        >
          {subtitle}
        </p>
      )}
    </div>
  );
}
