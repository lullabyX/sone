import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";

const FLATPAK_LOGS = "~/.var/app/io.github.lullabyX.sone/config/sone/logs";
const SYSTEM_INFO = "SONE 0.24.0 (Flatpak)\nOS: Fedora Linux 45";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn((cmd: string) => {
    if (cmd === "get_enable_logging") return Promise.resolve(true);
    if (cmd === "get_log_folder") return Promise.resolve(FLATPAK_LOGS);
    if (cmd === "get_system_info") return Promise.resolve(SYSTEM_INFO);
    return Promise.resolve(undefined);
  }),
}));

import { invoke } from "@tauri-apps/api/core";
import { tvModeAtom } from "../../atoms/tv";
import { ToastProvider } from "../../contexts/ToastContext";
import UtilitiesTab from "./UtilitiesTab";

const writeText = vi.fn();

function renderTab(store = createStore()) {
  return render(
    <Provider store={store}>
      <ToastProvider>
        <UtilitiesTab />
      </ToastProvider>
    </Provider>,
  );
}

beforeEach(() => {
  writeText.mockReset().mockResolvedValue(undefined);
  Object.defineProperty(navigator, "clipboard", {
    value: { writeText },
    configurable: true,
  });
});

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

it("copies the system info and says so", async () => {
  renderTab();
  await screen.findByText(FLATPAK_LOGS);
  fireEvent.click(screen.getByRole("button", { name: "Copy" }));
  await waitFor(() => expect(writeText).toHaveBeenCalledWith(SYSTEM_INFO));
  expect(await screen.findByRole("button", { name: "Copied" })).toBeTruthy();
});

it("says so when the clipboard refuses the copy", async () => {
  writeText.mockRejectedValue(new Error("denied"));
  vi.spyOn(console, "error").mockImplementation(() => {});
  renderTab();
  await screen.findByText(FLATPAK_LOGS);
  fireEvent.click(screen.getByRole("button", { name: "Copy" }));
  expect(
    await screen.findByText("Couldn't copy to the clipboard"),
  ).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Copied" })).toBeNull();
});

it("offers no clipboard copy in TV mode", async () => {
  const store = createStore();
  store.set(tvModeAtom, true);
  renderTab(store);
  await screen.findByText(FLATPAK_LOGS);
  expect(screen.queryByRole("button", { name: "Copy" })).toBeNull();
});
