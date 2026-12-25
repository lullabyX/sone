import {
  useCallback,
  useContext,
  useEffect,
  useId,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { useAtom, useAtomValue, useStore } from "jotai";
import { useTranslation } from "react-i18next";
import {
  ArrowDown,
  ArrowUp,
  Cast,
  ChevronDown,
  ChevronRight,
  Heart,
  ListStart,
  ListX,
  Maximize2,
  Mic2,
  MoreHorizontal,
  Volume1,
  Volume2,
  VolumeX,
  Pause,
  Play,
  Repeat,
  Repeat1,
  Shuffle,
  SkipBack,
  SkipForward,
  Trash2,
  X,
} from "lucide-react";
import TidalImage from "../TidalImage";
import TidalVideoCover from "../TidalVideoCover";
import PlaySourceText from "../PlaySourceText";
import { invoke } from "@tauri-apps/api/core";
import TvBackdrop from "./TvBackdrop";
import {
  contextSourceAtom,
  currentTrackAtom,
  historyAtom,
  isPlayingAtom,
  manualQueueAtom,
  playbackSourceAtom,
  queueAtom,
  signalPathAtom,
  type SignalPath,
  repeatAtom,
  shuffleAtom,
  streamInfoAtom,
  volumeAtom,
} from "../../atoms/playback";
import { videoCoversAtom } from "../../atoms/ui";
import {
  currentVideoAtom,
  videoExpandedAtom,
  videoPlayingAtom,
} from "../../atoms/video";
import {
  tvLyricsAtom,
  tvNowPlayingTabAtom,
  tvVolumeOnTvAtom,
  type TvNowPlayingTab,
} from "../../atoms/tv";
import { useFavorites } from "../../hooks/useFavorites";
import { usePlaybackActions } from "../../hooks/usePlaybackActions";
import { useSuggestedTracks } from "../../hooks/useSuggestedTracks";
import { useTrackCredits } from "../../hooks/useTrackCredits";
import { useVideoPlayback } from "../../hooks/useVideoPlayback";
import { useVolumeLocked } from "../../hooks/useVolumeLocked";
import { formatTime } from "../../lib/format";
import { formatKhz, formatPercent } from "../../lib/localeFormat";
import { getInterpolatedPosition } from "../../lib/playbackPosition";
import {
  getTidalImageUrl,
  getTrackDisplayTitle,
  type Credit,
  type Track,
} from "../../types";
import {
  formatStreamQuality,
  getTrackArtistDisplay,
  shortReleaseDate,
  trackCoverId,
} from "../../utils/itemHelpers";
import { TvScreenContext, useTvInitialFocus, useTvNav } from "./TvNavContext";
import { focusElement, focusFirstIn } from "../../lib/spatialNav";
import { useToast } from "../../contexts/ToastContext";
import { TvButton, TvSpinner, TvTrackRow } from "./TvParts";
import {
  artistsMenu,
  TONE_DOT,
  tvMenuRef,
  type TvMenuItem,
  type TvMenuSpec,
} from "./tvMenu";
import { signalPathMenu, signalTone } from "./tvSignalPath";
import { moveInQueue, queueIndexOf } from "./tvQueue";
import { useTvPlayback } from "./useTvPlayback";
import { viewForSource } from "./tvItems";
import { TvLyricsPanel } from "./TvLyrics";
import { useTvLyrics } from "./useTvLyrics";
import { castMenu } from "./tvCastMenu";
import {
  castDevicesAtom,
  castTargetAtom,
  type CastDevice,
} from "../../atoms/cast";
import { useCastSwitch } from "../../hooks/useCastEvents";
import { useTvMiniVideo, useTvVideoAspect } from "./useTvMiniVideo";
import { TV_SEEK_STEP_S, TV_VOLUME_STEP } from "./tvKeys";
import { useTvMediaCommands } from "./useTvMediaCommands";
import { useTvProgressive } from "./useTvProgressive";
import { useTvGrowOnFocus } from "./useTvGrowOnFocus";
import { useTvKeepFocus } from "./useTvKeepFocus";

/** The playing video's element (the video player's, wherever it is shown). */
function videoElement(): HTMLVideoElement | null {
  return document.querySelector<HTMLVideoElement>("[role='dialog'] video");
}

/** Re-reads the playback position twice a second while the screen is
 *  shown: the audio player's interpolated one, or a video's from its own
 *  element. */
const POSITION_POLL_MS = 500;
/** The Signal path rail's refresh, the desktop dialog's heartbeat. */
const SIGNAL_PATH_REFRESH_MS = 2000;
/** How often the open "Play on" menu shows the scan and the switch. */
const CAST_MENU_REFRESH_MS = 500;
/** When the badge's path is read again after a track starts or resumes. */
const SIGNAL_PATH_SETTLE_MS = [800, 3000];

/** The badge's dot needs the DAC's and the mixer's actual rates, which are
 *  only known once the output runs and are otherwise read only when the
 *  Signal path is opened. While the badge is shown, read them again shortly
 *  after each track starts or playback resumes. */
function useSignalPathOnPlay(
  trackId: number | undefined,
  playing: boolean,
  shown: boolean,
) {
  const store = useStore();
  useEffect(() => {
    if (!shown || !playing || trackId === undefined) return;
    const timers = SIGNAL_PATH_SETTLE_MS.map((ms) =>
      window.setTimeout(() => {
        invoke<SignalPath>("refresh_signal_path")
          .then((sp) => store.set(signalPathAtom, sp))
          .catch(() => {});
      }, ms),
    );
    return () => timers.forEach((t) => window.clearTimeout(t));
  }, [trackId, playing, shown, store]);
}

function usePosition(video: boolean, active: boolean): number {
  const read = useCallback(
    () =>
      video ? (videoElement()?.currentTime ?? 0) : getInterpolatedPosition(),
    [video],
  );
  const [pos, setPos] = useState(read);
  const [wasActive, setWasActive] = useState(active);
  if (active !== wasActive) {
    setWasActive(active);
    if (active) setPos(read());
  }
  useEffect(() => {
    if (!active) return;
    const id = setInterval(() => setPos(read()), POSITION_POLL_MS);
    return () => clearInterval(id);
  }, [read, active]);
  return pos;
}

/** Volume bar: Left/Right change it in 5% steps, Enter mutes (once per
 *  press). While bit-perfect audio plays it shows the unscaled 100% the DAC
 *  gets, and a press only brings up the "Volume fixed" indicator; a video's
 *  volume stays adjustable. */
function VolumeControl() {
  const { t } = useTranslation();
  const volume = useAtomValue(volumeAtom);
  const locked = useVolumeLocked();
  const media = useTvMediaCommands();
  const level = locked ? 1 : volume;
  const pct = Math.round(level * 100);
  const Icon = level === 0 ? VolumeX : level < 0.5 ? Volume1 : Volume2;

  const toggleMute = () => media({ kind: "mute" });

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
      e.preventDefault();
      media({
        kind: "volume",
        by: e.key === "ArrowLeft" ? -TV_VOLUME_STEP : TV_VOLUME_STEP,
      });
    } else if (e.key === "Enter") {
      e.preventDefault();
      if (!e.repeat) toggleMute();
    }
  };

  return (
    <div
      data-tv-focusable
      tabIndex={0}
      role="slider"
      aria-label={t("volume")}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={pct}
      onKeyDown={onKeyDown}
      onClick={toggleMute}
      className="tv-progress inline-flex items-center gap-[0.6rem] h-[2.6rem] px-[0.9rem] rounded-full bg-th-button outline-none"
    >
      <Icon className="w-[1.1rem] h-[1.1rem] text-th-text-primary shrink-0" />
      <span className="relative w-[7rem] h-[0.3rem] rounded-full bg-th-slider-track">
        <span
          className="absolute inset-y-0 left-0 rounded-full bg-th-accent"
          style={{ width: `${pct}%` }}
        />
      </span>
      <span className="min-w-[2.2rem] whitespace-nowrap text-right text-[0.75rem] text-th-text-secondary tabular-nums">
        {formatPercent(pct)}
      </span>
    </div>
  );
}

