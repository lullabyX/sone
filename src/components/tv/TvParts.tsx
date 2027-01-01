import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useAtomValue } from "jotai";
import {
  Check,
  ChevronRight,
  Compass,
  FolderOpen,
  Heart,
  MoreHorizontal,
} from "lucide-react";
import TidalImage from "../TidalImage";
import { currentTrackAtom, isPlayingAtom } from "../../atoms/playback";
import { formatTime } from "../../lib/format";
import { isLocalTrack } from "../../lib/localTracks";
import { isTrackUnavailable } from "../../lib/trackAvailability";
import { isContentBlocked } from "../../lib/contentFilter";
import { useContentPrefs } from "../../hooks/useContentPrefs";
import type { Track } from "../../types";
import { getTidalImageUrl } from "../../types";
import { getTrackArtistDisplay, trackCoverId } from "../../utils/itemHelpers";
import { type TvNav, useTvNav } from "./TvNavContext";
import { entryState, type TvEntry, type TvView } from "./tvItems";
import { tvMenuRef, type TvMenuItem, type TvMenuSpec } from "./tvMenu";
import { armMarquee } from "./tvMarquee";
import { useTvLike } from "./useTvLike";

const BADGE =
  "inline-block px-[0.25rem] rounded-[0.15rem] bg-th-button text-[0.75rem] font-bold leading-[0.66rem]";

/** Its own component, so only AI cards and rows subscribe to the language. */
function AiBadge({ className = "" }: { className?: string }) {
  const { t } = useTranslation();
  return (
    <span title={t("aiGenerated")} className={`${className} ${BADGE}`}>
      {t("ai")}
    </span>
  );
}

/** A one-line title, cut off with an ellipsis at rest; scrolls to its end
 *  while its item is focused once `armMarquee` finds it overflowing. */
function TvMarquee({
  className,
  children,
}: {
  className: string;
  children: ReactNode;
}) {
  return (
    <span className={`tv-marquee ${className}`}>
      <span>{children}</span>
    </span>
  );
}

