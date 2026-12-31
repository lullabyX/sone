import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { PropsWithChildren } from "react";

const { handlers, unlisten, invokeMock } = vi.hoisted(() => ({
  handlers: {} as Record<string, (e: { payload: unknown }) => void>,
  unlisten: vi.fn(),
  invokeMock: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn((name: string, handler: (typeof handlers)[string]) => {
    handlers[name] = handler;
    return Promise.resolve(unlisten);
  }),
}));

import { isAuthenticatedAtom } from "../atoms/auth";
import {
  localLibraryAtom,
  localLoadFailedAtom,
  localScanProgressAtom,
  localScanningAtom,
} from "../atoms/local";
import { queueAtom } from "../atoms/playback";
import { localSong } from "../lib/localLibrary.fixture";
import { deferred } from "../components/tv/tvTestUtils";
import type { LocalLibrary } from "../types";
import { useLocalLibrary } from "./useLocalLibrary";

const library = (over: Partial<LocalLibrary> = {}): LocalLibrary => ({
  folders: [],
  songs: [],
  albums: [],
  lastScan: null,
  scanning: false,
  ...over,
});

/** The loads waiting for an answer, oldest first. */
let loads: ReturnType<typeof deferred<LocalLibrary>>[];

beforeEach(() => {
  loads = [];
  invokeMock.mockReset();
  unlisten.mockReset();
  invokeMock.mockImplementation((cmd: string) => {
    if (cmd !== "get_local_library") return Promise.resolve(undefined);
    const load = deferred<LocalLibrary>();
    loads.push(load);
    return load.promise;
  });
});
afterEach(cleanup);

const count = (cmd: string) =>
  invokeMock.mock.calls.filter(([c]) => c === cmd).length;
const loadCount = () => count("get_local_library");
const answer = (over?: Partial<LocalLibrary>) =>
  act(async () => loads.shift()!.resolve(library(over)));
const changed = () =>
  act(async () => handlers["local-library-changed"]({ payload: null }));
const progress = (read: number, found = 10) =>
  act(async () =>
    handlers["local-scan-progress"]({ payload: { read, found } }),
  );

async function setup(signedIn = true) {
  const store = createStore();
  store.set(isAuthenticatedAtom, signedIn);
  const wrapper = ({ children }: PropsWithChildren) => (
    <Provider store={store}>{children}</Provider>
  );
  let renders = 0;
  await act(async () => {
    renderHook(
      () => {
        renders++;
        useLocalLibrary();
      },
      { wrapper },
    );
  });
  return { store, renders: () => renders };
}

it("loads once signed in, then starts a scan", async () => {
  const { store } = await setup(false);
  expect(invokeMock).not.toHaveBeenCalled();

  await act(async () => store.set(isAuthenticatedAtom, true));
  expect(loadCount()).toBe(1);
  expect(count("scan_local_library")).toBe(0);

  await answer({ lastScan: 5 });
  expect(store.get(localLibraryAtom)?.lastScan).toBe(5);
  expect(loadCount()).toBe(1);
  expect(count("scan_local_library")).toBe(1);
});

it("reloads when the library changed, without rendering its host", async () => {
  const { store, renders } = await setup();
  await answer();
  const before = renders();
  await changed();
  await answer({ lastScan: 7 });
  await progress(1);
  expect(store.get(localLibraryAtom)?.lastScan).toBe(7);
  expect(loadCount()).toBe(2);
  expect(renders()).toBe(before);
});

it("loads exactly once more for any number of changes during a load", async () => {
  const { store } = await setup();
  await answer();
  await changed();
  await changed();
  await changed();
  expect(loadCount()).toBe(2);
  await answer({ lastScan: 1 });
  expect(loadCount()).toBe(3);
  await answer({ lastScan: 2 });
  expect(loadCount()).toBe(3);
  expect(store.get(localLibraryAtom)?.lastScan).toBe(2);
});

it("counts as scanning from the first progress until the scan is over", async () => {
  const { store } = await setup();
  await answer();
  expect(store.get(localScanningAtom)).toBe(false);

  await progress(3);
  expect(store.get(localScanProgressAtom)).toEqual({ read: 3, found: 10 });
  expect(store.get(localScanningAtom)).toBe(true);

  await changed();
  await answer({ scanning: true });
  expect(store.get(localScanProgressAtom)).toEqual({ read: 3, found: 10 });

  await changed();
  await answer({ scanning: false });
  expect(store.get(localScanProgressAtom)).toBeNull();
  expect(store.get(localScanningAtom)).toBe(false);
});