/** How long after the last Left/Right press the seek is actually sent. */
const SEEK_SETTLE_MS = 350;
/** How long the target keeps showing after the seek, while the playback
 *  position catches up, so the bar does not snap back and forth. */
const SEEK_HOLD_MS = 700;

/** The playing video's length from its element, 0 until it is known. */
function useVideoDuration(video: boolean, active: boolean): number {
  const read = useCallback(() => {
    const d = video ? videoElement()?.duration : undefined;
    return d && Number.isFinite(d) ? d : 0;
  }, [video]);
  const [length, setLength] = useState(read);
  useEffect(() => {
    if (!video || !active) return;
    const id = setInterval(() => setLength(read()), POSITION_POLL_MS);
    return () => clearInterval(id);
  }, [read, video, active]);
  return length;
}

function Progress({
  label,
  duration: listed,
  video,
}: {
  /** Passed in, as this renders twice a second. */
  label: string;
  duration: number;
  /** A video: position, play state and seeking go through its element. */
  video: boolean;
}) {
  const { active } = useContext(TvScreenContext);
  // A video's own length wins: some arrive without one listed, which left
  // the bar at the start and seeking ignored.
  const own = useVideoDuration(video, active);
  const duration = video && own > 0 ? own : listed;
  const live = Math.min(usePosition(video, active), duration || Infinity);
  const audioPlaying = useAtomValue(isPlayingAtom);
  const videoPlaying = useAtomValue(videoPlayingAtom);
  const isPlaying = video ? videoPlaying : audioPlaying;
  const { seekTo: seekAudio } = usePlaybackActions();
  const seekTo = async (secs: number) => {
    if (!video) return seekAudio(secs);
    const el = videoElement();
    if (el) el.currentTime = secs;
  };
  // While seeking with the remote the bar shows where it is going, and the
  // seek itself goes out once the presses stop: one smooth jump instead of a
  // thumb that bounces between each request and the real position.
  const [target, setTarget] = useState<number | null>(null);
  const targetRef = useRef<number | null>(null);
  const timers = useRef<number[]>([]);
  useEffect(
    () => () => timers.current.forEach((t) => window.clearTimeout(t)),
    [],
  );
  const position = target ?? live;
  const pct = duration > 0 ? (position / duration) * 100 : 0;

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (duration <= 0) return;
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    e.preventDefault();
    const delta = e.key === "ArrowLeft" ? -TV_SEEK_STEP_S : TV_SEEK_STEP_S;
    const next = Math.max(
      0,
      Math.min(duration - 1, (targetRef.current ?? live) + delta),
    );
    targetRef.current = next;
    setTarget(next);
    timers.current.forEach((t) => window.clearTimeout(t));
    timers.current = [
      window.setTimeout(() => {
        void seekTo(next).finally(() => {
          timers.current.push(
            window.setTimeout(() => {
              targetRef.current = null;
              setTarget(null);
            }, SEEK_HOLD_MS),
          );
        });
      }, SEEK_SETTLE_MS),
    ];
  };

  // Between position samples the bar glides instead of stepping.
  const glide =
    target === null && isPlaying
      ? `${POSITION_POLL_MS}ms linear`
      : "0ms linear";

  return (
    <div className="w-full">
      <div
        data-tv-focusable
        tabIndex={0}
        role="slider"
        aria-label={label}
        aria-valuemin={0}
        aria-valuemax={Math.round(duration)}
        aria-valuenow={Math.round(position)}
        onKeyDown={onKeyDown}
        className="tv-progress relative h-[0.35rem] w-full rounded-full bg-th-slider-track outline-none"
      >
        <div
          className="absolute inset-y-0 left-0 rounded-full bg-th-accent"
          style={{ width: `${pct}%`, transition: `width ${glide}` }}
        />
        <div
          className="tv-progress-thumb absolute top-1/2 h-[0.9rem] w-[0.9rem] -translate-x-1/2 -translate-y-1/2 rounded-full bg-th-text-primary opacity-0"
          style={{ left: `${pct}%`, transition: `left ${glide}` }}
        />
      </div>
      <div className="mt-[0.4rem] flex justify-between text-[0.75rem] text-th-text-muted tabular-nums">
        <span className={target !== null ? "text-th-text-primary" : ""}>
          {formatTime(position)}
        </span>
        <span>{duration > 0 ? formatTime(duration) : ""}</span>
      </div>
    </div>
  );
}

