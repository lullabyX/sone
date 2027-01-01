import { afterEach, expect, it } from "vitest";
import { cleanup, render } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import { currentTrackAtom, streamInfoAtom } from "../atoms/playback";
import { localSong } from "../lib/localLibrary.fixture";
import { setFormatLocale } from "../lib/localeFormat";
import type { StreamInfo, Track } from "../types";
import QualityBadge from "./QualityBadge";

afterEach(() => {
  cleanup();
  setFormatLocale("en", []);
});

const stream: StreamInfo = {
  url: "",
  codec: "FLAC",
  bitDepth: 24,
  sampleRate: 96000,
  audioQuality: "LOCAL",
};

function textFor(track: Track, info: StreamInfo | null) {
  const store = createStore();
  store.set(currentTrackAtom, track);
  store.set(streamInfoAtom, info);
  const { container } = render(
    <Provider store={store}>
      <QualityBadge />
    </Provider>,
  );
  return container.textContent;
}

function badge(sampleRate: number) {
  const store = createStore();
  store.set(streamInfoAtom, {
    audioQuality: "LOSSLESS",
    bitDepth: 16,
    sampleRate,
    codec: "FLAC",
  } as never);
  const { container } = render(
    <Provider store={store}>
      <QualityBadge />
    </Provider>,
  );
  return container.textContent;
}

it("says LOCAL with the real format above it", () => {
  expect(textFor(localSong(1), stream)).toBe("24-BIT 96kHz FLACLOCAL");
  expect(textFor(localSong(1), null)).toBe("LOCAL");
});

it("does not show the song before it while a local song starts", () => {
  const online = { ...stream, audioQuality: "HI_RES_LOSSLESS" };
  expect(textFor(localSong(1), online)).toBe("LOCAL");
});

it("does not keep saying LOCAL on a video after a local song", () => {
  const video = { id: 7, title: "Clip", itemType: "video" } as Track;
  expect(textFor(video, stream)).toBe("");
});

it("shows online songs as before", () => {
  const song = { id: 7, title: "Song", audioQuality: "LOSSLESS" } as Track;
  const online = { ...stream, audioQuality: "HI_RES_LOSSLESS" };
  expect(textFor(song, online)).toBe("24-BIT 96kHz FLACHI-RES LOSSLESS");
  expect(textFor(song, null)).toBe("LOSSLESS");
});

it("writes the sample rate the way the language does", () => {
  expect(badge(44100)).toContain("16-BIT 44.1kHz FLAC");
  cleanup();
  setFormatLocale("de", []);
  expect(badge(44100)).toContain("16-BIT 44,1kHz FLAC");
});

it("writes a local file's sample rate the way the language does", () => {
  setFormatLocale("de", []);
  expect(textFor(localSong(1), { ...stream, sampleRate: 44100 })).toBe(
    "24-BIT 44,1kHz FLACLOCAL",
  );
});