it("a slow scan that has found nothing yet counts too, without a reload", async () => {
  const { store } = await setup();
  await answer();
  await progress(0, 0);
  expect(store.get(localScanningAtom)).toBe(true);
  expect(loadCount()).toBe(1);

  await changed();
  await answer({ scanning: false });
  expect(store.get(localScanningAtom)).toBe(false);
  expect(loadCount()).toBe(2);
});

it("asks again when an answer is older than the scan's progress", async () => {
  const { store } = await setup();
  await answer();
  await changed();
  await progress(1);
  await answer({ scanning: false });
  expect(loadCount()).toBe(3);
  expect(store.get(localScanProgressAtom)).toEqual({ read: 1, found: 10 });

  await answer({ scanning: false });
  expect(loadCount()).toBe(3);
  expect(store.get(localScanProgressAtom)).toBeNull();
});

it("keeps the library and still scans when a load fails", async () => {
  const logged = vi.spyOn(console, "error").mockImplementation(() => {});
  const { store } = await setup();
  await act(async () => loads.shift()!.reject(new Error("no")));
  expect(count("scan_local_library")).toBe(1);

  await changed();
  await answer({ lastScan: 3 });
  await progress(1);
  await changed();
  await act(async () => loads.shift()!.reject(new Error("no")));
  expect(store.get(localLibraryAtom)?.lastScan).toBe(3);
  expect(store.get(localScanProgressAtom)).toBeNull();
  expect(logged).toHaveBeenCalledTimes(2);
  logged.mockRestore();
});

it("signing out clears both atoms and drops a load still running", async () => {
  const { store } = await setup();
  await answer();
  await progress(1);
  await changed();
  await act(async () => store.set(isAuthenticatedAtom, false));
  expect(store.get(localLibraryAtom)).toBeNull();
  expect(store.get(localScanProgressAtom)).toBeNull();
  expect(unlisten).toHaveBeenCalledTimes(2);

  await answer();
  await progress(2);
  expect(store.get(localLibraryAtom)).toBeNull();
  expect(store.get(localScanProgressAtom)).toBeNull();
});

it("a failed reload doesn't leave the library scanning for ever", async () => {
  const logged = vi.spyOn(console, "error").mockImplementation(() => {});
  const { store } = await setup();
  await answer({ scanning: true, lastScan: 3 });
  expect(store.get(localScanningAtom)).toBe(true);

  await changed();
  await act(async () => loads.shift()!.reject(new Error("no")));
  expect(store.get(localScanningAtom)).toBe(false);
  expect(store.get(localLibraryAtom)?.lastScan).toBe(3);
  expect(store.get(localLoadFailedAtom)).toBe(false);
  logged.mockRestore();
});

it("a failed first load says so and can be tried again", async () => {
  const logged = vi.spyOn(console, "error").mockImplementation(() => {});
  const { store } = await setup();
  await act(async () => loads.shift()!.reject(new Error("no")));
  expect(store.get(localLoadFailedAtom)).toBe(true);

  await act(async () => store.set(localLoadFailedAtom, false));
  expect(loadCount()).toBe(2);
  await act(async () => loads.shift()!.reject(new Error("no")));
  expect(store.get(localLoadFailedAtom)).toBe(true);

  await changed();
  await answer({ lastScan: 4 });
  expect(store.get(localLibraryAtom)?.lastScan).toBe(4);
  expect(store.get(localLoadFailedAtom)).toBe(false);
  expect(loadCount()).toBe(3);

  await act(async () => store.set(isAuthenticatedAtom, false));
  expect(loadCount()).toBe(3);
  logged.mockRestore();
});

it("queued songs follow their drive", async () => {
  const { store } = await setup();
  store.set(queueAtom, [localSong(1, { streamReady: false })]);
  await answer();
  expect(store.get(queueAtom)[0].streamReady).toBe(false);
  await changed();
  await answer({ songs: [localSong(1)] });
  expect(store.get(queueAtom)[0].streamReady).toBe(true);
});
