import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { cleanup, renderHook, waitFor } from "@testing-library/react";
import { createStore, Provider } from "jotai";
import React from "react";
import { invoke } from "@tauri-apps/api/core";
import { useGaplessPrefetch, type PendingNext } from "./useGaplessPrefetch";
import {
  bitPerfectAtom,
  currentTrackAtom,
  exclusiveModeAtom,
  gaplessAtom,
  queueAtom,
  volumeNormalizationAtom,
} from "../atoms/playback";
import { castTargetAtom } from "../atoms/cast";
import { PROXY_SAVED_EVENT } from "../atoms/proxy";
import type { Track } from "../types";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

// Not automatic: this suite runs without vitest globals, so React Testing
// Library never registers its own cleanup. Without this every hook a test
// mounts stays mounted — and every one of them answers the window event the
// last test dispatches, counted against the same `invoke` mock.
afterEach(cleanup);

const DEAD = { id: 42, title: "dead", _qid: "q42" } as unknown as Track;
const DEVICE = {
  id: "d1",
  name: "Living Room",
  model: null,
  host: "192.168.1.20",
  port: 8009,
};
const LIVE = { id: 43, title: "live", _qid: "q43" } as unknown as Track;

function setup(
  store: ReturnType<typeof createStore>,
  predict: () => Track | null,
) {
  const pendingNextRef: { current: PendingNext | null } = { current: null };
  const wrapper = ({ children }: { children: React.ReactNode }) =>
    React.createElement(Provider, { store }, children);
  renderHook(() => useGaplessPrefetch(predict, pendingNextRef), { wrapper });
  return { pendingNextRef };
}

function attempts() {
  return vi.mocked(invoke).mock.calls.filter((c) => c[0] === "set_next_track");
}

describe("useGaplessPrefetch failure memo", () => {
  beforeEach(() => vi.mocked(invoke).mockReset());

  it("does not re-invoke set_next_track for a track that just failed", async () => {
    const store = createStore();
    store.set(gaplessAtom, true);
    store.set(currentTrackAtom, { id: 1 } as unknown as Track);
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "get_gapless_supported") return true;
      if (cmd === "set_next_track")
        throw { kind: "Api", message: { status: 429, body: "" } };
      return undefined;
    });

    setup(store, () => DEAD);
    await waitFor(() => expect(attempts()).toHaveLength(1));

    // Simulate the background paginator: one queue write per page, spaced
    // wider than the 250ms debounce so each is a distinct refresh.
    for (let i = 0; i < 5; i++) {
      store.set(queueAtom, [DEAD, ...store.get(queueAtom)]);
      await new Promise((r) => setTimeout(r, 300));
    }

    expect(attempts()).toHaveLength(1);
  });

  it("still attempts a DIFFERENT next track while one is memoized", async () => {
    const store = createStore();
    store.set(gaplessAtom, true);
    store.set(currentTrackAtom, { id: 1 } as unknown as Track);
    let next: Track = DEAD;
    vi.mocked(invoke).mockImplementation(
      async (cmd: string, args?: unknown) => {
        if (cmd === "get_gapless_supported") return true;
        if (cmd === "set_next_track") {
          if ((args as { trackId: number }).trackId === DEAD.id)
            throw { kind: "Api", message: { status: 429, body: "" } };
          return {};
        }
        return undefined;
      },
    );

    setup(store, () => next);
    await waitFor(() => expect(attempts()).toHaveLength(1));

    next = LIVE;
    store.set(queueAtom, [LIVE, ...store.get(queueAtom)]);
    await waitFor(() => expect(attempts()).toHaveLength(2));
    expect(attempts()[1][1]).toMatchObject({ trackId: LIVE.id });
  });
});

describe("useGaplessPrefetch proxy invalidation", () => {
  beforeEach(() => vi.mocked(invoke).mockReset());

  it("re-arms the slot after a proxy save, whose prediction is unchanged", async () => {
    const store = createStore();
    store.set(gaplessAtom, true);
    store.set(currentTrackAtom, { id: 1 } as unknown as Track);
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "get_gapless_supported") return true;
      if (cmd === "set_next_track") return {};
      return undefined;
    });

    setup(store, () => LIVE);
    await waitFor(() => expect(attempts()).toHaveLength(1));

    // The dedup this has to defeat: an ordinary refresh with the same
    // prediction sends nothing, which is why the backend detaching the branch
    // would otherwise cost one audible gap.
    store.set(queueAtom, [LIVE, ...store.get(queueAtom)]);
    await new Promise((r) => setTimeout(r, 300));
    expect(attempts()).toHaveLength(1);

    window.dispatchEvent(new Event(PROXY_SAVED_EVENT));
    await waitFor(() => expect(attempts()).toHaveLength(2));
    expect(attempts()[1][1]).toMatchObject({ trackId: LIVE.id });
  });
});

