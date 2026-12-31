import { afterEach, describe, expect, it } from "vitest";
import type { DacHwParams, SignalPath } from "../../atoms/playback";
import i18n from "../../i18n";
import { setFormatLocale } from "../../lib/localeFormat";
import type { StreamInfo } from "../../types";
import { signalSummary } from "./flow";
import {
  deriveAlterations,
  outputModeFacts,
  signalHeadline,
  signalSourceSummary,
} from "./types";

const dac: DacHwParams = {
  cardIndex: 1,
  cardName: "USB-Audio - iFi (by AMR) HD USB Audio",
  pcmDevice: "hw:CARD=Audio,DEV=0",
  format: "S32_LE",
  rate: 48000,
  channels: 2,
  periodSize: 1024,
  bufferSize: 4096,
  state: "Active",
};

/** Shared mode through PipeWire, the mixer at `mixerRate`. */
function shared(mixerRate: number, over: Partial<SignalPath> = {}): SignalPath {
  return {
    backend: "Normal",
    decodedFormat: "S24_32LE",
    decodedRate: 192000,
    decodedChannels: 2,
    outputFormat: "S24_32LE",
    outputRate: 192000,
    outputChannels: 2,
    outputDevice: null,
    exclusiveMode: false,
    bitPerfect: false,
    volumeNormalization: false,
    userVolume: 1,
    normGainFactor: 1,
    resampledFrom: null,
    resampledTo: null,
    promotedFrom: null,
    promotedTo: null,
    formatFallbackFrom: null,
    formatFallbackTo: null,
    eq: null,
    dac: { ...dac, rate: mixerRate },
    osMixer: {
      server: "PipeWire",
      defaultSinkName: "sink",
      sinkName: "sink",
      sinkFormat: "s32le",
      sinkRate: mixerRate,
      sinkChannels: 2,
      sinkVolume: 1,
      sinkVolumePercent: 100,
      sinkMuted: false,
      virtualRoute: [],
      deviceRate: mixerRate,
    },
    ...over,
  };
}

describe("signalSummary", () => {
  it("calls a PipeWire resample LOSSY and names it", () => {
    const s = signalSummary(shared(48000), null, null);
    expect(s.verdict).toBe("lossy");
    expect(s.headline).toBe("Resampled 192 kHz → 48 kHz by PipeWire");
    expect(s.lossyCount).toBe(1);
    expect(s.allAlterations[0].short).toBe("S24_32LE/192 kHz → S32LE/48 kHz");
  });

  it("keeps a lossless shared path MODIFIED", () => {
    const s = signalSummary(shared(192000), null, null);
    expect(s.verdict).toBe("modified");
    expect(s.headline).toBe("Routed through PipeWire");
  });

  it("calls a muted mixer LOSSY", () => {
    const sp = shared(192000);
    sp.osMixer!.sinkMuted = true;
    const s = signalSummary(sp, null, null);
    expect(s.verdict).toBe("lossy");
    expect(s.headline).toBe("PipeWire has the output muted");
  });

  it("keeps the writer's own resample headline", () => {
    const s = signalSummary(
      shared(192000, {
        backend: "DirectAlsa",
        exclusiveMode: true,
        osMixer: null,
        resampledFrom: 192000,
        resampledTo: 96000,
        dac: { ...dac, format: "S32_LE", rate: 96000 },
      }),
      null,
      null,
    );
    expect(s.verdict).toBe("lossy");
    expect(s.headline).toBe("Resampled 192 kHz → 96 kHz");
  });

  it("is PRISTINE when every bit reaches the DAC", () => {
    const s = signalSummary(
      shared(192000, {
        backend: "DirectAlsa",
        exclusiveMode: true,
        bitPerfect: true,
        osMixer: null,
        dac: { ...dac, format: "S24_LE", rate: 192000 },
      }),
      null,
      null,
    );
    expect(s.verdict).toBe("pristine");
  });

  it("shows the source quality as a readable label", () => {
    const s = signalSummary(
      shared(96000),
      {
        url: "",
        codec: "flac",
        bitDepth: 24,
        sampleRate: 96000,
        audioQuality: "HI_RES_LOSSLESS",
      },
      null,
    );
    expect(s.sourceQuality).toBe("HI-RES LOSSLESS");
    expect(s.nodes[0].tertiary).toBe("HI-RES LOSSLESS");
  });
});

/** Straight to the DAC in bit-perfect mode, nothing changed on the way. That
 *  mode refuses a song the DAC has too few bits for, so those cases turn it off. */
function direct(format: string, over: Partial<SignalPath> = {}): SignalPath {
  return shared(44100, {
    backend: "DirectAlsa",
    exclusiveMode: true,
    bitPerfect: true,
    decodedFormat: format,
    decodedRate: 44100,
    outputFormat: format,
    outputRate: 44100,
    osMixer: null,
    dac: { ...dac, format, rate: 44100 },
    ...over,
  });
}

function local(over: Partial<StreamInfo> = {}): StreamInfo {
  return {
    url: "",
    codec: "FLAC",
    bitDepth: 16,
    sampleRate: 44100,
    channels: 2,
    sampleType: "int",
    audioQuality: "LOCAL",
    ...over,
  };
}

const surround = local({ channels: 6 });
const mono = local({ channels: 1 });
const eightBit = local({ codec: "WAV", bitDepth: 8 });
const float32 = local({ codec: "WAV", bitDepth: 32, sampleType: "float" });
const float64 = local({ codec: "WAV", bitDepth: 64, sampleType: "float" });

