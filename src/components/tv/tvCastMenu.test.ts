import { describe, expect, it, vi } from "vitest";
import type { CastDevice } from "../../atoms/cast";
import { castMenu } from "./tvCastMenu";
import type { TvMenuSpec } from "./tvMenu";

const tv: CastDevice = {
  id: "tv",
  name: "Living Room TV",
  model: "Chromecast with Google TV",
  host: "192.168.1.20",
  port: 8009,
};
const speaker: CastDevice = {
  id: "speaker",
  name: "Kitchen speaker",
  model: null,
  host: "192.168.1.21",
  port: 8009,
};

const state = {
  devices: [tv, speaker],
  target: null,
  scanning: false,
  videoPlaying: false,
};

function actions() {
  return { castTo: vi.fn(), rescan: vi.fn() };
}

describe("castMenu", () => {
  it("lists this computer first, then each device, with this computer checked", () => {
    const menu = castMenu(state, actions());
    expect(menu.title).toBe("Play on · Beta");
    expect(menu.subtitle).toBe("Playing on this computer");
    expect(menu.items.map((i) => i.label)).toEqual([
      "This computer",
      "Living Room TV",
      "Kitchen speaker",
      "Scan again",
    ]);
    expect(menu.items[0].checked).toBe(true);
    expect(menu.items[0].onSelect).toBeUndefined();
    expect(menu.items[1].detail).toBe("Chromecast with Google TV");
    expect(menu.items[2].detail).toBeUndefined();
  });

  it("casts to the chosen device and returns to this computer", () => {
    const a = actions();
    castMenu(state, a).items[1].onSelect!();
    expect(a.castTo).toHaveBeenCalledWith(tv);

    const casting = castMenu({ ...state, target: tv }, a);
    expect(casting.title).toBe("Play on · Beta");
    expect(casting.subtitle).toBe("Playing on Living Room TV");
    expect(casting.items[1].checked).toBe(true);
    expect(casting.items[1].onSelect).toBeUndefined();
    casting.items[0].onSelect!();
    expect(a.castTo).toHaveBeenLastCalledWith(null);
  });

  it("keeps the current device listed when a scan misses it", () => {
    const menu = castMenu(
      { ...state, devices: [speaker], target: tv },
      actions(),
    );
    expect(menu.items.map((i) => i.label)).toContain("Living Room TV");
  });

  it("can't pick a device while a video plays", () => {
    const menu = castMenu({ ...state, videoPlaying: true }, actions());
    expect(menu.items[1].onSelect).toBeUndefined();
    expect(menu.items[1].detail).toBe("Not available while a video is playing");
  });

  it("shows the scan, then offers to scan again when nothing was found", () => {
    const scanning = castMenu(
      { ...state, devices: [], scanning: true },
      actions(),
    );
    expect(scanning.items.map((i) => i.label)).toEqual([
      "This computer",
      "Looking for devices…",
    ]);

    const a = actions();
    const empty = castMenu({ ...state, devices: [] }, a);
    expect(empty.items.map((i) => i.label)).toEqual([
      "This computer",
      "No devices found",
      "Scan again",
      "Help",
    ]);
    expect(empty.items[1].detail).toBe(
      "Devices must be on the same network. A firewall can hide them.",
    );
    empty.items[2].onSelect!();
    expect(a.rescan).toHaveBeenCalled();
    // A TV can't open a browser: the help is a QR code for a phone.
    expect(empty.items[3].onSelect).toBeUndefined();
    const help = empty.items[3].submenu!() as TvMenuSpec;
    expect(help.qr).toBe("https://github.com/lullabyX/sone#casting");
    expect(help.items.map((i) => i.label).join(" ")).toContain("5579");
  });
});