describe("useGaplessPrefetch in exclusive and bit-perfect", () => {
  beforeEach(() => vi.mocked(invoke).mockReset());

  it.each(["exclusiveModeAtom", "bitPerfectAtom"] as const)(
    "arms with %s on even when the concat element is missing",
    async (mode) => {
      // The hook caches the support probe per module, and the tests above
      // already cached "supported".
      vi.resetModules();
      const core = await import("@tauri-apps/api/core");
      const atoms = await import("../atoms/playback");
      const hook = await import("./useGaplessPrefetch");
      const mocked = vi.mocked(core.invoke);
      mocked.mockReset();
      mocked.mockImplementation(async (cmd: string) =>
        cmd === "get_gapless_supported" ? false : {},
      );
      const armed = () => mocked.mock.calls.map((c) => c[0]);

      const store = createStore();
      store.set(atoms.currentTrackAtom, { id: 1 } as unknown as Track);
      renderHook(() => hook.useGaplessPrefetch(() => LIVE, { current: null }), {
        wrapper: ({ children }: { children: React.ReactNode }) =>
          React.createElement(Provider, { store }, children),
      });
      await waitFor(() => expect(armed()).toContain("clear_next_track"));
      expect(armed()).not.toContain("set_next_track");

      store.set(atoms[mode], true);
      await waitFor(() => expect(armed()).toContain("set_next_track"));
    },
  );

  it("casting: needs the concat element, whatever the mode", async () => {
    vi.resetModules();
    const core = await import("@tauri-apps/api/core");
    const atoms = await import("../atoms/playback");
    const cast = await import("../atoms/cast");
    const hook = await import("./useGaplessPrefetch");
    const mocked = vi.mocked(core.invoke);
    mocked.mockReset();
    mocked.mockImplementation(async (cmd: string) =>
      cmd === "get_gapless_supported" ? false : {},
    );
    const armed = () => mocked.mock.calls.map((c) => c[0]);

    const store = createStore();
    store.set(atoms.currentTrackAtom, { id: 1 } as unknown as Track);
    store.set(atoms.exclusiveModeAtom, true);
    store.set(cast.castTargetAtom, DEVICE);
    renderHook(() => hook.useGaplessPrefetch(() => LIVE, { current: null }), {
      wrapper: ({ children }: { children: React.ReactNode }) =>
        React.createElement(Provider, { store }, children),
    });
    await waitFor(() => expect(armed()).toContain("clear_next_track"));
    expect(armed()).not.toContain("set_next_track");

    store.set(cast.castTargetAtom, null);
    await waitFor(() => expect(armed()).toContain("set_next_track"));
  });

  it("re-arms the same track when the output moves to or from a device", async () => {
    const store = createStore();
    store.set(currentTrackAtom, { id: 1 } as unknown as Track);
    vi.mocked(invoke).mockImplementation(async (cmd: string) =>
      cmd === "get_gapless_supported" ? true : {},
    );
    setup(store, () => LIVE);
    await waitFor(() => expect(attempts()).toHaveLength(1));
    store.set(castTargetAtom, DEVICE);
    await waitFor(() => expect(attempts()).toHaveLength(2));
    store.set(castTargetAtom, null);
    await waitFor(() => expect(attempts()).toHaveLength(3));
  });

  it("casting: sends nothing for a normalization change", async () => {
    const store = createStore();
    store.set(currentTrackAtom, { id: 1 } as unknown as Track);
    store.set(exclusiveModeAtom, true);
    store.set(castTargetAtom, DEVICE);
    vi.mocked(invoke).mockImplementation(async (cmd: string) =>
      cmd === "get_gapless_supported" ? true : {},
    );
    const pending = setup(store, () => LIVE).pendingNextRef;
    await waitFor(() => expect(pending.current).not.toBeNull());
    store.set(volumeNormalizationAtom, true);
    await new Promise((r) => setTimeout(r, 300));
    expect(attempts()).toHaveLength(1);
  });

  it("re-arms the same track after every mode or normalization change", async () => {
    const store = createStore();
    store.set(currentTrackAtom, { id: 1 } as unknown as Track);
    store.set(exclusiveModeAtom, true);
    vi.mocked(invoke).mockImplementation(async (cmd: string) =>
      cmd === "get_gapless_supported" ? true : {},
    );
    setup(store, () => LIVE);
    await waitFor(() => expect(attempts()).toHaveLength(1));

    const changes = [
      () => store.set(exclusiveModeAtom, false),
      () => store.set(exclusiveModeAtom, true),
      () => store.set(bitPerfectAtom, true),
      () => store.set(bitPerfectAtom, false),
      () => store.set(volumeNormalizationAtom, true),
    ];
    for (const [i, change] of changes.entries()) {
      change();
      await waitFor(() => expect(attempts()).toHaveLength(i + 2));
      expect(attempts()[i + 1][1]).toMatchObject({ trackId: LIVE.id });
    }
  });

  it("sends nothing for a normalization change in normal mode", async () => {
    const store = createStore();
    store.set(currentTrackAtom, { id: 1 } as unknown as Track);
    vi.mocked(invoke).mockImplementation(async (cmd: string) =>
      cmd === "get_gapless_supported" ? true : {},
    );
    const pending = setup(store, () => LIVE).pendingNextRef;
    await waitFor(() => expect(pending.current).not.toBeNull());
    const before = vi.mocked(invoke).mock.calls.length;

    store.set(volumeNormalizationAtom, true);
    await new Promise((r) => setTimeout(r, 300));
    expect(vi.mocked(invoke).mock.calls).toHaveLength(before);
    expect(pending.current?.trackId).toBe(LIVE.id);
  });
});

