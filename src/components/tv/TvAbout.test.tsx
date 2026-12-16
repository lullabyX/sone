import { describe, expect, it, vi } from "vitest";
import { act, fireEvent, screen } from "@testing-library/react";
import { createStore } from "jotai";
import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
}));
vi.mock("@tauri-apps/api/app", () => ({
  getVersion: vi.fn(() => Promise.resolve("1.2.3")),
}));

import { renderTv, setupTvTest } from "./tvTestUtils";
import { TvAboutSection } from "./TvAbout";
import { appimageUpdateStateAtom, updateInfoAtom } from "../../atoms/updates";

setupTvTest();

describe("TvAboutSection", () => {
  it("shows the version", async () => {
    renderTv(<TvAboutSection />);
    expect(await screen.findByText("1.2.3")).toBeTruthy();
    expect(screen.queryByText(/update available/i)).toBeNull();
  });

  it("shows an available update with a QR for the release page", async () => {
    const store = createStore();
    store.set(updateInfoAtom, {
      available: true,
      current: "1.2.3",
      latest: "1.3.0",
      url: "https://github.com/x/releases/tag/v1.3.0",
      appimageUpdatable: false,
    });
    renderTv(<TvAboutSection />, { store });
    expect(await screen.findByText(/update available.*1\.3\.0/i)).toBeTruthy();
    expect(screen.getByRole("img", { name: /release page/i })).toBeTruthy();
  });

  it("an AppImage update installs from the row and then restarts", async () => {
    vi.mocked(invoke).mockImplementation(async (cmd: string) =>
      cmd === "install_appimage_update" ? "1.3.0" : undefined,
    );
    const store = createStore();
    store.set(updateInfoAtom, {
      available: true,
      current: "1.2.3",
      latest: "1.3.0",
      url: "https://github.com/x/releases/tag/v1.3.0",
      appimageUpdatable: true,
    });
    renderTv(<TvAboutSection />, { store });
    const row = await screen.findByRole("button", {
      name: /update available.*1\.3\.0/i,
    });
    expect(screen.queryByRole("img", { name: /release page/i })).toBeNull();
    expect(row.textContent).toContain("Update");
    await act(async () => fireEvent.click(row));
    expect(invoke).toHaveBeenCalledWith("install_appimage_update");
    expect(store.get(appimageUpdateStateAtom)).toEqual({
      phase: "installed",
      version: "1.3.0",
    });
    fireEvent.click(
      screen.getByRole("button", { name: /sone v1\.3\.0 is installed/i }),
    );
    expect(invoke).toHaveBeenCalledWith("restart_after_update");
  });

  it("shows AppImage download progress", async () => {
    const store = createStore();
    store.set(updateInfoAtom, {
      available: true,
      current: "1.2.3",
      latest: "1.3.0",
      url: "u",
      appimageUpdatable: true,
    });
    store.set(appimageUpdateStateAtom, {
      phase: "downloading",
      downloaded: 1,
      total: 2,
    });
    renderTv(<TvAboutSection />, { store });
    expect(await screen.findByText("Downloading… 50%")).toBeTruthy();
  });

  it("every About line can take focus, so the remote scrolls it into view", async () => {
    const store = createStore();
    store.set(updateInfoAtom, {
      available: true,
      current: "1.2.3",
      latest: "1.3.0",
      url: "https://github.com/x/releases/tag/v1.3.0",
      appimageUpdatable: false,
    });
    renderTv(<TvAboutSection />, { store });
    await screen.findByText("1.2.3");
    const version = screen.getByRole("button", { name: /sone.*1\.2\.3/i });
    const update = screen.getByRole("button", { name: /update available/i });
    const qr = screen.getByRole("group", { name: /release page qr code/i });
    for (const el of [version, update, qr]) {
      expect(el.hasAttribute("data-tv-focusable")).toBe(true);
    }
    expect(qr.tabIndex).toBe(0);
  });

  it("opens About SONE with QR links to the project and to report a problem", async () => {
    const { nav } = renderTv(<TvAboutSection />);
    await screen.findByText("1.2.3");
    fireEvent.click(screen.getByRole("button", { name: /sone.*1\.2\.3/i }));
    const spec = vi.mocked(nav.openMenu).mock.lastCall![0];
    expect(spec).toMatchObject({
      title: "About SONE",
      subtitle: "Version 1.2.3",
    });
    expect(spec.items.map((i) => i.label)).toEqual([
      "Project page",
      "Report a problem",
    ]);
    const [project, report] = await Promise.all(
      spec.items.map((i) => i.submenu!()),
    );
    expect(project.qr).toBe("https://github.com/lullabyX/sone");
    expect(report.qr).toBe(
      "https://github.com/lullabyX/sone/issues/new/choose",
    );
  });

  it("a version that cannot be read leaves the row empty", async () => {
    vi.mocked(getVersion).mockRejectedValueOnce(new Error("x"));
    renderTv(<TvAboutSection />);
    await act(async () => {});
    expect(screen.getByText("SONE")).toBeTruthy();
    expect(screen.queryByText("1.2.3")).toBeNull();
  });
});