/** Back up to the player (Play/Pause) once the row just played has left
 *  the list or moved, instead of losing focus. A refused row keeps focus. */
function focusPlayerSoon(element: () => HTMLElement | null) {
  requestAnimationFrame(() => {
    const el = element();
    if (el) focusFirstIn(el);
  });
}

/** Focuses the queue row with this queue id; false when it is not shown. */
function focusQueueRow(list: HTMLElement | null, qid: string | undefined) {
  const row = qid
    ? list?.querySelector<HTMLElement>(
        `[data-tv-row-id="${qid}"] [data-tv-focusable]`,
      )
    : null;
  if (row) focusElement(row);
  return !!row;
}

/** Up next: the manual queue, then the rest of the source, rendered a
 *  chunk at a time as focus nears the end. Every action finds its track by
 *  queue id when it runs, so a queue that moved on while the menu was open
 *  never hits another track. */
function QueuePanel() {
  const { t } = useTranslation(["tv", "player"]);
  const store = useStore();
  const queue = useAtomValue(queueAtom);
  const manualQueue = useAtomValue(manualQueueAtom);
  const contextSource = useAtomValue(contextSourceAtom);
  const playbackSource = useAtomValue(playbackSourceAtom);
  const source = contextSource ?? playbackSource;
  const { removeFromQueue, clearQueue, setQueueTracks } = usePlaybackActions();
  const nav = useTvNav();
  const { playQueued, refuses } = useTvPlayback(nav.openNowPlaying);
  const { showToast } = useToast();
  const screen = useContext(TvScreenContext);
  const listRef = useRef<HTMLDivElement>(null);
  const total = manualQueue.length + queue.length;
  const win = useTvProgressive(total);
  useTvGrowOnFocus(listRef, win.shown, win.grow);
  const upNext = [...manualQueue, ...queue].slice(0, win.shown);
  const current = () => ({
    manual: store.get(manualQueueAtom),
    context: store.get(queueAtom),
  });
  // After a row leaves the list, focus the row that took its place (or the
  // Up next tab, when the list is empty).
  const refocusUpNext = (qid: string | undefined) =>
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        if (focusQueueRow(listRef.current, qid)) return;
        const tab = screen.element()?.querySelector<HTMLElement>(SELECTED_TAB);
        if (tab) focusElement(tab);
      }),
    );
  const move = (track: Track, to: "up" | "down" | "top") => {
    const { manual, context } = current();
    const r = moveInQueue(manual, context, track, to);
    if (!r) return;
    setQueueTracks(r.tracks, { reorder: true, manualCount: r.manualCount });
    // Moved down past the last shown row: show it before refocusing it.
    if (queueIndexOf(r.tracks, [], track) >= win.shown) win.grow();
    requestAnimationFrame(() => focusQueueRow(listRef.current, track._qid));
  };
  const remove = (track: Track) => {
    const { manual, context } = current();
    const at = queueIndexOf(manual, context, track);
    if (at < 0) return;
    const all = [...manual, ...context];
    const neighbour = all[at + 1] ?? all[at - 1];
    removeFromQueue(at);
    refocusUpNext(neighbour?._qid);
  };
  const queueMenu = (track: Track, i: number): TvMenuItem[] => [
    ...(i > 0
      ? [
          {
            label: t("queue.moveUp"),
            icon: ArrowUp,
            onSelect: () => move(track, "up"),
          },
        ]
      : []),
    ...(i < total - 1
      ? [
          {
            label: t("queue.moveDown"),
            icon: ArrowDown,
            onSelect: () => move(track, "down"),
          },
        ]
      : []),
    ...(i > 0
      ? [
          {
            label: t("queue.moveToTop"),
            icon: ListStart,
            onSelect: () => move(track, "top"),
          },
        ]
      : []),
    {
      label: t("queue.remove"),
      icon: ListX,
      onSelect: () => remove(track),
    },
    {
      label: t("queue.clear"),
      icon: Trash2,
      onSelect: () => {
        clearQueue();
        showToast(t("queue.cleared"));
        refocusUpNext(undefined);
      },
    },
  ];

  const row = (track: Track, i: number) => (
    <TvTrackRow
      key={track._qid ?? `${track.id}:${i}`}
      track={track}
      index={i}
      rowId={track._qid}
      showCover
      menuExtra={queueMenu(track, i)}
      onSelect={() => {
        const { manual, context } = current();
        const at = queueIndexOf(manual, context, track);
        if (at < 0) return;
        void playQueued(at);
        if (!refuses(track)) focusPlayerSoon(screen.element);
      }}
    />
  );
  const manualShown = upNext.slice(0, manualQueue.length);
  const contextShown = upNext.slice(manualQueue.length);

  // The root is always rendered: the grow-on-focus listener attaches to it
  // at mount.
  return (
    <div ref={listRef}>
      {upNext.length === 0 && <PanelEmpty text={t("nowPlaying.queueEmpty")} />}
      {manualShown.length > 0 && (
        <QueueHeading text={t("player:queue.nextInQueue")} />
      )}
      {manualShown.map(row)}
      {contextShown.length > 0 && (
        <QueueHeading
          text={
            source ? (
              <PlaySourceText sentence="nextUpFrom" source={source} />
            ) : (
              t("player:queue.nextUp")
            )
          }
        />
      )}
      {contextShown.map((track, i) => row(track, manualQueue.length + i))}
    </div>
  );
}

