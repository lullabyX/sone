import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Provider, createStore } from "jotai";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string) => {
    if (cmd === "get_discord_rpc") return Promise.resolve(true);
    if (cmd === "get_discord_status_text") return Promise.resolve("");
    return Promise.resolve(false);
  }),
}));

import DiscordTab from "./DiscordTab";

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
    fireEvent.click(screen.getByRole("button", { name: "{track}" }));
    expect((field as HTMLInputElement).value).toBe("{track}");
  });
});
