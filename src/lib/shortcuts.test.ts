import { afterEach, describe, it, expect } from "vitest";
import {
  migrateBindingsV1ToV2,
  fillMissingBindings,
  DEFAULT_BINDINGS,
  isReserved,
  ACTION_BY_ID,
  ACTION_REGISTRY,
  comboEquals,
  comboKey,
  formatCombo,
  type KeyCombo,
} from "./shortcuts";
import { loadLanguage } from "../i18n";

const combo = (
  code: string,
  opts: Partial<Omit<KeyCombo, "code">> = {},
): KeyCombo => ({
  code,
  mod: opts.mod ?? false,
  shift: opts.shift ?? false,
  alt: opts.alt ?? false,
});

// A full v1 map at v1 defaults, i.e. a user who never customised anything.
const V1_PRISTINE = {
  playPause: combo("Space"),
  nextTrack: combo("ArrowRight", { mod: true }),
  prevTrack: combo("ArrowLeft", { mod: true }),
  volumeUp: combo("ArrowUp"),
  volumeDown: combo("ArrowDown"),
  muteToggle: combo("KeyM"),
  likeToggle: combo("KeyL"),
  focusSearch: combo("KeyS", { mod: true }),
  refreshData: combo("KeyR", { mod: true, shift: true }),
  closeDrawer: combo("Escape"),
  zoomIn: combo("Equal", { mod: true }),
  zoomOut: combo("Minus", { mod: true }),
  zoomReset: combo("Digit0", { mod: true }),
  toggleExclusive: combo("KeyE", { mod: true }),
  toggleBitPerfect: combo("KeyB", { mod: true }),
  toggleShortcuts: combo("Slash", { shift: true }),
};

const migrate = (v1: unknown) => migrateBindingsV1ToV2(JSON.stringify(v1));

describe("formatCombo", () => {
  afterEach(() => loadLanguage("en"));

  const all = { mod: true, shift: true, alt: true };

  it("names keys as English keyboards do", () => {
    expect(formatCombo(null)).toBe("—");
    expect(formatCombo(combo("KeyR", all))).toBe("Ctrl + Alt + Shift + R");
    expect(
      ["Space", "Escape", "Enter", "Tab", "Backspace", "Delete", "Home", "End"]
        .concat("PageUp", "PageDown", "ArrowUp", "Slash", "Digit0", "F5")
        .map((code) => formatCombo(combo(code))),
    ).toEqual(
      [
        "Space",
        "Esc",
        "Enter",
        "Tab",
        "Backspace",
        "Del",
        "Home",
        "End",
      ].concat("PgUp", "PgDn", "↑", "/", "0", "F5"),
    );
    expect(formatCombo(combo("Numpad5"))).toBe("Num5");
  });

  it("names keys as the language's own keyboards do", async () => {
    await loadLanguage("de");
    expect(formatCombo(combo("Delete", all))).toBe(
      "Strg + Alt + Umschalt + Entf",
    );
    await loadLanguage("fr");
    expect(formatCombo(combo("Escape"))).toBe("Échap");
    expect(formatCombo(combo("KeyR", all))).toBe("Ctrl + Alt + Maj + R");
  });
});