describe("local files", () => {
  it("names the source", () => {
    const [source] = signalSummary(direct("S16LE"), local(), null).nodes;
    expect(source).toMatchObject({
      title: "LOCAL FILE",
      primary: "file",
      secondary: "FLAC 16/44.1",
    });
    const online = local({ audioQuality: "LOSSLESS" });
    expect(signalSummary(direct("S16LE"), online, null).nodes[0]).toMatchObject(
      { title: "TIDAL", primary: "stream" },
    );
    expect(signalSummary(direct("S16LE"), null, null).nodes[0].title).toBe(
      "TIDAL",
    );
  });

  it.each([
    ["5.1", surround, "S16LE", "lossy", "6ch → 2ch"],
    ["mono", mono, "S16LE", "altered", "1ch → 2ch"],
    ["float to integer", float32, "S32LE", "lossy", "F32LE → S32LE"],
    ["64-bit float", float64, "F32LE", "lossy", "F64LE → F32LE"],
    ["8-bit", eightBit, "S32LE", "altered", "U8 → S32LE"],
    [
      "mono float",
      { ...float32, channels: 1 },
      "S32LE",
      "lossy",
      "1ch → 2ch · F32LE → S32LE",
    ],
  ] as const)(
    "never calls %s untouched",
    (_name, info, format, state, detail) => {
      const sp = direct(format);
      const derived = deriveAlterations(sp, info);
      expect(derived.isPristine).toBe(false);
      expect(derived.sourceConversion).toMatchObject({ state, detail });

      const s = signalSummary(sp, info, null);
      expect(s.verdict).toBe(state === "lossy" ? "lossy" : "modified");
      expect(s.cables[0]).toMatchObject({ state, caption: "converted" });
      expect(s.allAlterations).toEqual(s.cables[0].alterations);
      expect(s.headline).toBe(`Converted ${detail}`);
      expect(outputModeFacts(sp, info)).not.toContain("Bit-perfect");
    },
  );

  it.each([
    ["16-bit", local(), "S16LE"],
    ["24-bit", local({ bitDepth: 24 }), "S24_32LE"],
    ["float", float32, "F32LE"],
  ])("calls %s stereo pristine when nothing changes it", (_n, info, format) => {
    const s = signalSummary(direct(format), info, null);
    expect(s.verdict).toBe("pristine");
    expect(s.allAlterations).toEqual([]);
    expect(outputModeFacts(direct(format), info)).toContain("Bit-perfect");
  });

  it("does not count silent extra channels as a change", () => {
    const sp = direct("S16LE", { outputChannels: 4 });
    expect(signalSummary(sp, local(), null).verdict).toBe("pristine");
    expect(deriveAlterations(sp, surround).sourceConversion?.detail).toBe(
      "6ch → 2ch",
    );
  });

  it("makes no promise of preserved samples for a converted float file", () => {
    const sp = direct("S32LE", {
      decodedFormat: "F32LE",
      promotedFrom: "F32LE",
      promotedTo: "S32LE",
    });
    const s = signalSummary(sp, float32, null);
    expect(s.allAlterations.map((a) => a.label)).toEqual(["CONVERTED"]);
    expect(s.losslessPromotion).toBe(false);
  });

  it.each([
    ["nothing", { decodedFormat: null, decodedRate: null }],
    ["the song before", { decodedFormat: "S24_32LE", decodedRate: 96000 }],
  ])("ignores a probe that reports %s for an 8-bit file", (_name, stale) => {
    const sp = direct("S16LE", { ...stale, decodedChannels: null });
    const s = signalSummary(sp, eightBit, null);
    expect(s.verdict).toBe("modified");
    expect(s.nodes[1]).toMatchObject({
      primary: "S16LE",
      secondary: "44.1 kHz",
      tertiary: "2ch",
    });
  });

  it("keeps 24-bit ALAC pristine on a DAC that takes only 24 bits", () => {
    const alac = local({ codec: "ALAC", bitDepth: 24 });
    const sp = direct("S24LE", { decodedFormat: "S32LE" });
    expect(signalSummary(sp, alac, null).verdict).toBe("pristine");
    expect(signalSummary(sp, null, null).verdict).toBe("lossy");
  });

  it.each([
    ["24-bit FLAC", local({ bitDepth: 24 }), "S24_32LE", "S16LE"],
    ["24-bit ALAC", local({ codec: "ALAC", bitDepth: 24 }), "S32LE", "S16LE"],
    ["32-bit WAV", local({ codec: "WAV", bitDepth: 32 }), "S32LE", "S24LE"],
  ])(
    "calls %s on a DAC with fewer bits one lossy change",
    (_name, info, decodedFormat, format) => {
      const sp = direct(format, {
        bitPerfect: false,
        decodedFormat,
        promotedFrom: decodedFormat,
        promotedTo: format,
      });
      const s = signalSummary(sp, info, null);
      const detail = `${decodedFormat} → ${format}`;
      expect(s.verdict).toBe("lossy");
      expect(s.headline).toBe(`Converted ${detail}`);
      expect(s.allAlterations).toHaveLength(1);
      expect(s.allAlterations[0]).toMatchObject({
        state: "lossy",
        label: "CONVERTED",
        detail,
      });
      expect([s.lossyCount, s.alteredCount]).toEqual([1, 0]);
      expect(s.bitPerfect).toBe(false);
      expect(outputModeFacts(sp, info)).toEqual(["Exclusive", "ALSA direct"]);
    },
  );

  it("adds a lost bit depth to the 5.1 change", () => {
    const sp = direct("S16LE", {
      bitPerfect: false,
      decodedFormat: "S24_32LE",
      promotedFrom: "S24_32LE",
      promotedTo: "S16LE",
    });
    const s = signalSummary(sp, local({ bitDepth: 24, channels: 6 }), null);
    expect(s.allAlterations.map((a) => a.detail)).toEqual([
      "6ch → 2ch · S24_32LE → S16LE",
    ]);
  });

  it("keeps the decoder's rate for a lossy file on a 16-bit DAC", () => {
    const opus = local({
      codec: "OPUS",
      bitDepth: undefined,
      sampleType: undefined,
    });
    const sp = direct("S16LE", { decodedFormat: "F32LE", decodedRate: 48000 });
    const s = signalSummary(sp, opus, null);
    expect(s.headline).toBe("Converted F32LE → S16LE");
    expect(s.nodes[1].secondary).toBe("48 kHz");
  });

  it("knows the bit depth before the decoder has been probed", () => {
    const sp = direct("S16LE", { bitPerfect: false, decodedFormat: "S16LE" });
    const s = signalSummary(sp, local({ bitDepth: 24 }), null);
    expect(s.verdict).toBe("lossy");
    expect(s.headline).toBe("Converted 24-bit → S16LE");
  });

  it("takes the channel count from the decoder when the file has none", () => {
    const aac = local({
      codec: "AAC",
      bitDepth: undefined,
      sampleType: undefined,
      channels: undefined,
    });
    const sp = direct("F32LE", { decodedChannels: 6 });
    expect(signalSummary(sp, aac, null).headline).toBe("Converted 6ch → 2ch");
    const online = { ...aac, audioQuality: "HIGH" };
    expect(signalSummary(sp, online, null).verdict).toBe("pristine");
  });

  /** Float samples handed to PipeWire. */
  const floatShared = (sinkFormat: string, dacFormat: string) => {
    const sp = shared(44100, {
      decodedFormat: "F32LE",
      decodedRate: 44100,
      outputFormat: "F32LE",
      outputRate: 44100,
      dac: { ...dac, format: dacFormat, rate: 44100 },
    });
    sp.osMixer!.sinkFormat = sinkFormat;
    return sp;
  };

  it("calls a float file lossy when the mixer makes it integer", () => {
    const s = signalSummary(floatShared("s32le", "S32_LE"), float32, null);
    expect(s.verdict).toBe("lossy");
    expect(s.headline).toBe("Converted F32LE → S32LE");
    expect(s.allAlterations.map((a) => a.label)).toEqual(["CONVERTED"]);
  });

  it("calls a float file lossy when only the DAC makes it integer", () => {
    const s = signalSummary(floatShared("float32le", "S32_LE"), float32, null);
    expect(s.allAlterations.map((a) => [a.label, a.state])).toEqual([
      ["OS-LAYER CONVERSION", "lossy"],
    ]);
    expect(s.headline).toBe(
      "PipeWire turned float samples into integers before they reached ALSA",
    );
  });

  it.each([
    ["s32le", "S32_LE"],
    ["float32le", "S32_LE"],
  ])("keeps the online wording for MP3 on a %s mixer", (sink, dacFormat) => {
    const mp3 = local({
      codec: "MP3",
      bitDepth: undefined,
      sampleType: undefined,
    });
    const sp = floatShared(sink, dacFormat);
    const s = signalSummary(sp, mp3, null);
    const online = signalSummary(
      sp,
      { url: "", codec: "AAC", audioQuality: "HIGH" },
      null,
    );
    expect(s.verdict).toBe("modified");
    expect(s.headline).toBe(online.headline);
    expect(s.allAlterations).toEqual(online.allAlterations);
  });

  it("reads like an online song when stereo plays on a surround output", () => {
    const sp = shared(192000);
    sp.osMixer!.sinkChannels = 8;
    const info = local({ bitDepth: 24, sampleRate: 192000 });
    const s = signalSummary(sp, info, null);
    const online = signalSummary(
      sp,
      { ...info, audioQuality: "LOSSLESS" },
      null,
    );
    expect(s.headline).toBe("Routed through PipeWire");
    expect(s.allAlterations).toEqual(online.allAlterations);
    expect(s.nodes[1]).toEqual(online.nodes[1]);
    expect(signalHeadline(sp, mono)).toBe("Converted 1ch → 8ch");
  });

  it("does not call a playing 8-bit file starting when nothing was detected", () => {
    const undetected = { dac: null, osMixer: null };
    const unprobed = shared(44100, {
      ...undetected,
      decodedFormat: null,
      outputFormat: null,
    });
    const text = signalHeadline(unprobed, eightBit);
    expect(text).toBe(signalHeadline(shared(44100, undetected), local()));
    expect(text).not.toContain("starting");
    expect(signalHeadline(unprobed, local())).toBe("Pipeline starting…");
    expect(signalHeadline(unprobed, null)).toBe("Pipeline starting…");
  });

  it("shows a lossy file the way online AAC is shown", () => {
    const sp = direct("S32LE", { decodedFormat: "F32LE" });
    const mp3 = local({
      codec: "MP3",
      bitDepth: undefined,
      sampleType: undefined,
    });
    const aac: StreamInfo = { url: "", codec: "AAC", audioQuality: "HIGH" };
    const s = signalSummary(sp, mp3, null);
    const online = signalSummary(sp, aac, null);
    expect(s.verdict).toBe(online.verdict);
    expect(s.headline).toBe(online.headline);
    expect(s.allAlterations).toEqual(online.allAlterations);
  });

  it("compares with the mixer's channels in normal mode", () => {
    const sp = shared(192000, { outputChannels: 6 });
    const s = signalSummary(sp, surround, null);
    expect(s.verdict).toBe("lossy");
    expect(s.headline).toBe("Converted 6ch → 2ch");
    sp.osMixer!.sinkChannels = 6;
    expect(signalSummary(sp, surround, null).verdict).toBe("modified");
    expect(deriveAlterations(sp, surround).sourceConversion).toBeNull();
  });

  it("leads with the change that costs the most", () => {
    const resampled = { resampledFrom: 22050, resampledTo: 44100 };
    const sp = direct("S16LE", resampled);
    expect(signalHeadline(sp, surround)).toBe("Converted 6ch → 2ch");
    expect(signalHeadline(sp, mono)).toBe("Resampled 22.1 kHz → 44.1 kHz");
    const quieter = direct("S16LE", { userVolume: 0.5 });
    expect(signalHeadline(quieter, mono)).toBe("Converted 1ch → 2ch");
  });

  it("changes nothing for a stream that says nothing about channels", () => {
    const nulls = { channels: null, sampleType: null } as never;
    for (const info of [
      { url: "", codec: "flac", bitDepth: 24, sampleRate: 192000 },
      { url: "", codec: "flac", bitDepth: 24, ...(nulls as object) },
    ]) {
      for (const sp of [
        direct("S24_32LE"),
        direct("S16LE", { decodedFormat: "S24_32LE" }),
        shared(48000),
        shared(192000),
      ]) {
        expect(deriveAlterations(sp, info)).toEqual(
          deriveAlterations(sp, null),
        );
      }
    }
  });
});