function TvCard({
  entry,
  onSelect,
  wide,
  menu,
  showExplicit,
  index,
  autoFocus,
  fill,
}: {
  entry: TvEntry;
  onSelect: () => void;
  wide?: boolean;
  /** Takes its grid column's width instead of the row card's fixed one. */
  fill?: boolean;
  /** Action menu, opened by holding Enter or the Menu key. */
  menu?: () => TvMenuSpec;
  /** Badge explicit media, where the desktop's cards do. */
  showExplicit?: boolean;
  /** Position in a list that grows as focus nears its end (`data-tv-index`). */
  index?: number;
  autoFocus?: boolean;
}) {
  const { dimmed, explicitBadge, aiBadge } = entryState(
    entry,
    useContentPrefs(),
    { showExplicit },
  );
  // A page link without artwork carries its name on the tile itself.
  const textTile = !entry.image && entry.icon === "link";
  return (
    <button
      data-tv-focusable
      data-tv-has-menu={menu ? true : undefined}
      data-tv-dimmed={dimmed || undefined}
      data-tv-index={index}
      data-tv-autofocus={autoFocus || undefined}
      ref={menu ? tvMenuRef(menu) : undefined}
      onClick={onSelect}
      onFocus={(e) => armMarquee(e.currentTarget)}
      className={`tv-card shrink-0 text-left ${fill ? "w-full" : wide ? "w-[15rem]" : "w-[9.5rem]"}${
        dimmed ? " opacity-50" : ""
      }`}
    >
      <div
        className={`tv-card-art overflow-hidden bg-th-surface ${
          entry.round ? "rounded-full" : "rounded-[0.6rem]"
        } ${wide ? "aspect-[11/8]" : textTile ? "aspect-[3/2]" : "aspect-square"}`}
      >
        {!entry.image && entry.icon === "heart" ? (
          <div className="w-full h-full flex items-center justify-center bg-gradient-to-br from-th-accent to-th-surface">
            <Heart className="w-[38%] h-[38%] text-white" fill="currentColor" />
          </div>
        ) : textTile ? (
          <div className="w-full h-full flex flex-col justify-end p-[0.8rem] bg-gradient-to-br from-th-accent/70 to-th-surface">
            <Compass className="w-[1.4rem] h-[1.4rem] text-white/80 mb-auto" />
            <span className="text-[0.95rem] font-extrabold leading-tight text-white line-clamp-3">
              {entry.title}
            </span>
          </div>
        ) : !entry.image && entry.icon === "folder" ? (
          <div className="w-full h-full flex items-center justify-center bg-th-surface-hover">
            <FolderOpen className="w-[34%] h-[34%] text-th-text-faint" />
          </div>
        ) : entry.icon === "more" ? (
          <div className="w-full h-full flex flex-col items-center justify-center gap-[0.5rem] bg-th-surface text-th-text-secondary">
            <ChevronRight className="w-[2.4rem] h-[2.4rem]" />
          </div>
        ) : (
          <TidalImage
            src={entry.image || undefined}
            alt={entry.title}
            type={entry.round ? "artist" : "album"}
            className="w-full h-full"
          />
        )}
      </div>
      {!textTile && (
        <div
          className={`mt-[0.6rem] px-[0.15rem] ${entry.round ? "text-center" : ""}`}
        >
          {entry.eyebrow && (
            <div className="text-[0.75rem] font-bold uppercase tracking-wide text-th-accent truncate">
              {entry.eyebrow}
            </div>
          )}
          <div
            className={`flex items-center gap-[0.4rem] min-w-0 ${
              entry.round ? "justify-center" : ""
            }`}
          >
            <TvMarquee className="min-w-0 text-[0.8rem] font-semibold text-th-text-primary">
              {entry.title}
            </TvMarquee>
            {explicitBadge && <span className={`shrink-0 ${BADGE}`}>E</span>}
            {aiBadge && <AiBadge className="shrink-0" />}
          </div>
          {entry.subtitle && (
            <div className="text-[0.75rem] text-th-text-muted truncate">
              {entry.subtitle}
            </div>
          )}
        </div>
      )}
    </button>
  );
}

/** The action menu of a card: a track's, or a media item's. */
function cardMenu(
  nav: TvNav,
  entry: TvEntry,
  menuContext?: { folderId?: string },
): (() => TvMenuSpec) | undefined {
  const action = entry.action;
  if (action.kind === "playTrack") return () => nav.trackMenu(action.track);
  const media = entry.media;
  return media ? () => nav.mediaMenu(media, false, menuContext) : undefined;
}

/** A compact tile (small art + one-line title) for Home's quick access. */
export function TvTile({
  entry,
  onSelect,
  autoFocus,
}: {
  entry: TvEntry;
  onSelect: () => void;
  autoFocus?: boolean;
}) {
  const nav = useTvNav();
  const { dimmed, explicitBadge, aiBadge } = entryState(
    entry,
    useContentPrefs(),
  );
  const menu = cardMenu(nav, entry);
  return (
    <button
      data-tv-focusable
      data-tv-autofocus={autoFocus || undefined}
      data-tv-has-menu={menu ? true : undefined}
      data-tv-dimmed={dimmed || undefined}
      ref={menu ? tvMenuRef(menu) : undefined}
      onClick={onSelect}
      onFocus={(e) => armMarquee(e.currentTarget)}
      className={`tv-card min-w-0 text-left${dimmed ? " opacity-50" : ""}`}
    >
      <div className="tv-card-art flex items-center gap-[0.8rem] h-[3.6rem] overflow-hidden rounded-[0.5rem] bg-th-surface pr-[0.8rem]">
        <div className="w-[3.6rem] h-[3.6rem] shrink-0 overflow-hidden">
          {!entry.image && entry.icon === "heart" ? (
            <div className="w-full h-full flex items-center justify-center bg-gradient-to-br from-th-accent to-th-surface">
              <Heart
                className="w-[40%] h-[40%] text-white"
                fill="currentColor"
              />
            </div>
          ) : (
            <TidalImage
              src={entry.image || undefined}
              alt={entry.title}
              type={entry.round ? "artist" : "album"}
              className="w-full h-full"
            />
          )}
        </div>
        <TvMarquee className="min-w-0 text-[0.8rem] font-semibold text-th-text-primary">
          {entry.title}
        </TvMarquee>
        {explicitBadge && <span className={`shrink-0 ${BADGE}`}>E</span>}
        {aiBadge && <AiBadge className="shrink-0" />}
      </div>
    </button>
  );
}

