import type { SignalPath } from "../../atoms/playback";
import i18n from "../../i18n";
import {
  formatFixed,
  formatKhz,
  formatUpperCase,
} from "../../lib/localeFormat";
import type { StreamInfo, Track } from "../../types";

export interface SignalPathViewProps {
  sp: SignalPath | null;
  streamInfo: StreamInfo | null;
  currentTrack: Track | null;
  onClose: () => void;
}

export const EPS = 1e-3;

/** ALSA naming → canonical GStreamer naming. Pure mapping table. */
const ALSA_TO_GSTREAMER: Record<string, string> = {
  S16_LE: "S16LE",
  S24_LE: "S24_32LE",
  S24_3LE: "S24LE",
  S32_LE: "S32LE",
  FLOAT_LE: "F32LE",
  S16_BE: "S16BE",
  S24_BE: "S24_32BE",
  S24_3BE: "S24BE",
  S32_BE: "S32BE",
  FLOAT_BE: "F32BE",
};

/** Convert any naming convention (ALSA / GStreamer / pactl) to canonical GStreamer form. */
function toGstreamerFormat(s: string): string {
  // Uppercase and convert pactl's dashes to underscores.
  const upper = s.toUpperCase().replace(/-/g, "_");
  // ALSA → GStreamer.
  if (ALSA_TO_GSTREAMER[upper]) return ALSA_TO_GSTREAMER[upper];
  // pactl float aliases.
  if (upper === "FLOAT" || upper === "FLOAT32" || upper === "FLOAT32LE")
    return "F32LE";
  if (upper === "FLOAT64" || upper === "FLOAT64LE") return "F64LE";
  // Already canonical (or unknown — leave as-is).
  return upper;
}

/**
 * Render a PCM format for the UI. Canonicalizes to GStreamer naming so
 * S24_32LE (4-byte container) and S24LE (3-byte packed) stay visibly
 * distinct regardless of whether the source string came from /proc/asound
 * (ALSA), GStreamer pad caps, or pactl.
 */
export function displayFormat(s: string | null | undefined): string {
  if (!s) return "—";
  return toGstreamerFormat(s);
}

/**
 * Compare two PCM format strings for semantic equivalence across naming
 * conventions. ALSA "S24_LE" matches GStreamer "S24_32LE"; pactl "s32le"
 * matches ALSA "S32_LE"; etc.
 */
export function formatsEquivalent(
  a: string | null | undefined,
  b: string | null | undefined,
): boolean {
  if (!a || !b) return false;
  return toGstreamerFormat(a) === toGstreamerFormat(b);
}

export function formatRate(hz: number | null | undefined): string | null {
  if (!hz) return null;
  return hz >= 1000 ? `${formatKhz(hz)} kHz` : `${hz} Hz`;
}

export function gainFactorToDb(factor: number): string {
  if (Math.abs(factor - 1.0) < EPS) return `${formatFixed(0, 1)} dB`;
  if (factor <= 0) return "−∞ dB";
  const db = 20 * Math.log10(factor);
  return `${db >= 0 ? "+" : ""}${formatFixed(db, 1)} dB`;
}

/**
 * Recover the in-app slider position (0-100) from the amplitude factor the
 * backend reports. The backend applies a cubic taper (slider^3 → amplitude)
 * in `slider_to_amplitude`, so `cbrt(amplitude)` returns the slider position.
 * Use this for display so the panel matches what the user sees on the
 * volume widget rather than the lower amplitude-percent.
 */
export function amplitudeToSliderPercent(amplitude: number): number {
  if (amplitude <= 0) return 0;
  return Math.round(Math.cbrt(amplitude) * 100);
}

/**
 * Friendly DAC name for compact display. Strips the ALSA driver prefix
 * ("USB-Audio - ", "HDA-Intel - ") and the trailing bus location
 * (" at usb-0000:..."). Falls back to outputDevice path. Returns null when
 * nothing usable is available.
 *
 * Example transformations:
 *   "USB-Audio - iFi (by AMR) HD USB Audio at usb-0000:00:14.0-3, high speed"
 *     → "iFi (by AMR) HD USB Audio"
 *   "HDA-Intel - HDA Intel PCH" → "HDA Intel PCH"
 */
