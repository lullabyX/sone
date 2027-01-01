import type { Band, EqState, OutputView, Preset } from "../../api/equalizer";

export const CORRECTION: Band[] = [
  { shape: "lowShelf", freq: 105, gain: 5.5, q: 0.7 },
  { shape: "peak", freq: 3300, gain: -3.5, q: 2.7 },
];

export const outputView = (over: Partial<OutputView> = {}): OutputView => ({
  key: "usb:dac",
  name: "iFi Zen DAC",
  on: true,
  taste: [0, 0, 0, 0, 0],
  tasteMoved: false,
  preset: null,
  alsoUsedOn: [],
  ...over,
});

export const headphones = (over: Partial<Preset> = {}): Preset => ({
  id: "opra:hd650",
  kind: "headphones",
  name: "Sennheiser HD 650",
  unnamed: null,
  version: "Harman Target",
  credit: {
    maker: "oratory1990",
    measuredBy: null,
    link: "https://example.org/hd650.pdf",
    viaOpra: true,
  },
  hasOtherVersions: true,
  basedOn: null,
  bands: CORRECTION,
  original: CORRECTION,
  taste: null,
  trial: false,
  ...over,
});

export const ownPreset = (over: Partial<Preset> = {}): Preset =>
  headphones({
    id: "own:1",
    kind: "own",
    name: "Late nights",
    version: null,
    credit: null,
    hasOtherVersions: null,
    bands: [],
    original: [],
    taste: [3, 0, 0, 0, 0],
    ...over,
  });

export const eqState = (over: Partial<EqState> = {}): EqState => ({
  rev: 1,
  status: "ready",
  current: outputView(),
  next: null,
  presets: [],
  changing: false,
  quieterDb: 0,
  canHold: false,
  delayMs: 200,
  canTellOutputs: true,
  sharedPorts: false,
  saveFailed: false,
  fileProblem: null,
  changedDespiteProblem: false,
  undo: { newest: 0, works: [] },
  ...over,
});