function QueueHeading({ text }: { text: ReactNode }) {
  return (
    <h3 className="px-[1rem] pt-[0.6rem] pb-[0.4rem] text-[0.75rem] font-bold uppercase tracking-[0.15em] text-th-text-muted truncate">
      {text}
    </h3>
  );
}

/** The last ten tracks played, most recent first. Playing one keeps the
 *  queue, as in the desktop queue tab. */
function HistoryPanel() {
  const { t } = useTranslation("tv");
  const history = useAtomValue(historyAtom);
  const nav = useTvNav();
  const { playOne, refuses } = useTvPlayback(nav.openNowPlaying);
  const screen = useContext(TvScreenContext);
  const recent = history.slice(-10).reverse();

  if (recent.length === 0)
    return <PanelEmpty text={t("nowPlaying.historyEmpty")} />;
  return (
    <div>
      {recent.map((t, i) => (
        <TvTrackRow
          key={`${t.id}:${i}`}
          track={t}
          index={i}
          showCover
          onSelect={() => {
            void playOne(t);
            if (!refuses(t)) focusPlayerSoon(screen.element);
          }}
        />
      ))}
    </div>
  );
}

/** The playing track's mix. Playing one keeps the queue, as in the desktop
 *  drawer's suggested tab. */
function SuggestedPanel() {
  const { t } = useTranslation("player");
  const track = useAtomValue(currentTrackAtom);
  const { tracks, loading, error } = useSuggestedTracks(track);
  const nav = useTvNav();
  const { playOne, refuses } = useTvPlayback(nav.openNowPlaying);
  const screen = useContext(TvScreenContext);

  // On a track change the last suggestions stay until the new ones arrive.
  if (loading && tracks.length === 0) return <TvSpinner />;
  if (error || tracks.length === 0)
    return <PanelEmpty text={t("suggested.empty")} />;
  return (
    <div>
      {tracks.map((t, i) => (
        <TvTrackRow
          key={`${t.id}:${i}`}
          track={t}
          index={i}
          showCover
          onSelect={() => {
            void playOne(t);
            if (!refuses(t)) focusPlayerSoon(screen.element);
          }}
        />
      ))}
    </div>
  );
}

/** The playing track's details and credits, as in the desktop drawer
 *  (without the bio). Every row is focusable, so the remote can scroll
 *  through them; a role with artist pages opens the artist, or a menu of
 *  them when there are several. */
function CreditsPanel() {
  const { t } = useTranslation(["player", "common"]);
  const nav = useTvNav();
  const track = useAtomValue(currentTrackAtom);
  const loaded = useTrackCredits(track?.id);
  // On a track change the last credits stay until the new ones arrive.
  const [last, setLast] = useState(loaded.credits);
  if (!loaded.loading && last !== loaded.credits) setLast(loaded.credits);
  const credits = loaded.loading ? last : loaded.credits;

  if (loaded.loading && credits.length === 0) return <TvSpinner />;
  if (!track || (!loaded.loading && loaded.error) || credits.length === 0)
    return <PanelEmpty text={t("credits.empty")} />;

  const details = (
    [
      ["title", t("credits.title"), getTrackDisplayTitle(track)],
      ["artists", t("common:media.artists"), getTrackArtistDisplay(track)],
      ["album", t("common:media.album"), track.album?.title],
      ["released", t("credits.released"), shortReleaseDate(track)],
      ["label", t("credits.label"), track.copyright],
    ] as [string, string, string | null | undefined][]
  ).filter((d): d is [string, string, string] => !!d[2]);
  const openArtist = (a: { id: number; name: string }) =>
    nav.push({ type: "artist", id: a.id, name: a.name });
  const openCredit = (credit: Credit) => {
    const linked = credit.contributors.filter(
      (c): c is { name: string; id: number } => typeof c.id === "number",
    );
    if (linked.length === 0) return undefined;
    if (linked.length === 1) return () => openArtist(linked[0]);
    return () =>
      nav.openMenu(artistsMenu(credit.creditType, linked, openArtist));
  };

  return (
    <div>
      {details.map(([id, label, value]) => (
        <CreditRow key={id} label={label} value={value} />
      ))}
      {credits.map((credit, i) => (
        <CreditRow
          key={`${credit.creditType}-${i}`}
          label={credit.creditType}
          value={credit.contributors.map((c) => c.name).join(", ")}
          onSelect={openCredit(credit)}
        />
      ))}
    </div>
  );
}