describe("migrateBindingsV1ToV2", () => {
  it("returns null when there is no v1 map", () => {
    expect(migrateBindingsV1ToV2(null)).toBeNull();
  });

  it("returns null for unparseable v1 data instead of throwing", () => {
    expect(migrateBindingsV1ToV2("{not json")).toBeNull();
    expect(migrateBindingsV1ToV2("null")).toBeNull();
    expect(migrateBindingsV1ToV2('"a string"')).toBeNull();
  });

  it("moves uncustomised volume keys onto the new Ctrl+arrow defaults", () => {
    const v2 = migrate(V1_PRISTINE)!;
    expect(comboEquals(v2.volumeUp, combo("ArrowUp", { mod: true }))).toBe(
      true,
    );
    expect(comboEquals(v2.volumeDown, combo("ArrowDown", { mod: true }))).toBe(
      true,
    );
  });

  it("moves uncustomised search onto Ctrl+K", () => {
    const v2 = migrate(V1_PRISTINE)!;
    expect(comboEquals(v2.focusSearch, combo("KeyK", { mod: true }))).toBe(
      true,
    );
  });

  it("preserves a customised binding", () => {
    const v2 = migrate({ ...V1_PRISTINE, volumeUp: combo("F5") })!;
    expect(comboEquals(v2.volumeUp, combo("F5"))).toBe(true);
  });

  it("preserves an explicitly unbound action", () => {
    const v2 = migrate({ ...V1_PRISTINE, likeToggle: null })!;
    expect(v2.likeToggle).toBeNull();
  });

  it("adds the new shuffle and repeat actions on Alt+S / Alt+R", () => {
    const v2 = migrate(V1_PRISTINE)!;
    expect(comboEquals(v2.toggleShuffle, combo("KeyS", { alt: true }))).toBe(
      true,
    );
    expect(comboEquals(v2.toggleRepeat, combo("KeyR", { alt: true }))).toBe(
      true,
    );
  });

  it("drops closeDrawer now that the dismissal stack owns Escape", () => {
    const v2 = migrate(V1_PRISTINE)! as Record<string, unknown>;
    expect("closeDrawer" in v2).toBe(false);
  });

  it("forces a fixed action back to its default even if v1 moved it", () => {
    const v2 = migrate({ ...V1_PRISTINE, refreshData: combo("F1") })!;
    expect(
      comboEquals(v2.refreshData, combo("KeyR", { mod: true, shift: true })),
    ).toBe(true);
  });

  it("lets a customisation win a collision and unbinds the new default", () => {
    const v2 = migrate({
      ...V1_PRISTINE,
      nextTrack: combo("KeyK", { mod: true }),
    })!;
    expect(comboEquals(v2.nextTrack, combo("KeyK", { mod: true }))).toBe(true);
    expect(v2.focusSearch).toBeNull();
  });

  it("adopts the new defaults for ids absent from a partial v1 map", () => {
    const partial: Record<string, unknown> = { ...V1_PRISTINE };
    delete partial.volumeUp;
    delete partial.volumeDown;
    delete partial.focusSearch;
    delete partial.muteToggle;
    const v2 = migrate(partial)!;
    expect(comboEquals(v2.volumeUp, combo("ArrowUp", { mod: true }))).toBe(
      true,
    );
    expect(comboEquals(v2.volumeDown, combo("ArrowDown", { mod: true }))).toBe(
      true,
    );
    expect(comboEquals(v2.focusSearch, combo("KeyK", { mod: true }))).toBe(
      true,
    );
    expect(comboEquals(v2.muteToggle, combo("KeyM"))).toBe(true);
  });

  it("keeps a fixed action bound when a v1 customisation collides with it", () => {
    const v2 = migrate({
      ...V1_PRISTINE,
      zoomIn: combo("KeyR", { mod: true, shift: true }),
    })!;
    expect(
      comboEquals(v2.refreshData, combo("KeyR", { mod: true, shift: true })),
    ).toBe(true);
    expect(comboEquals(v2.zoomIn, combo("Equal", { mod: true }))).toBe(true);
  });

  it("treats a v1 binding on a stack-owned key as uncustomised", () => {
    const v2 = migrate({ ...V1_PRISTINE, zoomOut: combo("Escape") })!;
    expect(comboEquals(v2.zoomOut, combo("Minus", { mod: true }))).toBe(true);
  });

  it("treats a v1 binding on Ctrl+R as uncustomised", () => {
    const v2 = migrate({
      ...V1_PRISTINE,
      likeToggle: combo("KeyR", { mod: true }),
    })!;
    expect(comboEquals(v2.likeToggle, combo("KeyL"))).toBe(true);
  });

  it("treats corrupt v1 entries as uncustomised", () => {
    const v2 = migrate({
      ...V1_PRISTINE,
      volumeUp: 5,
      muteToggle: "x",
      likeToggle: { code: "KeyL" },
      zoomIn: [],
    })!;
    expect(comboEquals(v2.volumeUp, combo("ArrowUp", { mod: true }))).toBe(
      true,
    );
    expect(comboEquals(v2.muteToggle, combo("KeyM"))).toBe(true);
    expect(comboEquals(v2.likeToggle, combo("KeyL"))).toBe(true);
    expect(comboEquals(v2.zoomIn, combo("Equal", { mod: true }))).toBe(true);
  });

  it("never emits the same combo twice", () => {
    const colliding: Record<string, unknown> = {
      ...V1_PRISTINE,
      nextTrack: combo("KeyK", { mod: true }),
      prevTrack: combo("ArrowUp", { mod: true }),
      volumeDown: combo("KeyS", { alt: true }),
      zoomIn: combo("KeyR", { mod: true, shift: true }),
    };
    delete colliding.focusSearch;

    for (const v1 of [V1_PRISTINE, colliding]) {
      const keys = Object.values(migrate(v1)!)
        .filter((c): c is KeyCombo => c !== null)
        .map((c) => `${c.code}|${c.mod}${c.shift}${c.alt}`);
      expect(new Set(keys).size).toBe(keys.length);
    }
  });
});