/** Every entry as a wrapping grid of cards (a "View all" page, a list of
 *  genres). The grid remembers the card it was left on. */
export function TvGrid({
  entries,
  queueTracks,
  queueId,
  queueType,
  name,
  showExplicit,
  menuContext,
  autoFocusFirst,
  onActivate,
}: {
  entries: TvEntry[];
  queueTracks?: Track[];
  queueId: string;
  /** The playback source type of the queue a track card starts. */
  queueType?: string;
  name: string;
  showExplicit?: boolean;
  /** Where the cards are listed, passed to their media menus. */
  menuContext?: { folderId?: string };
  /** The screen's initial focus goes to the first card, not to buttons
   *  above the grid. */
  autoFocusFirst?: boolean;
  /** Runs before a card is opened or played. */
  onActivate?: () => void;
}) {
  const nav = useTvNav();
  const wide = entries.every((e) => e.key.startsWith("promo:"));
  return (
    // Columns stretch to fill the width, at least a row card's size each.
    <div
      data-tv-remember
      className="grid gap-x-[1.1rem] gap-y-[1.4rem] px-[3rem] py-[0.8rem]"
      style={{
        gridTemplateColumns: `repeat(auto-fill, minmax(${wide ? "15rem" : "9.5rem"}, 1fr))`,
      }}
    >
      {entries.map((entry, i) => (
        <TvCard
          key={entry.key}
          index={i}
          autoFocus={autoFocusFirst && i === 0}
          entry={entry}
          wide={wide}
          fill
          menu={cardMenu(nav, entry, menuContext)}
          showExplicit={showExplicit}
          onSelect={() => {
            onActivate?.();
            nav.run(entry.action, {
              tracks: queueTracks ?? [],
              name,
              id: queueId,
              type: queueType,
            });
          }}
        />
      ))}
    </div>
  );
}

/** A titled, horizontally scrolling row of cards. Remembers the card it was
 *  left on, so moving up and back down returns to it. */
export function TvRow({
  title,
  entries,
  queueTracks,
  queueId,
  queueType,
  queueName,
  viewAll,
  showExplicit,
  menuContext,
  onActivate,
}: {
  title: string;
  entries: TvEntry[];
  queueTracks?: Track[];
  queueId?: string;
  /** The playback source of the queue a track card starts; its name
   *  defaults to the row's title. */
  queueType?: string;
  queueName?: string;
  /** Where a "View all" card at the end of the row leads. */
  viewAll?: TvView;
  showExplicit?: boolean;
  /** Where the cards are listed (the playlist folder), for their menus. */
  menuContext?: { folderId?: string };
  /** Runs before a card (or "View all") is opened or played. */
  onActivate?: () => void;
}) {
  const { t } = useTranslation();
  const nav = useTvNav();
  if (entries.length === 0) return null;
  const wide = entries.every((e) => e.key.startsWith("promo:"));
  const shown: TvEntry[] = viewAll
    ? [
        ...entries,
        {
          key: "view-all",
          title: t("viewAll"),
          subtitle: "",
          image: "",
          icon: "more",
          action: { kind: "open", view: viewAll },
        },
      ]
    : entries;
  return (
    <section className="mb-[1.2rem]">
      <h2 className="text-[1.05rem] font-bold text-th-text-primary mb-[0.2rem] px-[3rem]">
        {title}
      </h2>
      <div
        data-tv-remember
        className="tv-row flex gap-[1.1rem] overflow-x-auto px-[3rem] py-[0.8rem]"
      >
        {shown.map((entry) => (
          <TvCard
            key={entry.key}
            entry={entry}
            wide={wide}
            menu={cardMenu(nav, entry, menuContext)}
            showExplicit={showExplicit}
            onSelect={() => {
              onActivate?.();
              nav.run(entry.action, {
                tracks: queueTracks ?? [],
                name: queueName ?? title,
                id: queueId,
                type: queueType,
              });
            }}
          />
        ))}
      </div>
    </section>
  );
}

