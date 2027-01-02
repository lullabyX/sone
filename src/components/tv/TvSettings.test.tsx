import { beforeEach, expect, it, vi } from "vitest";
import { act, fireEvent, screen, within } from "@testing-library/react";
import { createStore } from "jotai";
import { invoke } from "@tauri-apps/api/core";

const auth = vi.hoisted(() => ({ userName: "Ann", logout: vi.fn() })); // one object: useAuth keeps stable identities
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/app", () => ({
  getVersion: vi.fn(() => Promise.resolve("1.2.3")),
}));
vi.mock("../../hooks/useAuth", () => ({ useAuth: () => auth }));

import {
  mkTrack,
  mockInvoke,
  renderTv,
  setupTvTest,
  stubLayout,
  deferred,
  withQueue,
} from "./tvTestUtils";
import TvSettings from "./TvSettings";
import type { TvNav } from "./TvNavContext";
import { videoCoversAtom } from "../../atoms/ui";
import {
  tvOverscanAtom,
  tvTextSizeAtom,
  tvVolumeOnTvAtom,
} from "../../atoms/tv";
import {
  bitPerfectAtom,
  exclusiveDeviceAtom,
  exclusiveModeAtom,
  gaplessAtom,
  releaseOnPauseAtom,
  volumeAtom,
} from "../../atoms/playback";
import { updateInfoAtom } from "../../atoms/updates";
import i18n from "../../i18n";
import { LANGUAGES } from "../../i18n/languages";
import { moveFocus } from "../../lib/spatialNav";

setupTvTest();
let devices: { id: string; name: string }[] = [];
beforeEach(() => {
  devices = [];
  mockInvoke({
    get_gapless_supported: () => false,
    list_audio_devices: () => devices,
    set_exclusive_device: () => undefined,
  });
});
const labels = (nav: TvNav) =>
  vi.mocked(nav.openMenu).mock.calls[0][0].items.map((i) => i.label);

it("asks before logging out, with Cancel first", () => {
  const { nav } = renderTv(<TvSettings />);
  fireEvent.click(screen.getByRole("button", { name: /Signed in as Ann/ }));
  expect(labels(nav)).toEqual(["Cancel", "Log out"]);
});

it("asks before turning explicit content off while something plays, with Cancel first", () => {
  const store = withQueue([mkTrack(1), mkTrack(2)], mkTrack(1));
  const { nav } = renderTv(<TvSettings />, { store });
  fireEvent.click(
    screen.getByRole("button", { name: /Allow explicit content/ }),
  );
  expect(labels(nav)).toEqual(["Cancel", "Yes, turn off"]);
});

it("groups the content filters under Content", () => {
  renderTv(<TvSettings />);
  const content = screen
    .getByRole("heading", { name: "Content" })
    .closest("section")!;
  expect(
    within(content).getByRole("button", { name: /Allow explicit content/ }),
  ).toBeTruthy();
  expect(
    within(content).getByRole("button", { name: /Allow AI content/ }),
  ).toBeTruthy();
});

it("Down from Log out moves focus into About and on to the release QR", async () => {
  const restore = stubLayout();
  try {
    const store = createStore();
    store.set(updateInfoAtom, {
      available: true,
      current: "1.2.3",
      latest: "1.3.0",
      url: "https://github.com/x/releases/tag/v1.3.0",
      appimageUpdatable: false,
    });
    const { container } = renderTv(<TvSettings />, { store });
    await screen.findByText("1.2.3");
    container
      .querySelectorAll<HTMLElement>("[data-tv-focusable]")
      .forEach((el, i) => el.setAttribute("data-box", `0,${i * 20},100,10`));

    act(() => screen.getByRole("button", { name: /signed in/i }).focus());
    act(() => {
      moveFocus(container, "down");
    });
    expect(document.activeElement?.textContent).toMatch(/^SONE/);
    act(() => {
      moveFocus(container, "down");
    });
    expect(document.activeElement?.textContent).toMatch(/update available/i);
    act(() => {
      moveFocus(container, "down");
    });
    expect(document.activeElement?.getAttribute("aria-label")).toBe(
      "Release page QR code",
    );
  } finally {
    restore();
  }
});