function CreditRow({
  label,
  value,
  onSelect,
}: {
  label: string;
  value: string;
  onSelect?: () => void;
}) {
  const layout =
    "tv-track flex w-full items-center gap-[1rem] px-[1rem] py-[0.7rem] rounded-[0.6rem] text-left";
  const content = (
    <span className="min-w-0 flex-1 flex flex-col gap-[0.2rem]">
      <span className="text-[0.75rem] font-bold uppercase tracking-[0.15em] text-th-text-muted">
        {label}
      </span>
      <span className="text-[0.95rem] font-medium text-th-text-primary break-words">
        {value}
      </span>
    </span>
  );

  if (!onSelect)
    return (
      <div tabIndex={0} data-tv-focusable className={layout}>
        {content}
      </div>
    );
  return (
    <button data-tv-focusable onClick={onSelect} className={layout}>
      {content}
      <ChevronRight
        aria-hidden
        className="w-[1.2rem] h-[1.2rem] shrink-0 text-th-text-muted"
      />
    </button>
  );
}

function PanelEmpty({ text }: { text: string }) {
  return (
    <p className="px-[1rem] py-[1rem] text-[0.8rem] text-th-text-muted">
      {text}
    </p>
  );
}

const SELECTED_TAB = '[role="tab"][aria-selected="true"]';

/** Tabs about the track itself, not offered while a video plays. */
const TRACK_ONLY_TABS: TvNowPlayingTab[] = ["suggested", "credits"];

/** Up next / Suggested / History / Credits under the player. Focusing a
 *  tab selects it, so Left and Right switch panels without Enter; only the
 *  selected panel is mounted, and the last one used is kept for the
 *  session. */
function NowPlayingTabs({ isVideo }: { isVideo: boolean }) {
  const { t } = useTranslation(["tv", "common", "player"]);
  const queue = useAtomValue(queueAtom);
  const manualQueue = useAtomValue(manualQueueAtom);
  const [stored, setTab] = useAtom(tvNowPlayingTabAtom);
  const baseId = useId();
  const n = manualQueue.length + queue.length;
  const tabs: { id: TvNowPlayingTab; label: string }[] = [
    {
      id: "queue" as const,
      label:
        n > 0
          ? t("nowPlaying.tabs.upNextQueued", { total: n })
          : t("nowPlaying.tabs.upNext"),
    },
    { id: "suggested" as const, label: t("nowPlaying.tabs.suggested") },
    { id: "history" as const, label: t("player:queue.history") },
    { id: "credits" as const, label: t("common:credits") },
  ].filter((tab) => !(isVideo && TRACK_ONLY_TABS.includes(tab.id)));
  const selected = tabs.some((tab) => tab.id === stored) ? stored : "queue";
  const tabId = (id: TvNowPlayingTab) => `${baseId}-tab-${id}`;
  const panelId = (id: TvNowPlayingTab) => `${baseId}-panel-${id}`;

  return (
    <>
      <div
        role="tablist"
        aria-label={t("nowPlaying.tabs.label")}
        data-tv-remember
        // Focusing a tab brings the strip to the top of the screen (with a
        // little room above it), so the panel below it is in view.
        data-tv-scroll-top
        data-tv-keep-fallback={SELECTED_TAB}
        className="flex items-center gap-[0.6rem] px-[1rem] pb-[0.8rem] scroll-mt-[1.5rem]"
      >
        {tabs.map(({ id, label }) => {
          const on = id === selected;
          return (
            <button
              key={id}
              id={tabId(id)}
              role="tab"
              aria-selected={on}
              aria-controls={panelId(id)}
              data-tv-focusable
              data-tv-default={on || undefined}
              onFocus={() => setTab(id)}
              className={`tv-button inline-flex items-center h-[2.4rem] px-[1.2rem] rounded-full font-semibold text-[0.8rem] ${
                on ? "bg-th-button text-th-text-primary" : "text-th-text-muted"
              }`}
            >
              {label}
            </button>
          );
        })}
      </div>
      <div
        role="tabpanel"
        id={panelId(selected)}
        aria-labelledby={tabId(selected)}
        data-tv-keep-list
        data-tv-keep-fallback={SELECTED_TAB}
        // At least a screen tall, so a shorter tab (or its spinner) never
        // shortens the page under the strip and pulls the strip down.
        className="min-h-[100vh]"
      >
        {selected === "history" ? (
          <HistoryPanel />
        ) : selected === "suggested" ? (
          <SuggestedPanel />
        ) : selected === "credits" ? (
          <CreditsPanel />
        ) : (
          <QueuePanel />
        )}
      </div>
    </>
  );
}