describe("the equalizer", () => {
  const eq = { name: "Sennheiser HD 650", unnamed: null, quieterDb: 5 };
  /** 16-bit at full volume, straight to a 32-bit DAC. */
  const exclusive = (over: Partial<SignalPath> = {}) =>
    shared(44100, {
      backend: "DirectAlsa",
      exclusiveMode: true,
      osMixer: null,
      decodedFormat: "S16LE",
      decodedRate: 44100,
      outputFormat: "S32LE",
      outputRate: 44100,
      eq,
      ...over,
    });
  const summary = (sp: SignalPath) => signalSummary(sp, null, null);
  const eqRow = (sp: SignalPath) =>
    summary(sp).allAlterations.find((a) => a.label === "EQ");

  it("is a change on the last cable that loses no bits", () => {
    const s = summary(shared(192000, { eq }));
    expect(s.cables[2].state).toBe("altered");
    expect(s.cables[2].caption).toBe("EQ");
    expect(s.cables[2].alterations).toEqual([
      expect.objectContaining({
        state: "altered",
        label: "EQ",
        detail: "Sennheiser HD 650, 5 dB quieter",
      }),
    ]);
    expect(s.verdict).toBe("modified");
    expect(s.headline).toBe("Sound shaped by the equalizer");
  });

  it("is never pristine, also in exclusive mode at full volume", () => {
    expect(summary(exclusive({ eq: null })).verdict).toBe("pristine");
    const s = summary(exclusive());
    expect(s.isPristineVerdict).toBe(false);
    expect(s.verdict).toBe("modified");
    expect(s.nodes[2].tertiary).toBe("EQ");
  });

  it("shows a wider DAC format as a change without loss", () => {
    const s = summary(exclusive());
    expect(s.lossyCount).toBe(0);
    expect(s.cables[1].alterations).toEqual([
      expect.objectContaining({ state: "altered", detail: "S16LE → S32LE" }),
    ]);
    expect(s.allAlterations.map((a) => a.label)).not.toContain(
      "FORMAT FALLBACK",
    );
  });

  it("names what it uses", () => {
    const named = (over: Partial<NonNullable<SignalPath["eq"]>>) =>
      eqRow(exclusive({ eq: { ...eq, ...over } }))?.detail;
    expect(named({ name: null })).toBe("Your own changes, 5 dB quieter");
    expect(named({ name: null, unnamed: "myPreset" })).toBe(
      "My preset, 5 dB quieter",
    );
    expect(named({ quieterDb: 0 })).toBe("Sennheiser HD 650");
    // Someone else's text, shown as it is.
    expect(named({ name: "$t(common:back) {{db}} <b>&", quieterDb: 0 })).toBe(
      "$t(common:back) {{db}} <b>&",
    );
    expect(named({ name: "$t(common:back) {{db}} <b>&" })).toBe(
      "$t(common:back) {{db}} <b>&, 5 dB quieter",
    );
  });

  it("comes before the volume, which is almost always changed", () => {
    const s = summary(shared(192000, { eq, userVolume: 0.5 }));
    expect(s.headline).toBe("Sound shaped by the equalizer");
    expect(s.cables[2].alterations.map((a) => a.label)).toEqual([
      "EQ",
      "VOLUME",
    ]);
  });

  it("leaves the headline to a loss of bits", () => {
    const s = summary(shared(48000, { eq }));
    expect(s.verdict).toBe("lossy");
    expect(s.headline).toBe("Resampled 192 kHz → 48 kHz by PipeWire");
  });

  it("gets the float its pipeline works in without losing bits", () => {
    const float = {
      decodedFormat: "S32LE",
      outputFormat: "F32LE",
    };
    for (const over of [{ eq }, { eq: null }]) {
      const s = summary(shared(192000, { ...float, ...over }));
      expect(s.verdict).toBe("modified");
      expect(s.headline).not.toContain("Bit-depth reduced");
    }
    const sp = shared(192000, { ...float, eq });
    sp.osMixer!.sinkFormat = "float32le";
    expect(summary(sp).lossyCount).toBe(0);
    // Without the equalizer the mixer does it, and it reads as before.
    sp.outputFormat = "S32LE";
    expect(summary(sp).lossyCount).toBe(1);
  });

  describe("on the way to fewer bits", () => {
    /** Built with the equalizer on, so in float. */
    const viaMixer = (
      decodedFormat: string,
      sinkFormat: string,
      dacFormat: string,
      over: Partial<SignalPath> = {},
    ) => {
      const sp = shared(44100, {
        decodedFormat,
        decodedRate: 44100,
        outputFormat: "F32LE",
        outputRate: 44100,
        eq,
        ...over,
      });
      sp.osMixer!.sinkFormat = sinkFormat;
      sp.dac!.format = dacFormat;
      return sp;
    };
    /** Without the equalizer's own row. */
    const rows = (sp: SignalPath) =>
      summary(sp)
        .allAlterations.filter((a) => a.label !== "EQ")
        .map((a) => [a.state, a.short ?? a.detail, a.reason]);
    const PRESERVED = expect.stringContaining("audio bits preserved");
    const REDUCED = expect.stringContaining("reduced bit depth");

    it("loses some in the mixer, whatever the track has", () => {
      for (const track of ["S16LE", "S24_32LE", "S32LE"]) {
        const sp = viaMixer(track, "s16le", "S16_LE");
        expect(rows(sp)).toEqual([
          ["lossy", "F32LE/44.1 kHz → S16LE/44.1 kHz", REDUCED],
        ]);
        const s = summary(sp);
        expect(s.verdict).toBe("lossy");
        expect(s.headline).toBe("Bit depth reduced F32LE → S16LE by PipeWire");
      }
    });

    it("loses some on the way to the DAC, whatever the track has", () => {
      for (const track of ["S16LE", "S24_32LE"]) {
        const sp = viaMixer(track, "float32le", "S16_LE");
        expect(rows(sp)).toEqual([
          ["lossy", "F32LE/44.1 kHz → S16LE/44.1 kHz", REDUCED],
        ]);
        expect(summary(sp).verdict).toBe("lossy");
      }
      expect(rows(viaMixer("S16LE", "s32le", "S16_LE"))).toEqual([
        ["altered", "F32LE/44.1 kHz → S32LE/44.1 kHz", PRESERVED],
        ["lossy", "S32LE/44.1 kHz → S16LE/44.1 kHz", REDUCED],
      ]);
    });

    it("loses none where 24 bits fit", () => {
      expect(rows(viaMixer("S32LE", "s32le", "S24_LE"))).toEqual([
        ["altered", "F32LE/44.1 kHz → S32LE/44.1 kHz", PRESERVED],
        ["altered", "S32LE/44.1 kHz → S24_32LE/44.1 kHz", PRESERVED],
      ]);
    });

    it("has the track's bits again once it is off", () => {
      const off = { eq: null };
      expect(rows(viaMixer("S16LE", "float32le", "S16_LE", off))).toEqual([
        ["altered", "F32LE/44.1 kHz → S16LE/44.1 kHz", PRESERVED],
      ]);
      expect(rows(viaMixer("S16LE", "s16le", "S16_LE", off))).toEqual([
        ["altered", "F32LE/44.1 kHz → S16LE/44.1 kHz", PRESERVED],
      ]);
      for (const sink of ["float32le", "s16le"])
        expect(rows(viaMixer("S24_32LE", sink, "S16_LE", off))).toEqual([
          ["lossy", "F32LE/44.1 kHz → S16LE/44.1 kHz", REDUCED],
        ]);
      // The float took no more than 24.
      expect(
        summary(viaMixer("S32LE", "s32le", "S24_LE", off)).lossyCount,
      ).toBe(0);
    });

    it("fills the float again when SONE's own level changes the samples", () => {
      const quiet = { eq: null, userVolume: 0.5 };
      const leveled = {
        eq: null,
        volumeNormalization: true,
        normGainFactor: 0.7,
      };
      const LEVELS = ["VOLUME", "REPLAYGAIN"];
      const cuts = (sp: SignalPath) =>
        summary(sp)
          .allAlterations.filter((a) => !LEVELS.includes(a.label))
          .map((a) => [a.state, a.reason]);
      for (const over of [quiet, leveled]) {
        for (const sink of ["float32le", "s16le"]) {
          const sp = viaMixer("S16LE", sink, "S16_LE", over);
          expect(cuts(sp)).toEqual([["lossy", REDUCED]]);
          expect(summary(sp).verdict).toBe("lossy");
        }
        expect(cuts(viaMixer("S16LE", "s32le", "S24_LE", over))).toEqual([
          ["altered", PRESERVED],
          ["altered", PRESERVED],
        ]);
      }
      // Switched on, but the track plays at its own level.
      const unity = { ...leveled, normGainFactor: 1 };
      const unused = { ...leveled, volumeNormalization: false };
      for (const over of [unity, unused])
        expect(cuts(viaMixer("S16LE", "s16le", "S16_LE", over))).toEqual([
          ["altered", PRESERVED],
        ]);
      // Never built for the equalizer: as before.
      const whole = { ...quiet, outputFormat: "S16LE" };
      expect(cuts(viaMixer("S16LE", "float32le", "S16_LE", whole))).toEqual([
        ["altered", PRESERVED],
        ["altered", PRESERVED],
      ]);
    });

    it("says so in exclusive mode", () => {
      const cut = exclusive({
        decodedFormat: "S24_32LE",
        outputFormat: "S16LE",
        dac: { ...dac, format: "S16_LE", rate: 44100 },
      });
      const s = summary(cut);
      expect(s.verdict).toBe("lossy");
      expect(s.headline).toBe("Bit-depth reduced S24_32LE → S16LE");
      expect(s.cables[1].alterations).toEqual([
        expect.objectContaining({
          state: "lossy",
          detail: "S24_32LE → S16LE",
          reason: "Bit-depth reduced S24_32LE → S16LE",
        }),
      ]);
      const before = summary({ ...cut, eq: null });
      expect(before.headline).toBe(s.headline);
      expect(before.cables[1].state).toBe("altered");
      const wide = exclusive({
        dac: { ...dac, format: "S16_LE", rate: 44100 },
      });
      expect(summary(wide).verdict).toBe("lossy");
      expect(summary(exclusive({ decodedFormat: "S24_32LE" })).lossyCount).toBe(
        0,
      );
    });

    it("leaves the other formats as they were", () => {
      // Float is only the equalizer's in normal mode, and only float is.
      const float = exclusive({
        decodedFormat: "S32LE",
        outputFormat: "F32LE",
        dac: { ...dac, format: "FLOAT_LE", rate: 44100 },
        eq: null,
      });
      const narrow = viaMixer("S24_32LE", "s16le", "S16_LE", {
        outputFormat: "S16LE",
        eq: null,
      });
      expect(summary(float).headline).toBe("Bit-depth reduced S32LE → F32LE");
      expect(summary(narrow).headline).toBe(
        "Bit-depth reduced S24_32LE → S16LE",
      );
    });
  });

  it("names the last cable before the system volume does", () => {
    const sp = shared(192000, { eq });
    sp.osMixer!.sinkVolume = 0.5;
    expect(summary(sp).cables[2].caption).toBe("EQ");
  });
});

