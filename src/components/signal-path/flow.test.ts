import { afterEach, describe, expect, it } from "vitest";
import type { DacHwParams, SignalPath } from "../../atoms/playback";
import type { StreamInfo } from "../../types";
import i18n from "../../i18n";
import { setFormatLocale } from "../../lib/localeFormat";
import { signalSummary } from "./flow";
import { outputModeFacts, signalSourceSummary } from "./types";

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
      outputModeFacts({
        ...(base as object),
        osMixer: { server: "PipeWire" },
      } as never),
    ).toEqual(["Normal", "PipeWire"]);
  });
  it("names exclusive bit-perfect ALSA output without raw backend ids", () => {
    expect(
      outputModeFacts({
        ...(base as object),
        backend: "DirectAlsa",
        exclusiveMode: true,
        bitPerfect: true,
      } as never),
    ).toEqual(["Exclusive", "Bit-perfect", "ALSA direct"]);
  });
  it("is empty while idle", () => {
    expect(outputModeFacts(null)).toEqual([]);
  });
  it("names only the cast route while casting, never the local mixer", () => {
    expect(
      outputModeFacts({
        ...(base as object),
        backend: "Cast",
        osMixer: { server: "PipeWire" },
      } as never),
    ).toEqual(["Cast"]);
  });
});

describe("signal flow while casting", () => {
  const cast = (over: Partial<SignalPath> = {}): SignalPath =>
    shared(48000, {
      backend: "Cast",
      castDevice: "Living Room TV",
      outputDevice: "Living Room TV",
      dac: null,
      osMixer: null,
      ...over,
    });
  const flac = (over: Partial<StreamInfo> = {}): StreamInfo => ({
    url: "",
    codec: "flac",
    bitDepth: 24,
    sampleRate: 96000,
    ...over,
  });
  const chain = (s: ReturnType<typeof signalSummary>) =>
    s.nodes.map((n) =>
      [n.title, n.primary, n.secondary].filter((v) => v).join(" "),
    );

  it("cast flow shows unmodified hop and device", () => {
    const s = signalSummary(cast(), flac(), null);
    expect(chain(s)).toEqual([
      "TIDAL stream FLAC 24/96",
      "SONE (unmodified)",
      "Living Room TV FLAC 24/96",
    ]);
    expect(s.cables).toHaveLength(2);
    expect(s.allAlterations).toEqual([]);
    expect(s.castNote).toBeNull();
  });

  it("calls an untouched cast SENT UNMODIFIED, never PRISTINE", () => {
    const s = signalSummary(cast(), flac(), null);
    expect(s.verdict).toBe("sent");
    expect(s.isPristineVerdict).toBe(false);
    expect(s.headline).toBe(
      "SONE sends the stream untouched; the device applies its own volume.",
    );
  });

  it("cast flow shows normalized when normalization on", () => {
    const s = signalSummary(
      cast({ volumeNormalization: true, normGainFactor: 0.5 }),
      flac(),
      null,
    );
    expect(chain(s)[1]).toBe("SONE (normalized)");
    expect(s.allAlterations.map((a) => a.label)).toEqual(["REPLAYGAIN"]);
    expect(s.verdict).toBe("modified");
    expect(s.headline).toBe("ReplayGain applied · -6.0 dB");
  });

  it("cast flow ignores the local DAC and software volume", () => {
    const s = signalSummary(cast({ dac, userVolume: 0.3 }), flac(), null);
    expect(s.allAlterations).toEqual([]);
    expect(s.verdict).toBe("sent");
  });

  it("cast flow has no equalizer, which belongs to this computer", () => {
    const s = signalSummary(
      cast({ eq: { name: "HD 650", unnamed: null, quieterDb: 5 } }),
      flac(),
      null,
    );
    expect(s.allAlterations).toEqual([]);
    expect(s.verdict).toBe("sent");
  });

  it("cast downgrade note shows original rate", () => {
    const s = signalSummary(
      cast(),
      flac({ bitDepth: 16, sampleRate: 44100, castDowngradedFrom: 192000 }),
      null,
    );
    expect(s.verdict).toBe("deviceLimit");
    expect(s.castNote).toBe(
      "Device limit: playing TIDAL's 44.1 kHz version (original 192 kHz)",
    );
    expect(
      signalSummary(cast(), flac({ castDowngradedFrom: 176400 }), null)
        .castNote,
    ).toBe(
      "Device limit: playing TIDAL's 44.1 kHz version (original 176.4 kHz)",
    );
  });

  it("leaves a local bit-perfect path PRISTINE", () => {
    const s = signalSummary(
      shared(192000, {
        backend: "DirectAlsa",
        exclusiveMode: true,
        bitPerfect: true,
        osMixer: null,
        dac: { ...dac, format: "S24_LE", rate: 192000 },
      }),
      flac({ sampleRate: 192000 }),
      null,
    );
    expect(s.verdict).toBe("pristine");
    expect(s.isPristineVerdict).toBe(true);
    expect(s.castVerdict).toBeNull();
  });
});
