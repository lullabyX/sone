import { afterEach, describe, it, expect, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { PropsWithChildren } from "react";

import PlayerBar, { PlayingFromLabel } from "./PlayerBar";
import {
  currentTrackAtom,
  playbackSourceAtom,
  streamInfoAtom,
} from "../atoms/playback";
import { currentViewAtom } from "../atoms/navigation";
import { ToastProvider } from "../contexts/ToastContext";
import type { PlaybackSource, Track } from "../types";

vi.mock("@tauri-apps/api/event", async (original) => ({
  ...(await original<object>()),
  listen: () => Promise.resolve(() => {}),
}));

// PlayingFromLabel reads playbackSourceAtom and uses useNavigation (pure jotai
// setters) — no Tauri bridge involved, so a jotai Provider is all we need.
function renderWithSource(source: PlaybackSource | null) {
  const store = createStore();
  store.set(playbackSourceAtom, source);
  const wrapper = ({ children }: PropsWithChildren) => (
    <Provider store={store}>{children}</Provider>
  );
  return { store, ...render(<PlayingFromLabel />, { wrapper }) };
}

const source = (over: Partial<PlaybackSource>): PlaybackSource => ({
  type: "playlist",
  id: "123",
  name: "My Playlist",
  tracks: [],
  ...over,
});

describe("PlayingFromLabel", () => {
  afterEach(cleanup);

  it("renders a navigable source as a clickable button", () => {
    renderWithSource(source({ type: "playlist", name: "My Playlist" }));
    // getByRole throws if the button is absent — that is the assertion.
    expect(screen.getByRole("button", { name: "My Playlist" })).not.toBeNull();
  });

  it("renders the recommendations source as a clickable button", () => {
    renderWithSource(
      source({ type: "playlist-recs", name: "My Playlist: Recommended" }),
    );
    expect(
      screen.getByRole("button", { name: "My Playlist: Recommended" }),
    ).not.toBeNull();
  });

  it("navigates to the playlist when the recommendations label is clicked", () => {
    const { store } = renderWithSource(
      source({
        type: "playlist-recs",
        id: "123",
        name: "My Playlist: Recommended",
      }),
    );
    fireEvent.click(
      screen.getByRole("button", { name: "My Playlist: Recommended" }),
    );
    expect(store.get(currentViewAtom)).toMatchObject({
      type: "playlist",
      playlistId: "123",
    });
  });

  it("navigates to the save for later page when its label is clicked", () => {
    const { store } = renderWithSource(
      source({
        type: "save-for-later",
        id: "save-for-later",
        name: "Save for Later",
      }),
    );
    fireEvent.click(screen.getByRole("button", { name: "Save for Later" }));
    expect(store.get(currentViewAtom)).toMatchObject({ type: "saveForLater" });
  });

  it.each([
    [{ type: "local", id: "local", name: "Local" }, { type: "local" }],
    [
      { type: "local-album", id: 2 ** 52 + 7, name: "Mine" },
      { type: "localAlbum", albumId: 2 ** 52 + 7 },
    ],
  ])("opens the page of the source %j", (over, view) => {
    const { store } = renderWithSource(source(over));
    fireEvent.click(screen.getByRole("button", { name: over.name }));
    expect(store.get(currentViewAtom)).toMatchObject(view);
  });

  it("renders an unknown source type as plain non-clickable text", () => {
    renderWithSource(source({ type: "mystery", name: "Mystery" }));
    expect(screen.queryByRole("button")).toBeNull();
    expect(screen.queryByText("Mystery")).not.toBeNull();
  });

  it.each(["radio", "mix"])("opens a %s with what it is based on", (type) => {
    const radioOf = { kind: "artist" as const, name: "Band" };
    const { store } = renderWithSource(
      source({ type, id: "m1", name: "Band Radio", radioOf }),
    );
    fireEvent.click(screen.getByRole("button", { name: "Band Radio" }));
    expect(store.get(currentViewAtom)).toMatchObject({
      type: "mix",
      mixInfo: { title: "Band Radio", radioOf },
    });
  });
});

describe("the right group", () => {
  afterEach(cleanup);

  it("never hides the format, and lets it wrap where the room runs out", () => {
    const store = createStore();
    store.set(currentTrackAtom, { id: 1, title: "Song", duration: 1 } as Track);
    store.set(streamInfoAtom, {
      url: "",
      audioQuality: "HI_RES_LOSSLESS",
      bitDepth: 24,
      sampleRate: 192000,
      codec: "FLAC",
    });
    render(
      <Provider store={store}>
        <ToastProvider>
          <PlayerBar />
        </ToastProvider>
      </Provider>,
    );
    for (const text of ["24-BIT 192kHz FLAC", "HI-RES LOSSLESS"]) {
      const shown = screen.getByText(text);
      expect(shown.closest(".whitespace-nowrap")).toBeNull();
      expect(shown.closest('[class*="hidden"]')).toBeNull();
    }
  });
});