it("toggles animated covers", () => {
  const { store } = renderTv(<TvSettings />);
  fireEvent.click(
    screen.getByRole("button", { name: /Animated album covers/ }),
  );
  expect(store.get(videoCoversAtom)).toBe(false);
});

it("switches the text size between Normal and Large", () => {
  const { store } = renderTv(<TvSettings />);
  const row = screen.getByRole("button", { name: /Text size/ });
  expect(row.textContent).toContain("Normal");
  fireEvent.click(row);
  expect(store.get(tvTextSizeAtom)).toBe("large");
  expect(row.textContent).toContain("Large");
  fireEvent.click(row);
  expect(store.get(tvTextSizeAtom)).toBe("normal");
});

it("calibrates the screen margin with the arrows, OK keeps it", () => {
  const { store } = renderTv(<TvSettings />);
  const row = screen.getByRole("button", { name: /Screen margin/ });
  expect(row.textContent).toContain("Off");
  fireEvent.click(row);
  const frame = screen.getByLabelText(/^Screen margin:/);
  expect(document.activeElement).toBe(frame);
  for (const key of ["ArrowLeft", "ArrowLeft", "ArrowDown"]) {
    fireEvent.keyDown(frame, { key });
  }
  // Live while calibrating: the interface already uses it.
  expect(store.get(tvOverscanAtom)).toEqual({ x: 1, y: 0.5 });
  fireEvent.keyDown(frame, { key: "Enter" });
  expect(screen.queryByLabelText(/^Screen margin:/)).toBeNull();
  expect(store.get(tvOverscanAtom)).toEqual({ x: 1, y: 0.5 });
  expect(row.textContent).toContain("1 % × 0.5 %");
});

it("Back leaves calibration with the old margin, which stays within 0–10 %", () => {
  const store = createStore();
  store.set(tvOverscanAtom, { x: 9.5, y: 0 });
  renderTv(<TvSettings />, { store });
  fireEvent.click(screen.getByRole("button", { name: /Screen margin/ }));
  const frame = screen.getByLabelText(/^Screen margin:/);
  for (const key of ["ArrowLeft", "ArrowLeft", "ArrowLeft", "ArrowUp"]) {
    fireEvent.keyDown(frame, { key });
  }
  expect(store.get(tvOverscanAtom)).toEqual({ x: 10, y: 0 });
  fireEvent.keyDown(frame, { key: "BrowserBack" });
  expect(screen.queryByLabelText(/^Screen margin:/)).toBeNull();
  expect(store.get(tvOverscanAtom)).toEqual({ x: 9.5, y: 0 });
});

it("hands the volume to the TV: SONE goes to 100 % and says so", async () => {
  mockInvoke({
    get_gapless_supported: () => false,
    set_volume: () => undefined,
  });
  const store = createStore();
  store.set(volumeAtom, 0.3);
  renderTv(<TvSettings />, { store });
  const row = screen.getByRole("button", { name: /^Volume/ });
  expect(row.textContent).toContain("SONE");
  fireEvent.click(row);
  expect(store.get(tvVolumeOnTvAtom)).toBe(true);
  expect(
    await screen.findByText(
      "Volume is now set on your TV; SONE plays at 100 %",
    ),
  ).toBeTruthy();
  expect(store.get(volumeAtom)).toBe(1);
  expect(row.textContent).toContain("TV");
  fireEvent.click(row);
  expect(store.get(tvVolumeOnTvAtom)).toBe(false);
});

it("says when no device is found and looks again", async () => {
  const store = createStore();
  store.set(exclusiveModeAtom, true);
  renderTv(<TvSettings />, { store });
  const row = await screen.findByRole("button", {
    name: /No output devices found/,
  });
  devices = [{ id: "hw:1", name: "DAC" }];
  fireEvent.click(row);
  expect(await screen.findByText("DAC")).toBeTruthy();
});

