import { afterEach, expect, it } from "vitest";
import { cleanup, render } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import { streamInfoAtom } from "../atoms/playback";
import { setFormatLocale } from "../lib/localeFormat";
import QualityBadge from "./QualityBadge";

afterEach(() => {
  cleanup();
  setFormatLocale("en", []);
});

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

it("writes the sample rate the way the language does", () => {
  expect(badge(44100)).toContain("16-BIT 44.1kHz FLAC");
  cleanup();
  setFormatLocale("de", []);
  expect(badge(44100)).toContain("16-BIT 44,1kHz FLAC");
});
