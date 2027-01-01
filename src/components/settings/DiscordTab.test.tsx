import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { Provider, createStore } from "jotai";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string) => {
    if (cmd === "get_discord_rpc") return Promise.resolve(true);
    if (cmd === "get_discord_status_text") return Promise.resolve("");
    return Promise.resolve(false);
  }),
}));

import DiscordTab from "./DiscordTab";
import { currentTrackAtom } from "../../atoms/playback";
import type { Track } from "../../types";

afterEach(cleanup);

describe("DiscordTab", () => {
  it("names the status text field by its label", async () => {
    render(
      <Provider store={createStore()}>
        <DiscordTab />
      </Provider>,
    );
    const field = await screen.findByRole("textbox", { name: "Status text" });
    expect(field).toBeTruthy();
  });

  const preview = async (track: Track) => {
    const store = createStore();
    store.set(currentTrackAtom, track);
    const { container } = render(
      <Provider store={store}>
        <DiscordTab />
      </Provider>,
    );
    await screen.findByText("On your profile");
    return container.querySelector("img")?.getAttribute("src");
  };

  it("previews a local song with the SONE logo and no TIDAL button", async () => {
    const image = await preview({
      id: 2 ** 52,
      title: "Mine",
      duration: 100,
      artist: { id: 0, name: "Me" },
      album: { id: 0, title: "", cover: "local:ab" },
    });
    expect(image).toBe("/sone-icon.png");
    expect(screen.getByText("SONE")).toBeTruthy();
    expect(screen.queryByText("Listen on TIDAL")).toBeNull();
  });

  it("previews an online track with its cover and the TIDAL button", async () => {
    const image = await preview({
      id: 1,
      title: "Online",
      duration: 100,
      album: { id: 3, title: "Album", cover: "aa-bb" },
    });
    expect(image).toContain("/aa/bb/");
    expect(screen.getByText("Listen on TIDAL")).toBeTruthy();
  });
});