it("tells the backend only about a different output device", async () => {
  devices = [
    { id: "hw:1", name: "DAC" },
    { id: "hw:2", name: "Speakers" },
  ];
  const store = createStore();
  store.set(exclusiveModeAtom, true);
  store.set(exclusiveDeviceAtom, "hw:1");
  renderTv(<TvSettings />, { store });
  const sent = () =>
    vi
      .mocked(invoke)
      .mock.calls.filter((c) => c[0] === "set_exclusive_device")
      .map((c) => c[1]);

  fireEvent.click(await screen.findByRole("button", { name: /^DAC/ }));
  expect(sent()).toEqual([]);
  fireEvent.click(screen.getByRole("button", { name: /^Speakers/ }));
  expect(sent()).toEqual([{ device: "hw:2" }]);
  expect(store.get(exclusiveDeviceAtom)).toBe("hw:2");
});

it("a failed listing shows the same row", async () => {
  mockInvoke({ get_gapless_supported: () => false });
  const store = createStore();
  store.set(exclusiveModeAtom, true);
  renderTv(<TvSettings />, { store });
  expect(await screen.findByText("No output devices found")).toBeTruthy();
});

// The look-again can land before the screen's first frame, when its own
// first-focus check runs: frames are held until then.
it("moves focus to the first device the look-again finds", async () => {
  const restore = stubLayout();
  vi.useFakeTimers({
    toFake: ["requestAnimationFrame", "cancelAnimationFrame"],
  });
  try {
    const store = createStore();
    store.set(exclusiveModeAtom, true);
    renderTv(<TvSettings />, { store });
    const row = await screen.findByRole("button", {
      name: /No output devices found/,
    });
    act(() => row.focus());
    devices = [{ id: "hw:1", name: "DAC" }];
    fireEvent.click(row);
    const dac = await screen.findByRole("button", { name: /^DAC/ });
    act(() => vi.advanceTimersByTime(50));
    expect(document.activeElement).toBe(dac);
  } finally {
    restore();
  }
});

it("lists an output that appeared after SONE started", async () => {
  mockInvoke({
    get_gapless_supported: () => false,
    list_audio_devices: (args?: { refresh?: boolean }) =>
      args?.refresh
        ? [
            { id: "hw:1", name: "DAC" },
            { id: "hw:3", name: "Onboard" },
          ]
        : [{ id: "hw:1", name: "DAC" }],
    set_exclusive_device: () => undefined,
  });
  const store = createStore();
  store.set(exclusiveModeAtom, true);
  renderTv(<TvSettings />, { store });
  expect(await screen.findByRole("button", { name: /^Onboard/ })).toBeTruthy();
});

it("keeps the listed devices when the fresh look fails", async () => {
  mockInvoke({
    get_gapless_supported: () => false,
    list_audio_devices: (args?: { refresh?: boolean }) => {
      if (args?.refresh) throw new Error("no monitor");
      return [{ id: "hw:1", name: "DAC" }];
    },
    set_exclusive_device: () => undefined,
  });
  const store = createStore();
  store.set(exclusiveModeAtom, true);
  renderTv(<TvSettings />, { store });
  await screen.findByRole("button", { name: /^DAC/ });
  await act(async () => {});
  expect(screen.getByRole("button", { name: /^DAC/ })).toBeTruthy();
  expect(screen.queryByText("No output devices found")).toBeNull();
});

it("the look-again asks for a fresh list", async () => {
  const store = createStore();
  store.set(exclusiveModeAtom, true);
  renderTv(<TvSettings />, { store });
  const row = await screen.findByRole("button", {
    name: /No output devices found/,
  });
  await act(async () => {});
  vi.mocked(invoke).mockClear();
  fireEvent.click(row);
  await act(async () => {});
  expect(
    vi.mocked(invoke).mock.calls.filter((c) => c[0] === "list_audio_devices"),
  ).toEqual([["list_audio_devices", { refresh: true }]]);
});