export function TvButton({
  icon,
  label,
  onClick,
  primary,
  active,
  autoFocus,
  title,
  control,
}: {
  icon?: ReactNode;
  label?: string;
  onClick: () => void;
  primary?: boolean;
  active?: boolean;
  autoFocus?: boolean;
  title?: string;
  /** Name code finds the button by (`data-control`). */
  control?: string;
}) {
  return (
    <button
      data-tv-focusable
      data-control={control}
      data-tv-autofocus={autoFocus || undefined}
      onClick={onClick}
      title={title ?? label}
      aria-label={title ?? label}
      className={`tv-button inline-flex items-center justify-center gap-[0.5rem] rounded-full font-semibold text-[0.8rem] ${
        label ? "px-[1.3rem] h-[2.6rem]" : "w-[2.6rem] h-[2.6rem]"
      } ${
        primary
          ? "bg-th-accent text-th-on-accent"
          : active
            ? "bg-th-button text-th-accent"
            : "bg-th-button text-th-text-primary"
      }`}
    >
      {icon}
      {label && <span>{label}</span>}
    </button>
  );
}

/** The bouncing bars the desktop shows on the playing track (same
 *  transform-only animation, so it stays cheap to draw); still while paused. */
function PlayingBars({ playing }: { playing: boolean }) {
  return (
    <span className="inline-flex items-end justify-end gap-[0.12rem] h-[0.9rem]">
      {[0, 0.2, 0.4].map((delay) => (
        <span
          key={delay}
          className={`w-[0.14rem] h-full rounded-full bg-th-accent ${
            playing ? "playing-bar" : "scale-y-50"
          }`}
          style={playing ? { animationDelay: `${delay}s` } : undefined}
        />
      ))}
    </span>
  );
}

