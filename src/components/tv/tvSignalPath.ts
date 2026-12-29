import type { SignalPath } from "../../atoms/playback";
import type { StreamInfo, Track } from "../../types";
import i18n from "../../i18n";
import { formatUpperCase } from "../../lib/localeFormat";
import { signalSummary } from "../signal-path/flow";
import { dacDisplayName } from "../signal-path/types";
import { isSubscriptionPreview, previewNote } from "../../lib/previewNotice";
import type {
  TvMenuItem,
  TvMenuSpec,
  TvMenuTone,
  TvMenuVerdict,
} from "./tvMenu";

/** The Now Playing badge's dot: green when every source bit reaches the DAC
 *  untouched, red when audio bits are lost on the way, amber when the audio
 *  is changed without losing bits, grey while nothing is playing, the output
 *  is starting or the DAC is inactive, blue while casting an untouched
 *  stream. */
export function signalTone(
  sp: SignalPath | null,
  streamInfo: StreamInfo | null = null,
): TvMenuTone {
  if (!sp?.backend) return "neutral";
  if (sp.backend !== "Cast") {
    if (!sp.dac && !sp.outputFormat) return "neutral";
    if (sp.dac?.state === "Closed") return "neutral";
  }
  return TONE[signalSummary(sp, streamInfo, null).verdict];
}

const TONE = {
  pristine: "ok",
  lossy: "lossy",
  modified: "warn",
  sent: "sent",
  deviceLimit: "warn",
} as const;

const join = (parts: (string | null | undefined)[]) =>
  parts.filter((v) => v && v !== "—").join(" · ");

/** The rail's verdict: the word for the dot's colour, how many changes,
 *  a one-line summary and the facts about the output. */
function verdictFor(
  sp: SignalPath | null,
  streamInfo: StreamInfo | null,
  lossy: number,
  altered: number,
): TvMenuVerdict {
  const tone = signalTone(sp, streamInfo);
  const facts =
    sp?.backend === "Cast"
      ? join([dacDisplayName(sp), i18n.t("player:signalPath.mode.cast")])
      : join([
          dacDisplayName(sp),
          sp?.exclusiveMode
            ? i18n.t("player:signalPath.mode.exclusive")
            : i18n.t("tv:signalPath.shared"),
          sp?.bitPerfect ? i18n.t("common:output.bitPerfect") : null,
          sp?.backend === "DirectAlsa"
            ? i18n.t("player:signalPath.mode.alsaDirect")
            : sp?.osMixer?.server,
        ]);
  if (!sp?.backend) {
    return {
      tone,
      word: formatUpperCase(i18n.t("tv:signalPath.idle")),
      headline: i18n.t("tv:nothingPlaying"),
    };
  }
  if (tone === "neutral") {
    return sp.dac?.state === "Closed"
      ? {
          tone,
          word: formatUpperCase(i18n.t("tv:signalPath.dacInactive")),
          headline: i18n.t("tv:signalPath.dacInactiveHint"),
          facts,
        }
      : {
          tone,
          word: formatUpperCase(i18n.t("tv:signalPath.starting")),
          headline: i18n.t("tv:signalPath.startingHint"),
          facts,
        };
  }
  const summary = signalSummary(sp, streamInfo, null);
  return {
    tone,
    word: formatUpperCase(
      i18n.t(`player:signalPath.verdict.${summary.verdict}`),
    ),
    count:
      summary.verdict === "pristine"
        ? undefined
        : join([
            lossy ? i18n.t("tv:signalPath.lossyCount", { count: lossy }) : null,
            altered
              ? i18n.t("player:signalPath.result.alsoModified", {
                  count: altered,
                })
              : null,
          ]) || undefined,
    headline: summary.headline,
    facts,
    note: summary.castNote ?? undefined,
  };
}

function withPreviewNote(
  verdict: TvMenuVerdict,
  streamInfo: StreamInfo | null,
): TvMenuVerdict {
  return isSubscriptionPreview(streamInfo)
    ? { ...verdict, note: previewNote() }
    : verdict;
}

/** The Signal path rail: the stages the audio passes through, on a cable
 *  that turns amber (or red, when audio bits are lost) after each change. */
export function signalPathMenu(
  sp: SignalPath | null,
  streamInfo: StreamInfo | null,
  track: Track | null,
  image?: string,
): TvMenuSpec {
  const subtitle = join([
    track?.title,
    track?.artists?.map((a) => a.name).join(", ") || track?.artist?.name,
  ]);
  if (!sp?.backend) {
    return {
      title: i18n.t("tv:signalPath.title"),
      subtitle,
      image,
      verdict: withPreviewNote(verdictFor(sp, streamInfo, 0, 0), streamInfo),
      items: [],
    };
  }
  const { nodes, cables, lossyCount, alteredCount } = signalSummary(
    sp,
    streamInfo,
    track,
  );
  const items: TvMenuItem[] = [];
  nodes.forEach((node, i) => {
    const source = i === 0;
    const dac = i === nodes.length - 1 && sp.backend !== "Cast";
    items.push({
      label: node.title,
      // The source's first value is just "stream"; its quality is what counts.
      detail: source
        ? join([node.secondary])
        : join([node.primary, node.secondary]),
      note:
        (dac ? dacDisplayName(sp) : null) ?? join([node.tertiary]) ?? undefined,
      info: true,
      path: {
        kind: "stage",
        above: cables[i - 1]?.state,
        below: cables[i]?.state,
      },
    });
    const cable = cables[i];
    for (const a of cable?.alterations ?? []) {
      items.push({
        label: a.label,
        // A pill on the cable: the numbers that changed, no reason.
        detail: a.short ?? a.detail,
        tone: a.state === "lossy" ? "lossy" : "warn",
        info: true,
        path: { kind: "change", above: cable.state, below: cable.state },
      });
    }
  });
  return {
    title: i18n.t("tv:signalPath.title"),
    subtitle,
    image,
    verdict: withPreviewNote(
      verdictFor(sp, streamInfo, lossyCount, alteredCount),
      streamInfo,
    ),
    items,
  };
}