describe("local files with the equalizer", () => {
  const eq = { name: "Sennheiser HD 650", unnamed: null, quieterDb: 5 };
  const HEADLINE = "Sound shaped by the equalizer";
  /** Normal mode at 44.1 kHz, built in float for the equalizer. */
  const float = (
    decodedFormat: string | null,
    sinkFormat: string,
    dacFormat: string,
    over: Partial<SignalPath> = {},
  ) => {
    const sp = shared(44100, {
      decodedFormat,
      decodedRate: decodedFormat ? 44100 : null,
      outputFormat: "F32LE",
      outputRate: 44100,
      eq,
      dac: { ...dac, format: dacFormat, rate: 44100 },
      ...over,
    });
    sp.osMixer!.sinkFormat = sinkFormat;
    return sp;
  };
  /** Exclusive mode in the equalizer's wide format; never bit-perfect. */
  const wide = (decodedFormat: string, over: Partial<SignalPath> = {}) =>
    direct("S32LE", { bitPerfect: false, decodedFormat, eq, ...over });
  const online: StreamInfo = {
    url: "",
    codec: "flac",
    bitDepth: 16,
    sampleRate: 44100,
    audioQuality: "LOSSLESS",
  };
  const rows = (sp: SignalPath, info: StreamInfo | null) =>
    signalSummary(sp, info, null).allAlterations.map((a) => [
      a.label,
      a.state,
      a.short ?? a.detail,
    ]);
  const EQ_ROW = ["EQ", "altered", "Sennheiser HD 650, 5 dB quieter"];

  it.each([
    ["16-bit", local(), "S16LE"],
    ["24-bit", local({ bitDepth: 24 }), "S24_32LE"],
    ["24-bit ALAC", local({ codec: "ALAC", bitDepth: 24 }), "S32LE"],
    [
      "MP3",
      local({ codec: "MP3", bitDepth: undefined, sampleType: undefined }),
      "F32LE",
    ],
  ])("reads a %s file like an online song in normal mode", (_n, info, fmt) => {
    for (const [sink, dacFormat] of [
      ["s32le", "S32_LE"],
      ["float32le", "S32_LE"],
      ["float32le", "S16_LE"],
      ["s16le", "S16_LE"],
    ]) {
      for (const over of [{}, { eq: null }, { eq: null, userVolume: 0.5 }]) {
        const sp = float(fmt, sink, dacFormat, over);
        const stream = { ...online, bitDepth: info.bitDepth };
        expect(deriveAlterations(sp, info).sourceConversion).toBeNull();
        const s = signalSummary(sp, info, null);
        const tidal = signalSummary(sp, stream, null);
        expect(s.cables[0].state).toBe("pristine");
        expect(s.allAlterations).toEqual(tidal.allAlterations);
        expect([s.verdict, s.headline]).toEqual([
          tidal.verdict,
          tidal.headline,
        ]);
      }
    }
    const s = signalSummary(float(fmt, "s32le", "S32_LE"), info, null);
    expect([s.verdict, s.headline]).toEqual(["modified", HEADLINE]);
    expect(s.cables[2].caption).toBe("EQ");
  });

  it("reads an integer file like an online song in exclusive mode", () => {
    for (const [info, fmt] of [
      [local(), "S16LE"],
      [local({ bitDepth: 24 }), "S24_32LE"],
      [local({ codec: "WAV", bitDepth: 32 }), "S32LE"],
    ] as const) {
      const sp = wide(fmt);
      const s = signalSummary(sp, info, null);
      expect(deriveAlterations(sp, info).sourceConversion).toBeNull();
      expect(s.allAlterations).toEqual(
        signalSummary(sp, null, null).allAlterations,
      );
      expect([s.verdict, s.headline]).toEqual(["modified", HEADLINE]);
      expect(s.isPristineVerdict).toBe(false);
      expect(s.nodes[2].tertiary).toBe("EQ");
    }
    expect(rows(wide("S16LE"), local())).toEqual([
      ["CONTAINER REPACK", "altered", "S16LE → S32LE"],
      EQ_ROW,
    ]);
  });

  it("still says what a 16-bit DAC takes away in exclusive mode", () => {
    const narrow = direct("S16LE", {
      bitPerfect: false,
      decodedFormat: "S24_32LE",
      eq,
    });
    const s = signalSummary(narrow, local({ bitDepth: 24 }), null);
    expect(s.verdict).toBe("lossy");
    expect(s.headline).toBe("Converted S24_32LE → S16LE");
    expect(rows(narrow, local({ bitDepth: 24 }))).toEqual([
      ["CONVERTED", "lossy", "S24_32LE → S16LE"],
      EQ_ROW,
    ]);
  });

  it("keeps a float file's samples float up to a float DAC", () => {
    const sp = float("F32LE", "float32le", "FLOAT_LE");
    expect(rows(sp, float32)).toEqual([EQ_ROW]);
    const s = signalSummary(sp, float32, null);
    expect([s.verdict, s.headline]).toEqual(["modified", HEADLINE]);
    expect(rows({ ...sp, eq: null }, float32)).toEqual([]);
  });

  it("calls a float file lossy where its samples become integers", () => {
    for (const over of [{}, { eq: null }]) {
      const row = over.eq === null ? [] : [EQ_ROW];
      const atDac = float("F32LE", "float32le", "S32_LE", over);
      expect(rows(atDac, float32)).toEqual([
        ...row,
        ["OS-LAYER CONVERSION", "lossy", "F32LE/44.1 kHz → S32LE/44.1 kHz"],
      ]);
      expect(signalSummary(atDac, float32, null).headline).toBe(
        "PipeWire turned float samples into integers before they reached ALSA",
      );
      const inMixer = float("F32LE", "s32le", "S32_LE", over);
      expect(rows(inMixer, float32)).toEqual([
        ["CONVERTED", "lossy", "F32LE → S32LE"],
        ...row,
      ]);
      expect(signalSummary(inMixer, float32, null).headline).toBe(
        "Converted F32LE → S32LE",
      );
    }
    const exclusive = wide("F32LE");
    expect(rows(exclusive, float32)).toEqual([
      ["CONVERTED", "lossy", "F32LE → S32LE"],
      EQ_ROW,
    ]);
    expect(signalSummary(exclusive, float32, null).verdict).toBe("lossy");
  });

  it("names a 64-bit float file's conversion", () => {
    const sp = float(null, "float32le", "FLOAT_LE");
    expect(rows(sp, float64)).toEqual([
      ["CONVERTED", "lossy", "F64LE → F32LE"],
      EQ_ROW,
    ]);
  });

  it("calls real 32-bit audio lossy in the float it works in", () => {
    const info = local({ codec: "WAV", bitDepth: 32 });
    const sp = float("S32LE", "s32le", "S32_LE");
    for (const path of [sp, { ...sp, eq: null }]) {
      const s = signalSummary(path, info, null);
      expect(s.verdict).toBe("lossy");
      expect(s.headline).toBe("Converted S32LE → F32LE");
      expect(s.cables[0].alterations).toEqual([
        expect.objectContaining({ state: "lossy", detail: "S32LE → F32LE" }),
      ]);
      expect(s.lossyCount).toBe(1);
    }
  });

  it("shows an 8-bit file's widening and the equalizer, which leads", () => {
    const sp = float(null, "s32le", "S32_LE", { decodedChannels: null });
    const s = signalSummary(sp, eightBit, null);
    expect(s.cables[0]).toMatchObject({ state: "altered" });
    expect(rows(sp, eightBit)).toEqual([
      ["CONVERTED", "altered", "U8 → F32LE"],
      ["MIX CONVERSION", "altered", "F32LE/44.1 kHz → S32LE/44.1 kHz"],
      EQ_ROW,
    ]);
    expect([s.verdict, s.headline]).toEqual(["modified", HEADLINE]);
    expect(s.nodes[1]).toMatchObject({
      primary: "F32LE",
      secondary: "44.1 kHz",
      tertiary: "2ch",
    });
    expect(rows(wide("S16LE", { decodedFormat: null }), eightBit)).toEqual([
      ["CONVERTED", "altered", "U8 → S32LE"],
      EQ_ROW,
    ]);
  });

  it("shows a channel change with the equalizer in both modes", () => {
    for (const sp of [float("S16LE", "s32le", "S32_LE"), wide("S16LE")]) {
      const down = signalSummary(sp, surround, null);
      expect(down.cables[0].alterations).toEqual([
        expect.objectContaining({ state: "lossy", detail: "6ch → 2ch" }),
      ]);
      expect(down.allAlterations.map((a) => a.label)).toContain("EQ");
      expect([down.verdict, down.headline]).toEqual([
        "lossy",
        "Converted 6ch → 2ch",
      ]);
      const up = signalSummary(sp, mono, null);
      expect(up.cables[0].alterations).toEqual([
        expect.objectContaining({ state: "altered", detail: "1ch → 2ch" }),
      ]);
      expect([up.verdict, up.headline]).toEqual(["modified", HEADLINE]);
    }
  });

  it("gives an online song the same answers with and without its stream", () => {
    for (const sp of [
      float("S16LE", "s32le", "S32_LE"),
      float("S16LE", "float32le", "S16_LE"),
      float("S16LE", "s16le", "S16_LE", { eq: null }),
      float("S24_32LE", "s16le", "S16_LE", { eq: null, userVolume: 0.5 }),
      wide("S16LE"),
      wide("S24_32LE", { outputFormat: "S16LE" }),
    ]) {
      expect(deriveAlterations(sp, online)).toEqual(
        deriveAlterations(sp, null),
      );
      expect(signalSummary(sp, online, null).allAlterations).toEqual(
        signalSummary(sp, null, null).allAlterations,
      );
      expect(signalHeadline(sp, online)).toBe(signalHeadline(sp, null));
    }
  });
});