export function TvTrackRow({
  track,
  index,
  showCover,
  entry,
  menuExtra,
  rowId,
  position,
  number,
  blockedNoMenu,
  selected,
  carried,
  menu: menuOverride,
  onSelect,
}: {
  track: Track;
  index: number;
  showCover?: boolean;
  /** Where focus lands when the list is entered for the first time. */
  entry?: boolean;
  /** Extra action-menu entries for where the row is listed. */
  menuExtra?: TvMenuItem[];
  /** Finds the row again after the list changes (`data-tv-row-id`). */
  rowId?: string;
  /** Position in the whole list (`data-tv-index`); defaults to `index`. */
  position?: number;
  /** The number shown; defaults to `index + 1`. */
  number?: number;
  /** A row filtered out by the content settings gets no action menu
   *  (the desktop track lists' rule; Now Playing rows keep theirs). */
  blockedNoMenu?: boolean;
  /** Ticked in a selection: a check in place of the number. */
  selected?: boolean;
  /** Being moved to a new spot ("Move to a spot…"). */
  carried?: boolean;
  /** Replaces the row's own menu (a selection's actions), blocked or not. */
  menu?: () => TvMenuSpec;
  onSelect: () => void;
}) {
  const { t } = useTranslation(["common", "menus"]);
  const nav = useTvNav();
  const current = useAtomValue(currentTrackAtom);
  const playing = useAtomValue(isPlayingAtom);
  const isCurrent = current?.id === track.id;
  const contentPrefs = useContentPrefs();
  // Greyed like the desktop rows: unplayable here, or filtered out by the
  // explicit / AI content settings.
  const blocked = isContentBlocked(track, contentPrefs);
  const unavailable = isTrackUnavailable(track) || blocked;
  const hasMenu = !!menuOverride || !(blockedNoMenu && blocked);
  const menu = menuOverride ?? (() => nav.trackMenu(track, menuExtra));
  return (
    <div
      className={`tv-track-row flex items-center gap-[0.4rem]${
        carried
          ? " rounded-[0.6rem] bg-th-accent/20"
          : selected
            ? " rounded-[0.6rem] bg-th-accent/10"
            : ""
      }`}
      data-selected={selected || undefined}
      data-carried={carried || undefined}
      data-tv-row-id={rowId}
      data-tv-index={position ?? index}
    >
      <button
        data-tv-focusable
        data-tv-has-menu={hasMenu || undefined}
        data-tv-default={entry || undefined}
        ref={hasMenu ? tvMenuRef(menu) : undefined}
        onClick={onSelect}
        onFocus={(e) => armMarquee(e.currentTarget)}
        className={`tv-track flex-1 min-w-0 flex items-center gap-[1rem] px-[1rem] py-[0.45rem] rounded-[0.6rem] text-left ${
          unavailable ? "opacity-40" : ""
        }`}
      >
        <span className="w-[1.6rem] shrink-0 text-right text-[0.75rem] text-th-text-muted tabular-nums">
          {selected ? (
            <span
              aria-label={t("menus:selection.rowSelected")}
              className="inline-flex items-center justify-center w-[1.1rem] h-[1.1rem] rounded-[0.25rem] bg-th-accent text-black align-middle"
            >
              <Check className="w-[0.8rem] h-[0.8rem]" strokeWidth={3} />
            </span>
          ) : isCurrent ? (
            <PlayingBars playing={playing} />
          ) : (
            (number ?? index + 1)
          )}
        </span>
        {showCover && (
          <TidalImage
            src={getTidalImageUrl(trackCoverId(track), 160) || undefined}
            alt=""
            className="w-[2.4rem] h-[2.4rem] rounded-[0.3rem] overflow-hidden shrink-0"
          />
        )}
        <span className="flex-1 min-w-0">
          <TvMarquee
            className={`text-[0.8rem] font-semibold ${
              isCurrent ? "text-th-accent" : "text-th-text-primary"
            }`}
          >
            {track.title}
            {track.version && (
              <span className="text-th-text-muted font-normal">
                {" "}
                ({track.version})
              </span>
            )}
          </TvMarquee>
          <span className="block truncate text-[0.75rem] text-th-text-muted">
            {track.explicit && (
              <span className={`mr-[0.4rem] ${BADGE}`}>E</span>
            )}
            {track.ai && <AiBadge className="mr-[0.4rem]" />}
            {getTrackArtistDisplay(track)}
          </span>
        </span>
        <span className="shrink-0 text-[0.75rem] text-th-text-muted tabular-nums">
          {track.duration ? formatTime(track.duration) : ""}
        </span>
      </button>
      {isLocalTrack(track) ? (
        <span aria-hidden className="shrink-0 w-[2.4rem]" />
      ) : (
        <RowLike track={track} />
      )}
      {hasMenu ? (
        <button
          data-tv-focusable
          aria-label={t("moreOptions")}
          title={t("moreOptions")}
          onClick={() => nav.openMenu(menu())}
          className="tv-track shrink-0 w-[2.4rem] h-[2.4rem] flex items-center justify-center rounded-full text-th-text-muted"
        >
          <MoreHorizontal className="w-[1.2rem] h-[1.2rem]" />
        </button>
      ) : (
        <span aria-hidden className="shrink-0 w-[2.4rem]" />
      )}
    </div>
  );
}

/** A track row's heart: adds it to Loved Tracks (a video to the collection)
 *  or takes it out. */