describe("useGaplessPrefetch leaves no stale track armed", () => {
  beforeEach(() => vi.mocked(invoke).mockReset());

  const commands = () =>
    vi
      .mocked(invoke)
      .mock.calls.map((c) => c[0])
      .filter((c) => c !== "get_gapless_supported");

  it("clears the slot when replacing the armed track fails", async () => {
    const store = createStore();
    store.set(currentTrackAtom, { id: 1 } as unknown as Track);
    let next: Track = LIVE;
    vi.mocked(invoke).mockImplementation(
      async (cmd: string, args?: unknown) => {
        if (cmd === "get_gapless_supported") return true;
        if (
          cmd === "set_next_track" &&
          (args as { trackId: number }).trackId === DEAD.id
        )
          throw { kind: "Api", message: { status: 429, body: "" } };
        return {};
      },
    );
    const pending = setup(store, () => next).pendingNextRef;
    await waitFor(() => expect(pending.current).not.toBeNull());

    next = DEAD;
    store.set(queueAtom, [DEAD]);
    await waitFor(() =>
      expect(commands()).toEqual([
        "set_next_track",
        "set_next_track",
        "clear_next_track",
      ]),
    );
    expect(pending.current).toBeNull();
  });

  it.each([
    ["there is no next track any more", "resolves"],
    ["there is no next track any more", "fails"],
    ["gapless was switched off", "resolves"],
  ])("clears again when %s before the arm %s", async (reason, outcome) => {
    const store = createStore();
    store.set(currentTrackAtom, { id: 1 } as unknown as Track);
    let settle!: () => void;
    const arming = new Promise<object>((resolve, reject) => {
      settle = () => (outcome === "fails" ? reject("late") : resolve({}));
    });
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "get_gapless_supported") return true;
      if (cmd === "set_next_track") return arming;
      return undefined;
    });
    let next: Track | null = LIVE;
    const pending = setup(store, () => next).pendingNextRef;
    await waitFor(() => expect(commands()).toEqual(["set_next_track"]));

    if (reason === "gapless was switched off") {
      store.set(gaplessAtom, false);
    } else {
      next = null;
      store.set(queueAtom, [LIVE]);
    }
    await waitFor(() =>
      expect(commands()).toEqual(["set_next_track", "clear_next_track"]),
    );

    // The backend arms when the call returns, after that first clear.
    settle();
    await waitFor(() =>
      expect(commands()).toEqual([
        "set_next_track",
        "clear_next_track",
        "clear_next_track",
      ]),
    );
    expect(pending.current).toBeNull();
  });

  // "set 43" / "clear", in the order the backend got them.
  const sent = () =>
    vi
      .mocked(invoke)
      .mock.calls.filter((c) => c[0] !== "get_gapless_supported")
      .map((c) =>
        c[0] === "set_next_track"
          ? `set ${(c[1] as { trackId: number }).trackId}`
          : "clear",
      );
  const debounce = () => new Promise((r) => setTimeout(r, 300));

  it("arms the wanted track again when a replaced one lands late", async () => {
    const store = createStore();
    store.set(currentTrackAtom, { id: 1 } as unknown as Track);
    let land!: () => void;
    const late = new Promise<object>((resolve) => {
      land = () => resolve({});
    });
    vi.mocked(invoke).mockImplementation(
      async (cmd: string, args?: unknown) => {
        if (cmd === "get_gapless_supported") return true;
        if (
          cmd === "set_next_track" &&
          (args as { trackId: number }).trackId === DEAD.id
        )
          return late;
        return {};
      },
    );
    let next: Track = LIVE;
    const pending = setup(store, () => next).pendingNextRef;
    await waitFor(() => expect(pending.current?.trackId).toBe(LIVE.id));

    next = DEAD;
    store.set(queueAtom, [DEAD, LIVE]);
    await waitFor(() => expect(sent()).toEqual(["set 43", "set 42"]));
    next = LIVE;
    store.set(queueAtom, [LIVE]);
    await debounce();
    expect(sent()).toEqual(["set 43", "set 42"]);

    land();
    await waitFor(() => expect(sent()).toEqual(["set 43", "set 42", "set 43"]));
    await waitFor(() => expect(pending.current?.trackId).toBe(LIVE.id));
  });

  it("clears once when the wanted track is one that just failed", async () => {
    const store = createStore();
    store.set(currentTrackAtom, { id: 1 } as unknown as Track);
    let land!: () => void;
    const late = new Promise<object>((resolve) => {
      land = () => resolve({});
    });
    vi.mocked(invoke).mockImplementation(
      async (cmd: string, args?: unknown) => {
        if (cmd === "get_gapless_supported") return true;
        if (cmd !== "set_next_track") return undefined;
        if ((args as { trackId: number }).trackId === DEAD.id)
          throw { kind: "Api", message: { status: 429, body: "" } };
        return late;
      },
    );
    let next: Track = DEAD;
    const pending = setup(store, () => next).pendingNextRef;
    await waitFor(() => expect(sent()).toEqual(["set 42", "clear"]));
    next = LIVE;
    store.set(queueAtom, [LIVE, DEAD]);
    await waitFor(() => expect(sent()).toEqual(["set 42", "clear", "set 43"]));

    next = DEAD;
    store.set(queueAtom, [DEAD, LIVE]);
    await debounce();
    land();
    for (let i = 0; i < 3; i++) {
      await debounce();
      expect(sent()).toEqual(["set 42", "clear", "set 43", "clear"]);
      store.set(queueAtom, [DEAD, LIVE]);
    }
    expect(pending.current).toBeNull();
  });

  it.each(["a normalization change", "a new queue id"])(
    "keeps the armed track when arming it again fails after %s",
    async (reason) => {
      const store = createStore();
      store.set(currentTrackAtom, { id: 1 } as unknown as Track);
      store.set(exclusiveModeAtom, true);
      let fail = false;
      vi.mocked(invoke).mockImplementation(async (cmd: string) => {
        if (cmd === "get_gapless_supported") return true;
        if (cmd === "set_next_track" && fail) throw "offline";
        return {};
      });
      let next: Track = LIVE;
      const pending = setup(store, () => next).pendingNextRef;
      await waitFor(() => expect(pending.current).not.toBeNull());

      fail = true;
      if (reason === "a new queue id") {
        next = { ...LIVE, _qid: "q43b" } as unknown as Track;
        store.set(queueAtom, [next]);
      } else {
        store.set(volumeNormalizationAtom, true);
      }
      await waitFor(() => expect(sent()).toEqual(["set 43", "set 43"]));
      // Remembered as failed: neither retried nor cleared for now.
      store.set(queueAtom, [next, DEAD]);
      await debounce();
      expect(sent()).toEqual(["set 43", "set 43"]);
      expect(pending.current?.trackId).toBe(LIVE.id);

      fail = false;
      const now = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 11_000);
      try {
        store.set(queueAtom, [next]);
        await debounce();
      } finally {
        now.mockRestore();
      }
      expect(sent()).toEqual(["set 43", "set 43", "set 43"]);
      expect(pending.current?.qid).toBe(
        (next as unknown as { _qid: string })._qid,
      );
    },
  );

  it("keeps the track two quick setting changes re-armed when the second arm fails", async () => {
    const store = createStore();
    store.set(currentTrackAtom, { id: 1 } as unknown as Track);
    store.set(exclusiveModeAtom, true);
    let calls = 0;
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "get_gapless_supported") return true;
      if (cmd === "set_next_track" && ++calls === 3) throw "offline";
      return {};
    });
    const pending = setup(store, () => LIVE).pendingNextRef;
    await waitFor(() => expect(pending.current).not.toBeNull());

    store.set(volumeNormalizationAtom, true);
    store.set(volumeNormalizationAtom, false);
    await waitFor(() => expect(attempts()).toHaveLength(3));
    await debounce();
    expect(sent()).toEqual(["set 43", "set 43", "set 43"]);
    expect(pending.current?.trackId).toBe(LIVE.id);
  });
});