// A v2 map saved before the close/quit actions existed.
const V2_BEFORE_QUIT: Record<string, unknown> = { ...DEFAULT_BINDINGS };
delete V2_BEFORE_QUIT.closeWindow;
delete V2_BEFORE_QUIT.quitApp;

const fill = (v2: unknown) => fillMissingBindings(JSON.stringify(v2));

describe("fillMissingBindings", () => {
  it("returns null when there is no stored map", () => {
    expect(fillMissingBindings(null)).toBeNull();
  });

  it("returns null for unparseable data instead of throwing", () => {
    expect(fillMissingBindings("{not json")).toBeNull();
    expect(fillMissingBindings("[]")).toBeNull();
  });

  it("returns null when every action is already stored", () => {
    expect(fill(DEFAULT_BINDINGS)).toBeNull();
  });

  it("adds close and quit on their defaults to an older map", () => {
    const v2 = fill(V2_BEFORE_QUIT)!;
    expect(comboEquals(v2.closeWindow, combo("KeyW", { mod: true }))).toBe(
      true,
    );
    expect(comboEquals(v2.quitApp, combo("KeyQ", { mod: true }))).toBe(true);
  });

  it("keeps the user's existing bindings untouched", () => {
    const v2 = fill({
      ...V2_BEFORE_QUIT,
      nextTrack: combo("F9"),
      muteToggle: null,
    })!;
    expect(comboEquals(v2.nextTrack, combo("F9"))).toBe(true);
    expect(v2.muteToggle).toBeNull();
  });

  it("keeps an explicitly unbound new action unbound", () => {
    const v2 = fill({ ...V2_BEFORE_QUIT, closeWindow: null })!;
    expect(v2.closeWindow).toBeNull();
    expect(comboEquals(v2.quitApp, combo("KeyQ", { mod: true }))).toBe(true);
  });

  it("leaves a new action unbound when the user already holds its combo", () => {
    const v2 = fill({
      ...V2_BEFORE_QUIT,
      likeToggle: combo("KeyQ", { mod: true }),
    })!;
    expect(comboEquals(v2.likeToggle, combo("KeyQ", { mod: true }))).toBe(true);
    expect(v2.quitApp).toBeNull();
  });

  it("never emits the same combo twice", () => {
    const v2 = fill({
      ...V2_BEFORE_QUIT,
      likeToggle: combo("KeyW", { mod: true }),
    })!;
    const keys = Object.values(v2)
      .filter((c): c is KeyCombo => c !== null)
      .map((c) => `${c.code}|${c.mod}${c.shift}${c.alt}`);
    expect(new Set(keys).size).toBe(keys.length);
  });
});

describe("the equalizer's shortcut", () => {
  const altE = combo("KeyE", { alt: true });

  it("is Alt+E, and no two defaults are the same", () => {
    expect(DEFAULT_BINDINGS.toggleEqualizer).toEqual(altE);
    const keys = Object.values(DEFAULT_BINDINGS).map(comboKey);
    expect(new Set(keys).size).toBe(keys.length);
  });

  it("reaches people with saved shortcuts, unless they use Alt+E already", () => {
    const { toggleEqualizer: _, ...older } = DEFAULT_BINDINGS;
    const filled = (map: object) => fillMissingBindings(JSON.stringify(map))!;
    expect(filled(older).toggleEqualizer).toEqual(altE);
    const taken = filled({ ...older, likeToggle: altE });
    expect(taken.toggleEqualizer).toBeNull();
    expect(taken.likeToggle).toEqual(altE);
    expect(migrateBindingsV1ToV2("{}")!.toggleEqualizer).toEqual(altE);
  });
});

describe("fixed actions", () => {
  it("marks refreshData fixed", () => {
    expect(ACTION_BY_ID.get("refreshData")?.fixed).toBe(true);
  });

  it("reserves a fixed action's combo and Ctrl+R", () => {
    expect(isReserved(combo("KeyR", { mod: true, shift: true }))).toBe(true);
    expect(isReserved(combo("KeyR", { mod: true }))).toBe(true);
  });

  it("does not reserve combos that are merely in use", () => {
    expect(isReserved(combo("KeyK", { mod: true }))).toBe(false);
  });

  it("reserves the keys the dismissal stack owns", () => {
    expect(isReserved(combo("Escape"))).toBe(true);
  });

  it("never ships a rebindable action whose default is reserved", () => {
    for (const action of ACTION_REGISTRY) {
      if (action.fixed) continue;
      expect(isReserved(action.default)).toBe(false);
    }
  });
});