export default function TvNowPlaying() {
  const { t } = useTranslation(["tv", "common", "player"]);
  const nav = useTvNav();
  const track = useAtomValue(currentTrackAtom);
  const isPlaying = useAtomValue(isPlayingAtom);
  const streamInfo = useAtomValue(streamInfoAtom);
  const queue = useAtomValue(queueAtom);
  const manualQueue = useAtomValue(manualQueueAtom);
  const source = useAtomValue(playbackSourceAtom);
  const sourceView = viewForSource(source);
  const shuffle = useAtomValue(shuffleAtom);
  const [repeat, setRepeat] = useAtom(repeatAtom);
  const currentVideo = useAtomValue(currentVideoAtom);
  const [videoExpanded, setVideoExpanded] = useAtom(videoExpandedAtom);
  const [lyricsOn, setLyricsOn] = useAtom(tvLyricsAtom);
  const volumeOnTv = useAtomValue(tvVolumeOnTvAtom);
  const signalPath = useAtomValue(signalPathAtom);
  const tone = signalTone(signalPath, streamInfo);
  const appStore = useStore();
  const castTarget = useAtomValue(castTargetAtom);
  const { castTo } = useCastSwitch();
  const [castSwitching, setCastSwitching] = useState(false);
  const videoCovers = useAtomValue(videoCoversAtom);
  const { lyrics, forId: lyricsFor } = useTvLyrics(
    track && track.itemType !== "video" ? track.id : undefined,
  );
  const {
    favoriteTrackIds,
    addFavoriteTrack,
    removeFavoriteTrack,
    favoriteVideoIds,
    addFavoriteVideo,
    removeFavoriteVideo,
  } = useFavorites();
  // A video's play state lives on its <video> element, not in the audio
  // player's state.
  const videoPlaying = useAtomValue(videoPlayingAtom);
  const { togglePlayPause, playNext, playPrevious, toggleShuffle } =
    usePlaybackActions();
  const { closeVideo } = useVideoPlayback();

  useTvInitialFocus(true);
  const screen = useContext(TvScreenContext);
  // A new track (or a video) changes what the player shows under the
  // remote: focus then lands on what took the place of the focused item.
  const [root, setRoot] = useState<HTMLDivElement | null>(null);
  useTvKeepFocus(root, screen.active);
  const videoSlotRef = useRef<HTMLDivElement>(null);
  const showVideoInSlot =
    track?.itemType === "video" &&
    !!currentVideo &&
    !videoExpanded &&
    screen.active &&
    !(lyricsOn && !!lyrics);
  useTvMiniVideo(videoSlotRef, screen.element, showVideoInSlot);
  const videoAspect = useTvVideoAspect(
    track?.itemType === "video" && !!currentVideo,
  );
  useSignalPathOnPlay(
    track && track.itemType !== "video" ? track.id : undefined,
    isPlaying,
    screen.active,
  );
  if (!track) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-[1rem] text-center">
        <p className="text-[1.1rem] font-semibold text-th-text-primary">
          {t("nothingPlaying")}
        </p>
        <p className="text-[0.8rem] text-th-text-muted">
          {t("nowPlaying.pickSomething")}
        </p>
        <TvButton
          autoFocus
          label={t("nowPlaying.goHome")}
          onClick={() => nav.push({ type: "home" })}
        />
      </div>
    );
  }

  const isVideo = track.itemType === "video";
  const cover = getTidalImageUrl(trackCoverId(track), 1280);
  const animated =
    !isVideo && videoCovers && !!track.album?.videoCover && screen.active;
  // The backdrop is blurred anyway: a small image scaled up is soft by
  // itself and needs only a light blur, which is far cheaper to paint on
  // weak integrated graphics than a heavy blur over a full-size cover.
  const backdrop = getTidalImageUrl(trackCoverId(track), 160);
  const liked = isVideo
    ? favoriteVideoIds.has(track.id)
    : favoriteTrackIds.has(track.id);
  const playing = isVideo && currentVideo ? videoPlaying : isPlaying;
  const nextUp = manualQueue[0] ?? queue[0];
  const artists = [
    ...new Map(
      (track.artists?.length
        ? track.artists
        : track.artist
          ? [track.artist]
          : []
      ).map((a) => [a.id, a]),
    ).values(),
  ];
  const openArtist = (a: { id: number; name: string }) =>
    nav.push({ type: "artist", id: a.id, name: a.name });
  // The More button's menu; the Menu key opens it from the player's buttons
  // (not the volume control, whose Enter is its own).
  const withTrackMenu = {
    "data-tv-has-menu": true,
    ref: tvMenuRef(() => nav.trackMenu(track)),
  };
  const quality = isVideo ? "" : formatStreamQuality(streamInfo, formatKhz);
  // The rail reads the path fresh, then again every 2s while it is shown (as
  // the desktop dialog does): the mixer's and the DAC's rates are only known
  // while the output runs, and the track can change under it.
  const openSignalPath = async () => {
    const build = async (): Promise<TvMenuSpec> => {
      const fresh = await invoke<SignalPath>("refresh_signal_path").catch(
        () => null,
      );
      if (fresh) appStore.set(signalPathAtom, fresh);
      const now = appStore.get(currentTrackAtom) ?? track;
      return {
        ...signalPathMenu(
          fresh ?? appStore.get(signalPathAtom),
          appStore.get(streamInfoAtom),
          now,
          getTidalImageUrl(trackCoverId(now), 160) || undefined,
        ),
        poll: { everyMs: SIGNAL_PATH_REFRESH_MS, next: build },
      };
    };
    nav.openMenu(await build());
  };
  // Each opening scans afresh; the menu follows the scan and the switch.
  const openCastMenu = async () => {
    let scanning = true;
    void invoke<CastDevice[]>("cast_discover")
      .then((devices) => appStore.set(castDevicesAtom, devices))
      .catch((e) => console.error("Failed to look for cast devices:", e))
      .finally(() => {
        scanning = false;
      });
    const switchTo = async (device: CastDevice | null) => {
      setCastSwitching(true);
      try {
        await castTo(device);
      } finally {
        setCastSwitching(false);
      }
    };
    const build = async (): Promise<TvMenuSpec> => ({
      ...castMenu(
        {
          devices: appStore.get(castDevicesAtom),
          target: appStore.get(castTargetAtom),
          scanning,
          videoPlaying: !!appStore.get(currentVideoAtom),
        },
        { castTo: switchTo, rescan: () => void openCastMenu() },
      ),
      poll: { everyMs: CAST_MENU_REFRESH_MS, next: build },
    });
    nav.openMenu(await build());
  };
  const icon = "w-[1.2rem] h-[1.2rem]";
  const showLyrics = lyricsOn && !!lyrics;

  return (
    // The player fills the first screen; the Up next / History tabs start
    // below the fold and scroll into view only when focus moves down to them.
    <div ref={setRoot} className="relative h-full">
      <TvBackdrop src={backdrop || undefined} />

      <div
        data-tv-scroll-top
        className="relative h-full flex items-center gap-[3.5rem] px-[4rem] py-[2.5rem]"
      >
        {showLyrics ? (
          <div
            data-tv-keep-list
            data-tv-keep-fallback='[data-control="show-cover"]'
            className="shrink-0 h-[min(72vh,40rem)] w-[min(46vw,48rem)]"
          >
            <TvLyricsPanel
              lyrics={lyrics}
              duration={track.duration ?? 0}
              stale={lyricsFor !== track.id}
            />
          </div>
        ) : (
          <div
            ref={isVideo ? videoSlotRef : undefined}
            className={`shrink-0 overflow-hidden rounded-[1rem] shadow-2xl bg-th-surface ${
              isVideo ? "" : "h-[min(72vh,40rem)] aspect-square"
            }`}
            // A video's spot takes the video's own shape (no black bars),
            // as wide as fits in both directions.
            style={
              isVideo
                ? {
                    aspectRatio: videoAspect,
                    width: `min(55vw, 60rem, calc(72vh * ${videoAspect}))`,
                  }
                : undefined
            }
          >
            {animated ? (
              <TidalVideoCover
                cover={track.album?.cover}
                videoCover={track.album?.videoCover}
                size={1280}
                imageSize={1280}
                alt=""
                className="w-full h-full"
              />
            ) : (
              <TidalImage
                src={cover || undefined}
                alt=""
                className="w-full h-full"
              />
            )}
          </div>
        )}

        <div className="min-w-0 flex-1">
          <h1 className="text-[2.4rem] font-extrabold leading-tight text-th-text-primary line-clamp-2">
            {track.title}
            {track.version && (
              <span className="font-semibold text-th-text-muted">
                {" "}
                ({track.version})
              </span>
            )}
          </h1>
          <p className="mt-[0.4rem] text-[1.1rem] text-th-text-secondary truncate">
            {getTrackArtistDisplay(track)}
          </p>
          {track.album?.title && (
            <p className="mt-[0.2rem] text-[0.85rem] text-th-text-muted truncate">
              {track.album.title}
            </p>
          )}
          {source &&
            (sourceView ? (
              <button
                data-tv-focusable
                onClick={() => nav.push(sourceView)}
                className="tv-button mt-[0.6rem] -ml-[0.4rem] block max-w-[calc(100%+0.4rem)] origin-left truncate rounded-[0.3rem] px-[0.4rem] text-left text-[0.8rem] text-th-text-secondary"
              >
                <PlaySourceText sentence="playingFrom" source={source} />
              </button>
            ) : (
              <p className="mt-[0.6rem] text-[0.8rem] text-th-text-muted truncate">
                <PlaySourceText sentence="playingFrom" source={source} />
              </p>
            ))}
          {quality && (
            <button
              data-tv-focusable
              onClick={() => void openSignalPath()}
              title={t("signalPath.title")}
              aria-label={t("signalPath.withQuality", { quality })}
              className="tv-button mt-[0.8rem] inline-flex items-center gap-[0.5rem] rounded-full border border-th-border-subtle px-[0.65rem] py-0 text-[0.75rem] leading-[1.5rem] font-bold tracking-[0.12em] text-th-accent"
            >
              <span
                aria-hidden
                data-tone={tone}
                className={`h-[0.55rem] w-[0.55rem] shrink-0 rounded-full ${TONE_DOT[tone]}`}
              />
              {quality}
            </button>
          )}

          <div className="mt-[2rem]">
            <Progress
              key={track.id}
              label={t("nowPlaying.seek")}
              duration={track.duration ?? 0}
              video={isVideo && !!currentVideo}
            />
          </div>

          <div
            {...withTrackMenu}
            className="mt-[1.4rem] flex flex-wrap items-center gap-[0.8rem]"
          >
            <TvButton
              title={t("common:shuffleMode")}
              active={shuffle}
              icon={<Shuffle className={icon} />}
              onClick={toggleShuffle}
            />
            <TvButton
              title={t("common:previousTrack")}
              icon={<SkipBack className={icon} fill="currentColor" />}
              onClick={() => void playPrevious()}
            />
            <TvButton
              primary
              autoFocus
              title={playing ? t("common:pause") : t("common:play")}
              icon={
                playing ? (
                  <Pause className={icon} fill="currentColor" />
                ) : (
                  <Play className={icon} fill="currentColor" />
                )
              }
              onClick={() => void togglePlayPause()}
            />
            <TvButton
              title={t("common:nextTrack")}
              icon={<SkipForward className={icon} fill="currentColor" />}
              onClick={() => void playNext({ explicit: true })}
            />
            <TvButton
              title={
                repeat === 2
                  ? t("nowPlaying.repeatOne")
                  : repeat === 1
                    ? t("nowPlaying.repeatAll")
                    : t("nowPlaying.repeatOff")
              }
              active={repeat !== 0}
              icon={
                repeat === 2 ? (
                  <Repeat1 className={icon} />
                ) : (
                  <Repeat className={icon} />
                )
              }
              onClick={() => setRepeat((repeat + 1) % 3)}
            />
          </div>

          <div
            {...withTrackMenu}
            className="mt-[1rem] flex flex-wrap items-center gap-[0.8rem]"
          >
            <TvButton
              title={
                isVideo
                  ? liked
                    ? t("common:removeFromFavorites")
                    : t("common:addToFavorites")
                  : liked
                    ? t("common:removeFromLovedTracks")
                    : t("common:addToLovedTracks")
              }
              active={liked}
              icon={
                <Heart
                  className={icon}
                  fill={liked ? "currentColor" : "none"}
                />
              }
              onClick={() =>
                void (
                  isVideo
                    ? liked
                      ? removeFavoriteVideo(track.id)
                      : addFavoriteVideo(track.id)
                    : liked
                      ? removeFavoriteTrack(track.id)
                      : addFavoriteTrack(track.id, track)
                ).catch(() => {})
              }
            />
            {lyrics && (
              <TvButton
                active={lyricsOn}
                icon={<Mic2 className={icon} />}
                label={t("common:lyrics")}
                title={
                  lyricsOn
                    ? t("nowPlaying.showCover")
                    : t("nowPlaying.showLyrics")
                }
                control={lyricsOn ? "show-cover" : undefined}
                onClick={() => setLyricsOn(!lyricsOn)}
              />
            )}
            {isVideo && currentVideo && (
              <TvButton
                icon={<Maximize2 className={icon} />}
                label={t("nowPlaying.fullScreen")}
                onClick={() => setVideoExpanded(true)}
              />
            )}
            {isVideo && currentVideo && (
              <TvButton
                icon={<X className={icon} />}
                label={t("nowPlaying.closeVideo")}
                onClick={() => {
                  closeVideo();
                  focusPlayerSoon(screen.element);
                }}
              />
            )}
            {!isVideo && artists.length > 0 && (
              <TvButton
                label={
                  artists.length > 1
                    ? t("common:media.artists")
                    : t("common:media.artist")
                }
                onClick={() =>
                  artists.length > 1
                    ? nav.openMenu(
                        artistsMenu(
                          t("common:media.artists"),
                          artists,
                          openArtist,
                        ),
                      )
                    : openArtist(artists[0])
                }
              />
            )}
            {!isVideo && track.album?.id && (
              <TvButton
                label={t("common:media.album")}
                onClick={() =>
                  nav.push({
                    type: "album",
                    id: track.album!.id,
                    title: track.album!.title,
                  })
                }
              />
            )}
            <TvButton
              active={!!castTarget}
              icon={<Cast className={icon} />}
              label={
                castSwitching
                  ? t("player:cast.connecting")
                  : (castTarget?.name ?? t("player:cast.playOn"))
              }
              title={
                castTarget
                  ? t("player:cast.playingOn", { device: castTarget.name })
                  : t("player:cast.playOn")
              }
              onClick={() => void openCastMenu()}
            />
            <TvButton
              title={t("common:moreOptions")}
              icon={<MoreHorizontal className={icon} />}
              onClick={() => nav.openMenu(nav.trackMenu(track))}
            />
          </div>

          {!volumeOnTv && (
            <div className="mt-[1rem] flex items-center">
              <VolumeControl />
            </div>
          )}
        </div>

        {nextUp && (
          <div className="pointer-events-none absolute inset-x-0 bottom-[1rem] flex items-center justify-center gap-[0.4rem] text-[0.75rem] text-th-text-muted">
            <ChevronDown className="w-[1rem] h-[1rem]" />
            <span className="truncate max-w-[40rem]">
              {t("nowPlaying.upNextTitle", { title: nextUp.title })}
            </span>
          </div>
        )}
      </div>

      <section className="relative px-[3rem] pt-[1.5rem] pb-[3rem]">
        <NowPlayingTabs isVideo={isVideo} />
      </section>
    </div>
  );
}