export function dacDisplayName(sp: SignalPath | null): string | null {
  const cardName = sp?.dac?.cardName;
  if (cardName) {
    let s = cardName;
    const dashIdx = s.indexOf(" - ");
    if (dashIdx > 0) s = s.slice(dashIdx + 3);
    const atIdx = s.indexOf(" at ");
    if (atIdx > 0) s = s.slice(0, atIdx);
    const trimmed = s.trim();
    if (trimmed.length > 0) return trimmed;
  }
  return sp?.outputDevice ?? null;
}

/**
 * Effective audio-bit precision per sample for a PCM format. Endianness is
 * ignored on purpose — LE↔BE swaps are bit-exact byte reorders, not
 * quantizations. Float is treated as 24-bit equivalent (24-bit mantissa
 * captures the precision of any integer source FLAC produces).
 */
function audioBitDepth(format: string | null | undefined): number {
  if (!format) return 0;
  switch (toGstreamerFormat(format)) {
    case "S16LE":
    case "S16BE":
      return 16;
    case "S24LE":
    case "S24BE":
    case "S24_32LE":
    case "S24_32BE":
      return 24;
    case "S32LE":
    case "S32BE":
      return 32;
    case "F32LE":
    case "F32BE":
      return 24;
    default:
      return 0;
  }
}

/**
 * Classify a PCM format/rate transition between two pipeline stages.
 *
 * Lossy ONLY when audio bits are discarded — i.e. the destination has fewer
 * audio bits than the source (narrowing), or the sample rate changes (a
 * resample alters the timeline). Bit-depth WIDENING (16/24 → 32) and pure
 * container/byte-layout repacks (S24_32LE ↔ S24LE) preserve every audio bit
 * and are therefore "altered" (lossless), not "lossy".
 *
 * Mirrors the `lossyFormatChange` rule used by `deriveAlterations` so the
 * detailed flow view and the minimalist verdict agree.
 */
export function conversionState(
  fromFmt: string | null | undefined,
  toFmt: string | null | undefined,
  fromRate: number | null | undefined,
  toRate: number | null | undefined,
  sourceBits?: number | null,
): "altered" | "lossy" {
  const rateChanged = fromRate != null && toRate != null && fromRate !== toRate;
  // Narrowing only discards bits the source actually had: 16-bit audio
  // widened to F32 by the OS mixer reaches an S16 device intact.
  const fromBits = sourceBits
    ? Math.min(audioBitDepth(fromFmt), sourceBits)
    : audioBitDepth(fromFmt);
  const narrowed = audioBitDepth(toFmt) < fromBits;
  return rateChanged || narrowed ? "lossy" : "altered";
}

/** The file's own sample format when it is one the decoder probe can miss or
 *  that needs converting: float or 8-bit. */
function unusualSourceFormat(streamInfo: StreamInfo): string | null {
  const { bitDepth, codec, sampleType } = streamInfo;
  if (sampleType === "float") return bitDepth === 64 ? "F64LE" : "F32LE";
  if (bitDepth === 8) return codec?.toUpperCase() === "WAV" ? "U8" : "S8";
  return null;
}

export function isFloatFormat(format: string | null | undefined): boolean {
  return displayFormat(format).startsWith("F");
}

/** No output format is known yet. The probes can't read 8-bit or 64-bit float
 *  samples, so for such a file that says nothing about whether it plays. */
export function isStarting(
  sp: SignalPath,
  streamInfo: StreamInfo | null,
): boolean {
  if (sp.dac || sp.outputFormat) return false;
  const format =
    streamInfo?.audioQuality === "LOCAL" && unusualSourceFormat(streamInfo);
  return sp.backend !== "Normal" || !format || format === "F32LE";
}

/** An integer source as float in our own pipeline, as the equalizer needs it.
 *  No bits are lost: a stream never has more than 24, and a local file that
 *  has is named as converted. */
export function isFloatForEq(sp: SignalPath | null): boolean {
  return (
    sp?.backend === "Normal" && formatsEquivalent(sp.outputFormat, "F32LE")
  );
}

