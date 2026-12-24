import { afterEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Provider, createStore } from "jotai";

const FLATPAK_LOGS = "~/.var/app/io.github.lullabyX.sone/config/sone/logs";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string) => {
    if (cmd === "get_enable_logging") return Promise.resolve(true);
    if (cmd === "get_log_folder") return Promise.resolve(FLATPAK_LOGS);
    return Promise.resolve(undefined);
  }),
}));

import { invoke } from "@tauri-apps/api/core";
import { tvModeAtom } from "../../atoms/tv";
import UtilitiesTab from "./UtilitiesTab";

function renderTab(store = createStore()) {
  return render(
    <Provider store={store}>
      <UtilitiesTab />
    </Provider>,
  );
}

afterEach(() => {
  cleanup();
  vi.mocked(invoke).mockClear();
  localStorage.clear();
  sessionStorage.clear();
});

it("opens the log folder on the desktop", () => {
  renderTab();
  fireEvent.click(screen.getByRole("button", { name: /Open folder/ }));
  expect(invoke).toHaveBeenCalledWith("open_log_folder");
});

it("shows the folder this install really writes its logs to", async () => {
  renderTab();
  expect(await screen.findByText(FLATPAK_LOGS)).toBeTruthy();
  expect(screen.queryByText("~/.config/sone/logs")).toBeNull();
});

it("shows where the logs are but offers no file manager in TV mode", async () => {
  const store = createStore();
  store.set(tvModeAtom, true);
  renderTab(store);
  expect(await screen.findByText(FLATPAK_LOGS)).toBeTruthy();
  expect(screen.queryByRole("button", { name: /Open folder/ })).toBeNull();
});
