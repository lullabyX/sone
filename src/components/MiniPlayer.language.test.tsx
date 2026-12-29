import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";

const events = vi.hoisted(() => ({
  update: undefined as ((e: { payload: unknown }) => void) | undefined,
  language: undefined as ((e: { payload: string }) => void) | undefined,
}));
vi.mock("./ResizeEdges", () => ({ default: () => null }));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    listen: (_name: string, handler: (e: { payload: unknown }) => void) => {
      events.update = handler;
      return Promise.resolve(() => {});
    },
  }),
}));
vi.mock("@tauri-apps/api/event", () => ({
  emitTo: vi.fn(() => Promise.resolve()),
  listen: (name: string, handler: (e: { payload: string }) => void) => {
    if (name === "language-changed") events.language = handler;
    return Promise.resolve(() => {});
  },
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string) =>
    cmd === "get_system_languages" ? [] : undefined,
  ),
}));

import { invoke } from "@tauri-apps/api/core";
import type { MiniplayerState } from "../hooks/useMiniplayerEmitter";
import i18n from "../i18n";
import { followLanguage } from "../i18n/showLanguage";
import { setTestLanguages } from "../i18n/testLanguages";
import MiniPlayer from "./MiniPlayer";

const state: MiniplayerState = {
  track: { id: 1, title: "T", album: { id: 0 } },
  isPlaying: false,
  position: 0,
  duration: 10,
  isFavorite: false,
  shuffle: false,
  repeat: 0,
  volume: 1,
  playbackSourceLabel: {
    type: "favorites",
    id: "favorites",
    name: "Loved Tracks",
  },
  volumeLock: { device: null },
  accentColor: "#fff",
};

beforeEach(() => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  i18n.addResourceBundle("de", "common", {
    lovedTracks: "Lieblingstitel",
    unknownArtistShort: "Unbekannt",
  });
  i18n.addResourceBundle("de", "player", {
    playingFrom: "Wiedergabe aus <name>{{name}}</name>",
    volume: {
      disabledBitPerfect: "Lautstärke gesperrt",
      deviceFixed: "{{device}}: feste Lautstärke",
    },
  });
});
afterEach(async () => {
  cleanup();
  vi.unstubAllGlobals();
  await act(() => i18n.changeLanguage("en"));
  i18n.removeResourceBundle("de", "common");
  i18n.removeResourceBundle("de", "player");
});

it("names the source and a missing artist in its own window's language", async () => {
  render(<MiniPlayer />);
  act(() => events.update!({ payload: state }));
  expect(screen.getByText("Playing from Loved Tracks")).toBeTruthy();
  expect(screen.getByText("Unknown")).toBeTruthy();
  expect(screen.getByTitle("Volume disabled in bit-perfect mode")).toBeTruthy();

  await act(() => i18n.changeLanguage("de"));
  expect(screen.getByText("Wiedergabe aus Lieblingstitel")).toBeTruthy();
  expect(screen.getByText("Unbekannt")).toBeTruthy();
  expect(screen.getByTitle("Lautstärke gesperrt")).toBeTruthy();

  act(() =>
    events.update!({
      payload: { ...state, volumeLock: { device: "Living Room" } },
    }),
  );
  expect(screen.getByTitle("Living Room: feste Lautstärke")).toBeTruthy();
});

it("starts in the saved language, follows the main window and never changes the backend's", async () => {
  setTestLanguages({
    de: { player: { playingFrom: "Wiedergabe aus <name>{{name}}</name>" } },
  });
  localStorage.setItem("sone.language.v1", '"de"');
  await followLanguage();
  render(<MiniPlayer />);
  act(() => events.update!({ payload: state }));
  expect(screen.getByText("Wiedergabe aus Lieblingstitel")).toBeTruthy();

  act(() => events.language!({ payload: "en" }));
  expect(await screen.findByText("Playing from Loved Tracks")).toBeTruthy();
  act(() => events.language!({ payload: "de" }));
  expect(await screen.findByText("Wiedergabe aus Lieblingstitel")).toBeTruthy();
  expect(vi.mocked(invoke).mock.calls.map(([cmd]) => cmd)).not.toContain(
    "set_language",
  );
  localStorage.removeItem("sone.language.v1");
});
