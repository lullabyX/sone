import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...a: unknown[]) => invoke(...a),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));
vi.mock("@tauri-apps/api/app", () => ({
  getVersion: vi.fn(() => Promise.resolve("0.23.0")),
}));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));

import UpdatesSection from "./UpdatesSection";
import { ToastProvider } from "../../contexts/ToastContext";
import {
  appimageUpdateStateAtom,
  lastUpdateCheckAtom,
} from "../../atoms/updates";

let active = true;
let onLaunch = true;
let check: () => Promise<unknown> = async () => ({
  available: false,
  appimageUpdatable: true,
  current: "0.23.0",
  latest: "0.23.0",
  url: "u",
});

beforeEach(() => {
  active = true;
  onLaunch = true;
  invoke.mockReset();
  invoke.mockImplementation(async (cmd: string) => {
    if (cmd === "get_appimage_updater_active") return active;
    if (cmd === "get_update_check_on_launch") return onLaunch;
    if (cmd === "check_for_update") return check();
    return undefined;
  });
});
afterEach(cleanup);

const renderSection = (store = createStore()) =>
  render(
    <Provider store={store}>
      <ToastProvider>
        <UpdatesSection />
      </ToastProvider>
    </Provider>,
  );

describe("UpdatesSection", () => {
  it("renders nothing when the AppImage updater is not active", async () => {
    active = false;
    const { container } = renderSection();
    await act(async () => {});
    expect(container.textContent).toBe("");
  });

  it("shows the installed version and flips the launch check", async () => {
    onLaunch = false;
    renderSection();
    await screen.findByText("Installed: v0.23.0");
    const toggle = screen.getByRole("switch", {
      name: "Check for updates on launch",
    });
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    fireEvent.click(toggle);
    expect(invoke).toHaveBeenCalledWith("set_update_check_on_launch", {
      enabled: true,
    });
    expect(toggle.getAttribute("aria-checked")).toBe("true");
  });

  it("Check now checks even with the launch check off, and says when up to date", async () => {
    onLaunch = false;
    renderSection();
    fireEvent.click(await screen.findByText("Check now"));
    expect(invoke).toHaveBeenCalledWith("check_for_update");
    expect(await screen.findByText("SONE is up to date")).toBeTruthy();
  });

  it("Check now shows the Update toast when an AppImage update is available", async () => {
    check = async () => ({
      available: true,
      appimageUpdatable: true,
      current: "0.23.0",
      latest: "0.24.0",
      url: "u",
    });
    renderSection();
    fireEvent.click(await screen.findByText("Check now"));
    expect(
      await screen.findByText("Update available: SONE v0.24.0"),
    ).toBeTruthy();
    expect(screen.getByRole("button", { name: "Update" })).toBeTruthy();
  });

  it("a failed check shows a string error", async () => {
    check = async () => {
      throw { kind: "Api", message: { status: 500, body: "x" } };
    };
    renderSection();
    fireEvent.click(await screen.findByText("Check now"));
    expect(await screen.findByText("x")).toBeTruthy();
  });

  it("shows download progress", async () => {
    const store = createStore();
    store.set(appimageUpdateStateAtom, {
      phase: "downloading",
      downloaded: 25,
      total: 100,
    });
    renderSection(store);
    expect(await screen.findByText("Downloading… 25%")).toBeTruthy();
  });

  it("offers Restart now once an update is installed", async () => {
    const store = createStore();
    store.set(appimageUpdateStateAtom, {
      phase: "installed",
      version: "0.24.0",
    });
    renderSection(store);
    expect(await screen.findByText("SONE v0.24.0 is installed")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Restart now" }));
    expect(invoke).toHaveBeenCalledWith("restart_after_update");
  });

  it("shows when the launch check ran", async () => {
    const at = Date.UTC(2026, 10, 26, 12, 30);
    const store = createStore();
    store.set(lastUpdateCheckAtom, at);
    renderSection(store);
    expect(
      await screen.findByText(`Last checked: ${new Date(at).toLocaleString()}`),
    ).toBeTruthy();
    expect(screen.getByText("Installed: v0.23.0")).toBeTruthy();
  });

  it("Check now records the time of a successful check only", async () => {
    const at = Date.UTC(2026, 10, 26, 13, 0);
    const now = vi.spyOn(Date, "now").mockReturnValue(at);
    check = async () => {
      throw { kind: "Network", message: "offline" };
    };
    renderSection();
    fireEvent.click(await screen.findByText("Check now"));
    await screen.findByText("Connection failed: offline");
    expect(screen.queryByText(/Last checked/)).toBeNull();
    check = async () => ({
      available: false,
      appimageUpdatable: true,
      current: "0.23.0",
      latest: "0.23.0",
      url: "u",
    });
    fireEvent.click(screen.getByText("Check now"));
    expect(
      await screen.findByText(`Last checked: ${new Date(at).toLocaleString()}`),
    ).toBeTruthy();
    now.mockRestore();
  });
});