export const channelCount = (channels: number): string =>
  i18n.t("player:signalPath.node.channels", { channels });

/**
 * What a local file lost or had changed because the output doesn't take its own
 * channels or sample format, and the path as it continues from there: its
 * decoded side is then the converted audio, so no later stage reports the same
 * change again. Online streams pass through as they are.
 */
function convertSource(sp: SignalPath | null, streamInfo: StreamInfo | null) {
  if (!sp || streamInfo?.audioQuality !== "LOCAL")
    return { path: sp, sourceConversion: null };

  const { bitDepth, sampleType } = streamInfo;
  const isDirectAlsa = sp.backend === "DirectAlsa";
  const mixer = isDirectAlsa ? null : sp.osMixer;

  const channels = streamInfo.channels ?? sp.decodedChannels;
  // Exclusive output is stereo; any further channels of the DAC stay silent.
  const outputChannels = isDirectAlsa
    ? Math.min(sp.outputChannels ?? 2, 2)
    : mixer?.sinkChannels || sp.outputChannels;
  // Stereo stays stereo on an output with more speakers.
  const channelsChanged =
    channels != null &&
    !!outputChannels &&
    (channels > outputChannels || (channels === 1 && outputChannels > 1));

  const isFloatFile = sampleType === "float";
  // Float samples handed over as they are can still become integers there.
  const outputFormat =
    isFloatFile &&
    mixer?.sinkFormat &&
    (!sp.outputFormat || isFloatFormat(sp.outputFormat))
      ? mixer.sinkFormat
      : sp.outputFormat;
  const fileFormat = unusualSourceFormat(streamInfo);
  const retyped =
    !!fileFormat &&
    !!outputFormat &&
    !formatsEquivalent(fileFormat, outputFormat);
  const bits =
    (sampleType === "int" && bitDepth) || audioBitDepth(sp.decodedFormat);
  const outputBits = audioBitDepth(outputFormat);
  const narrowed = !isFloatFile && outputBits > 0 && outputBits < bits;
  const formatChanged = retyped || narrowed;

  if (!channelsChanged && !formatChanged)
    return { path: sp, sourceConversion: null };

  // Until the decoder is probed, its side repeats the output's format.
  const isProbed =
    !!sp.decodedFormat && !formatsEquivalent(sp.decodedFormat, outputFormat);
  const from =
    fileFormat ??
    (isProbed
      ? displayFormat(sp.decodedFormat)
      : i18n.t("player:signalPath.detail.bits", { bits }));
  const lossy =
    (channelsChanged && channels > outputChannels) ||
    narrowed ||
    (retyped && isFloatFile);
  const detail = [
    channelsChanged
      ? `${channelCount(channels)} → ${channelCount(outputChannels)}`
      : null,
    formatChanged ? `${from} → ${displayFormat(outputFormat)}` : null,
  ]
    .filter(Boolean)
    .join(" · ");
  const sourceConversion: {
    state: "altered" | "lossy";
    label: string;
    detail: string;
    headline: string;
  } = {
    state: lossy ? "lossy" : "altered",
    label: formatUpperCase(i18n.t("player:signalPath.change.converted")),
    detail,
    headline: i18n.t("player:signalPath.headline.converted", { detail }),
  };
  const path: SignalPath = {
    ...sp,
    decodedChannels: channelsChanged ? outputChannels : channels,
    ...(formatChanged && {
      decodedFormat: outputFormat,
      // The probe may have missed the file's own format, and with it the rate.
      decodedRate: retyped
        ? (streamInfo.sampleRate ?? sp.decodedRate)
        : sp.decodedRate,
      outputFormat,
      promotedFrom: null,
      promotedTo: null,
    }),
  };
  return { path, sourceConversion };
}

