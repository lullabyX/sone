import { afterEach, expect, it } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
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

it("hides the format in a narrow player bar, never the badge", () => {
  badge(44100);
  const hidesWhenNarrow = "group-data-narrow/extras:hidden";
  const hides = (text: string) =>
    screen.getByText(text).closest(`[class~="${hidesWhenNarrow}"]`) !== null;
  expect(hides("16-BIT 44.1kHz FLAC")).toBe(true);
  expect(hides("LOSSLESS")).toBe(false);
});