describe("in another language", () => {
  afterEach(async () => {
    setFormatLocale("en", []);
    await i18n.changeLanguage("en");
    i18n.removeResourceBundle("de", "player");
  });

  it("translates whole phrases and reaches the same verdict", async () => {
    i18n.addResourceBundle("de", "player", {
      signalPath: {
        headline: { resampledBy: "{{server}}: {{from}} wird zu {{to}}" },
        change: { mixConversion: "Mixer-Umwandlung" },
      },
    });
    await i18n.changeLanguage("de");
    const s = signalSummary(shared(48000), null, null);
    expect(s.verdict).toBe("lossy");
    expect(s.headline).toBe("PipeWire: 192 kHz wird zu 48 kHz");
    expect(s.allAlterations[0].label).toBe("MIXER-UMWANDLUNG");
  });

  it("translates a local file's conversion", async () => {
    i18n.addResourceBundle("de", "player", {
      signalPath: {
        node: { localFile: "Lokale Datei", channels: "{{channels}} Kan." },
        headline: { converted: "Umgewandelt: {{detail}}" },
        change: { converted: "Umgewandelt" },
        caption: { converted: "umgewandelt" },
        reason: { convertedLossy: "Ein Teil geht verloren" },
      },
    });
    await i18n.changeLanguage("de");
    const s = signalSummary(direct("S16LE"), surround, null);
    expect(s.nodes[0].title).toBe("LOKALE DATEI");
    expect(s.headline).toBe("Umgewandelt: 6 Kan. → 2 Kan.");
    expect(s.cables[0].caption).toBe("umgewandelt");
    expect(s.allAlterations[0]).toMatchObject({
      label: "UMGEWANDELT",
      detail: "6 Kan. → 2 Kan.",
      reason: "Ein Teil geht verloren",
    });
  });

  it("writes rates and levels the way the language does", () => {
    const stream = { codec: "flac", bitDepth: 24, sampleRate: 44100 } as never;
    const sp = shared(48000, {
      decodedRate: 44100,
      resampledFrom: 88200,
      resampledTo: 44100,
      userVolume: 0.5,
      volumeNormalization: true,
      normGainFactor: 0.708,
    });
    const numbers = () => {
      const s = signalSummary(sp, stream, null);
      return [
        signalSourceSummary(stream),
        s.nodes[0].secondary,
        s.nodes[1].secondary,
        s.cables[1].caption,
        ...s.allAlterations
          .map((a) => a.detail)
          .filter((detail) => /dB|88/.test(detail)),
      ];
    };
    expect(numbers()).toEqual([
      "FLAC 24/44.1",
      "FLAC 24/44.1",
      "44.1 kHz",
      "resample 88.2k→44.1k",
      "88.2 kHz → 44.1 kHz",
      "79% (-6.0 dB)",
      "-3.0 dB (×0.708)",
    ]);
    const english = numbers();
    setFormatLocale("pl", []);
    expect(numbers()).toEqual(
      english.map((text) => text!.replace(/(\d)\.(\d)/g, "$1,$2")),
    );
  });
});

describe("outputModeFacts", () => {
  const base = {
    backend: "Normal",
    exclusiveMode: false,
    bitPerfect: false,
  } as never;
  it("names normal output and its sound server", () => {
    expect(
      outputModeFacts(
        {
          ...(base as object),
          osMixer: { server: "PipeWire" },
        } as never,
        null,
      ),
    ).toEqual(["Normal", "PipeWire"]);
  });
  it("names exclusive bit-perfect ALSA output without raw backend ids", () => {
    expect(
      outputModeFacts(
        {
          ...(base as object),
          backend: "DirectAlsa",
          exclusiveMode: true,
          bitPerfect: true,
        } as never,
        null,
      ),
    ).toEqual(["Exclusive", "Bit-perfect", "ALSA direct"]);
  });
  it("is empty while idle", () => {
    expect(outputModeFacts(null, null)).toEqual([]);
  });
});