export function deriveAlterations(
  rawPath: SignalPath | null,
  streamInfo: StreamInfo | null,
) {
  const { path: sp, sourceConversion } = convertSource(rawPath, streamInfo);
  const userVol = sp?.userVolume ?? 1.0;
  const normFactor = sp?.normGainFactor ?? 1.0;
  const userVolAltered = Math.abs(userVol - 1.0) > EPS;
  const normAltered =
    !!sp?.volumeNormalization && Math.abs(normFactor - 1.0) > EPS;
  const isDirectAlsa = sp?.backend === "DirectAlsa";

  // "Pristine" means: every audio sample the decoder produced reaches the
  // DAC with all its bits intact. Empirical, not mode-based — a non-bit-
  // perfect chain can still be pristine if no lossy stage actually fired.
  // Requires:
  //  - DirectAlsa backend (we own the ALSA device; OS mixer is bypassed)
  //  - exclusiveMode (no shared access could mix into our stream)
  //  - No rate change (resample alters the timeline)
  //  - No ALSA format fallback recorded
  //  - No equalizer
  //  - No user-volume / ReplayGain scaling (any non-unity multiply is
  //    destructive on integer PCM)
  //  - No bit-depth narrowing between decoded and output (S24_32LE → S32LE
  //    or S24_32LE → S24LE are lossless container changes and DO NOT
  //    disqualify; S32LE → S16LE narrows and DOES)
  //  - DAC kernel hw_params matches our pipeline's output format/rate
  //    (or no DAC info available, in which case we don't punish)
  // What feeds the kernel? DirectAlsa: our pipeline's appsink output (we own
  // the ALSA device directly). Normal: the OS mixer's per-sink spec
  // (PipeWire/Pulse owns the device, our pipeline only hands off audio).
  const upstreamFormat = isDirectAlsa
    ? sp?.outputFormat
    : (sp?.osMixer?.sinkFormat ?? sp?.outputFormat);
  const upstreamRate = isDirectAlsa
    ? sp?.outputRate
    : (sp?.osMixer?.sinkRate ?? sp?.outputRate);

  const dacMatchesPipeline =
    !sp?.dac ||
    sp.dac.state !== "Active" ||
    (formatsEquivalent(sp.dac.format, upstreamFormat ?? null) &&
      sp.dac.rate === upstreamRate);

  // Lossless format conversions (container repack, bit-width widening) keep
  // all audio bits; only the byte layout changes. A conversion is lossy iff
  // the destination has fewer audio bits than the source.
  const formatChanged =
    !!sp?.decodedFormat &&
    !!sp?.outputFormat &&
    !formatsEquivalent(sp.decodedFormat, sp.outputFormat);
  // ALAC decodes 24-bit audio to 32-bit samples: the file says what they hold.
  const decodedBits = Math.min(
    audioBitDepth(sp?.decodedFormat),
    (streamInfo?.sampleType === "int" && streamInfo.bitDepth) || Infinity,
  );
  const lossyFormatChange =
    formatChanged &&
    !isFloatForEq(sp) &&
    audioBitDepth(sp!.outputFormat) < decodedBits;
  // The bits our pipeline fills when it hands the sound over. The equalizer's
  // float is full of new ones, as it is once SONE's own level changes the
  // samples; otherwise it holds the track's, as far as they fit.
  const floatBits = audioBitDepth(sp?.outputFormat);
  const carriedBits = !isFloatForEq(sp)
    ? decodedBits
    : sp!.eq || userVolAltered || normAltered
      ? floatBits
      : Math.min(decodedBits, floatBits);

  // A format change that preserved every audio bit (widening to a larger
  // container, or a same-depth byte-layout repack). Used to distinguish a
  // truly untouched pristine path from one that stayed bit-transparent
  // through a lossless promotion.
  const losslessPromotion = formatChanged && !lossyFormatChange;

  const isPristine =
    !!sp &&
    isDirectAlsa &&
    !!sp.exclusiveMode &&
    sourceConversion === null &&
    sp.resampledFrom == null &&
    sp.formatFallbackFrom == null &&
    !sp.eq &&
    !userVolAltered &&
    !normAltered &&
    !lossyFormatChange &&
    dacMatchesPipeline;

  return {
    path: sp,
    userVol,
    normFactor,
    userVolAltered,
    normAltered,
    isDirectAlsa,
    isPristine,
    sourceConversion,
    // The mode is on, and it got the file's own samples.
    bitPerfect: !!sp?.bitPerfect && sourceConversion === null,
    decodedBits,
    carriedBits,
    lossyFormatChange,
    losslessPromotion,
  };
}

