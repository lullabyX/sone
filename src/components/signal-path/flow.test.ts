import { afterEach, describe, expect, it } from "vitest";
import type { DacHwParams, SignalPath } from "../../atoms/playback";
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
});