it("shows no device rows while the list loads", async () => {
  const list = deferred<{ id: string; name: string }[]>();
  mockInvoke({
    get_gapless_supported: () => false,
    list_audio_devices: () => list.promise,
  });
  const store = createStore();
  store.set(exclusiveModeAtom, true);
  renderTv(<TvSettings />, { store });
  await act(async () => {});
  expect(screen.queryByText("No output devices found")).toBeNull();
  expect(screen.queryByText("Output device")).toBeNull();
  await act(async () => list.resolve([]));
  expect(screen.getByText("No output devices found")).toBeTruthy();
});

it("shows no empty-device row while exclusive output is off", async () => {
  renderTv(<TvSettings />);
  await act(async () => {});
  expect(screen.queryByText("No output devices found")).toBeNull();
});

it("toggles the same release-on-pause preference as the desktop", () => {
  const store = createStore();
  renderTv(<TvSettings />, { store });
  const row = screen.getByRole("button", {
    name: /Release audio device when paused/,
  });
  fireEvent.click(row);
  expect(store.get(releaseOnPauseAtom)).toBe(true);
  fireEvent.click(row);
  expect(store.get(releaseOnPauseAtom)).toBe(false);
});

it("explains a GStreamer without gapless support without naming a version", () => {
  renderTv(<TvSettings />);
  expect(
    screen.getByRole("button", { name: /Gapless playback/ }).textContent,
  ).toContain("Not available with this GStreamer installation");
});

it.each([
  ["exclusive", exclusiveModeAtom],
  ["bit-perfect", bitPerfectAtom],
])(
  "gapless can be switched in %s mode without that support",
  async (_, mode) => {
    mockInvoke({
      get_gapless_supported: () => false,
      list_audio_devices: () => [],
      set_gapless: () => undefined,
    });
    const store = createStore();
    store.set(mode, true);
    renderTv(<TvSettings />, { store });
    await act(async () => {});
    const row = screen.getByRole("button", { name: /Gapless playback/ });
    expect(row.textContent).toContain(
      "Seamless transitions between continuous tracks",
    );
    const on = () =>
      within(row).getByRole("switch").getAttribute("aria-checked");
    expect(on()).toBe("true");
    fireEvent.click(row);
    expect(store.get(gaplessAtom)).toBe(false);
    expect(on()).toBe("false");
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("set_gapless", {
      enabled: false,
    });
  },
);

it.each([
  [false, "Bit-perfect on — takes effect next track"],
  [true, "Bit-perfect off — takes effect next track"],
])("says only when bit-perfect takes effect (on: %s)", async (on, toast) => {
  mockInvoke({
    get_gapless_supported: () => false,
    list_audio_devices: () => [],
    set_volume: () => undefined,
    set_volume_normalization: () => undefined,
    set_bit_perfect: () => undefined,
  });
  const store = createStore();
  store.set(exclusiveModeAtom, true);
  store.set(bitPerfectAtom, on);
  renderTv(<TvSettings />, { store });
  fireEvent.click(screen.getByRole("button", { name: /^Bit-perfect/ }));
  expect(await screen.findByText(toast)).toBeTruthy();
});

it("picks the language in the side panel, from one row", async () => {
  const { nav } = renderTv(<TvSettings />);
  expect(screen.queryByText("Deutsch")).toBeNull();
  const row = screen.getByRole("button", { name: /App language/ });
  expect(row.textContent).toContain("System default");

  fireEvent.click(row);
  const menu = vi.mocked(nav.openMenu).mock.lastCall![0];
  expect(menu.items.map((i) => i.label)).toEqual([
    "System default",
    ...LANGUAGES.map((l) => l.name),
  ]);
  const checked = menu.items.filter((i) => i.checked).map((i) => i.label);
  expect(checked).toEqual(["System default"]);

  try {
    await act(async () => {
      await menu.items.find((i) => i.label === "Deutsch")!.onSelect!();
    });
    expect(row.isConnected).toBe(true);
    expect(row.textContent).toBe("Sprache der AppDeutsch");
  } finally {
    await act(() => i18n.changeLanguage("en"));
  }
});