/** "FLAC 24/96": the source's codec and bit depth / rate. */
export function signalSourceSummary(streamInfo: StreamInfo | null): string {
  const bits = streamInfo?.bitDepth;
  const rate = streamInfo?.sampleRate;
  return [
    streamInfo?.codec?.toUpperCase(),
    bits && rate ? `${bits}/${formatKhz(rate)}` : null,
  ]
    .filter(Boolean)
    .join(" ");
}

/** The one-line verdict: what happens to the audio, most important first. */
export function signalHeadline(
  sp: SignalPath | null,
  streamInfo: StreamInfo | null,
): string {
  const {
    userVol,
    normFactor,
    userVolAltered,
    normAltered,
    isDirectAlsa,
    isPristine,
    sourceConversion,
    lossyFormatChange,
    losslessPromotion,
  } = deriveAlterations(sp, streamInfo);
  const sourceSummary = signalSourceSummary(streamInfo);
  if (!sp || !sp.backend) return i18n.t("player:signalPath.headline.idle");
  if (isStarting(sp, streamInfo))
    return i18n.t("player:signalPath.headline.starting");
  if (sp.dac?.state === "Closed")
    return i18n.t("player:signalPath.headline.dacInactive");
  if (isPristine) {
    return losslessPromotion
      ? i18n.t("player:signalPath.headline.promoted", {
          from: displayFormat(sp.decodedFormat),
          to: displayFormat(sp.outputFormat),
        })
      : sourceSummary
        ? i18n.t("player:signalPath.headline.untouched", {
            source: sourceSummary,
          })
        : i18n.t("player:signalPath.headline.untouchedUnknown");
  }
  if (sourceConversion?.state === "lossy") return sourceConversion.headline;
  if (sp.resampledFrom && sp.resampledTo)
    return i18n.t("player:signalPath.headline.resampled", {
      from: formatRate(sp.resampledFrom),
      to: formatRate(sp.resampledTo),
    });
  if (sp.formatFallbackFrom && sp.formatFallbackTo)
    return i18n.t("player:signalPath.headline.fallback", {
      from: sp.formatFallbackFrom,
      to: sp.formatFallbackTo,
    });
  if (lossyFormatChange)
    return i18n.t("player:signalPath.headline.bitDepthReduced", {
      from: displayFormat(sp.decodedFormat),
      to: displayFormat(sp.outputFormat),
    });
  if (sp.eq) return i18n.t("player:signalPath.headline.eq");
  if (sourceConversion) return sourceConversion.headline;
  if (normAltered && userVolAltered)
    return i18n.t("player:signalPath.headline.volumeAndGain");
  if (normAltered)
    return i18n.t("player:signalPath.headline.gain", {
      gain: gainFactorToDb(normFactor),
    });
  if (userVolAltered)
    return i18n.t("player:signalPath.headline.volume", {
      percent: amplitudeToSliderPercent(userVol),
    });
  if (sp.osMixer && !isDirectAlsa)
    return i18n.t("player:signalPath.headline.routed", {
      server: sp.osMixer.server,
    });
  if (!sp.bitPerfect) return i18n.t("player:signalPath.headline.notGuaranteed");
  return i18n.t("player:signalPath.headline.passThrough");
}

/** Output mode, bit-perfect and route, in the words the app's menus use. */
export function outputModeFacts(
  sp: SignalPath | null | undefined,
  streamInfo: StreamInfo | null,
): string[] {
  if (!sp?.backend) return [];
  const isDirectAlsa = sp.backend === "DirectAlsa";
  const route = isDirectAlsa
    ? i18n.t("player:signalPath.mode.alsaDirect")
    : sp.osMixer?.server;
  return [
    sp.exclusiveMode
      ? i18n.t("player:signalPath.mode.exclusive")
      : i18n.t("player:signalPath.mode.normal"),
    deriveAlterations(sp, streamInfo).bitPerfect
      ? i18n.t("common:output.bitPerfect")
      : null,
    route ?? null,
  ].filter((f): f is string => !!f);
}