function RowLike({ track }: { track: Track }) {
  const { liked, label, toggle } = useTvLike(track);
  return (
    <button
      data-tv-focusable
      aria-label={label}
      title={label}
      aria-pressed={liked}
      onClick={toggle}
      className={`tv-track shrink-0 w-[2.4rem] h-[2.4rem] flex items-center justify-center rounded-full ${
        liked ? "text-th-accent" : "text-th-text-muted"
      }`}
    >
      <Heart
        className="w-[1.1rem] h-[1.1rem]"
        fill={liked ? "currentColor" : "none"}
      />
    </button>
  );
}

/** `screen`: a whole screen is loading, so the spinner is larger and sits in
 *  the middle of the screen rather than at the top of its block. */
export function TvSpinner({ screen }: { screen?: boolean }) {
  if (screen) {
    return (
      <div className="pointer-events-none absolute inset-0 flex items-center justify-center">
        <div className="h-[3.6rem] w-[3.6rem] animate-spin rounded-full border-[0.28rem] border-th-accent border-t-transparent" />
      </div>
    );
  }
  return (
    <div className="flex h-full w-full items-center justify-center py-[4rem]">
      <div className="h-[2.4rem] w-[2.4rem] animate-spin rounded-full border-[0.2rem] border-th-accent border-t-transparent" />
    </div>
  );
}

/** `busy`: asking again. A spinner stands in for the message, and Try again
 *  stays (inert) so the focus on it is not dropped. */
export function TvError({
  message,
  onRetry,
  busy,
}: {
  message: string;
  onRetry: () => void;
  busy?: boolean;
}) {
  const { t } = useTranslation("tv");
  return (
    <div className="flex flex-col items-center justify-center gap-[1rem] py-[4rem] text-center px-[3rem]">
      {busy ? (
        <div
          role="status"
          aria-label={t("tryingAgain")}
          className="h-[1.6rem] w-[1.6rem] animate-spin rounded-full border-[0.18rem] border-th-accent border-t-transparent"
        />
      ) : (
        <p className="max-w-full wrap-anywhere text-[0.9rem] text-th-text-secondary">
          {message}
        </p>
      )}
      <div className={busy ? "opacity-50" : undefined}>
        <TvButton
          label={t("tryAgain")}
          onClick={busy ? () => {} : onRetry}
          autoFocus
        />
      </div>
    </div>
  );
}

/** Big cover + title block shared by the album, playlist, mix and artist
 *  screens. */
export function TvHeader({
  image,
  round,
  kicker,
  title,
  subtitle,
  children,
  menu,
}: {
  image?: string;
  round?: boolean;
  kicker?: string;
  title: string;
  subtitle?: string;
  children?: ReactNode;
  /** The page's action menu, opened by the Menu key on its buttons. */
  menu?: () => TvMenuSpec;
}) {
  return (
    <div
      data-tv-has-menu={menu ? true : undefined}
      ref={menu ? tvMenuRef(menu) : undefined}
      className="flex items-end gap-[2rem] px-[3rem] pt-[2.5rem] pb-[1.5rem]"
    >
      <div
        className={`w-[12rem] h-[12rem] shrink-0 overflow-hidden bg-th-surface shadow-2xl ${
          round ? "rounded-full" : "rounded-[0.8rem]"
        }`}
      >
        <TidalImage
          src={image || undefined}
          alt={title}
          type={round ? "artist" : "album"}
          className="w-full h-full"
        />
      </div>
      <div className="min-w-0 flex-1">
        {kicker && (
          <p className="text-[0.75rem] font-bold uppercase tracking-[0.15em] text-th-text-muted">
            {kicker}
          </p>
        )}
        <h1 className="text-[2.2rem] font-extrabold leading-tight text-th-text-primary line-clamp-2">
          {title}
        </h1>
        {subtitle && (
          <p className="mt-[0.3rem] text-[0.85rem] text-th-text-secondary truncate">
            {subtitle}
          </p>
        )}
        {children && (
          <div className="mt-[1.2rem] flex flex-wrap gap-[0.8rem]">
            {children}
          </div>
        )}
      </div>
    </div>
  );
}
