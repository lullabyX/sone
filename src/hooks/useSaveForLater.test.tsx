import { describe, it, expect, beforeEach, vi } from "vitest";
import { renderHook, act } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { PropsWithChildren } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useSaveForLater } from "./useSaveForLater";
import { saveForLaterKeysAtom } from "../atoms/saveForLater";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));

function setup(initial: Set<string> | null) {
  const store = createStore();
  store.set(saveForLaterKeysAtom, initial);
  const wrapper = ({ children }: PropsWithChildren) => (
    <Provider store={store}>{children}</Provider>
  );
  const { result } = renderHook(() => useSaveForLater(), { wrapper });
  return { store, result };
}

const album = { type: "albums" as const, id: "1" };

beforeEach(() => {
  vi.mocked(invoke).mockReset();
  vi.mocked(invoke).mockImplementation(() => Promise.resolve(undefined));
});

describe("useSaveForLater", () => {
  it("save adds key then calls API", async () => {
    const { result } = setup(new Set());
    await act(async () => {
      await result.current.save(album);
    });
    expect(result.current.isSaved(album)).toBe(true);
    expect(result.current.count).toBe(1);
    expect(invoke).toHaveBeenCalledWith("add_to_save_for_later", {
      items: [{ type: "albums", id: "1" }],
    });
  });

  it("unsave removes key", async () => {
    const { result } = setup(new Set(["albums:1"]));
    await act(async () => {
      await result.current.unsave(album);
    });
    expect(result.current.isSaved(album)).toBe(false);
    expect(invoke).toHaveBeenCalledWith("remove_from_save_for_later", {
      items: [{ type: "albums", id: "1" }],
    });
  });

  it("rolls back on failure", async () => {
    vi.mocked(invoke).mockImplementation(() =>
      Promise.reject(new Error("boom")),
    );
    const { result } = setup(new Set());
    await act(async () => {
      await expect(result.current.save(album)).rejects.toThrow("boom");
    });
    expect(result.current.isSaved(album)).toBe(false);
    expect(result.current.count).toBe(0);
  });

  it("rolls back a failed unsave by re-adding only its key", async () => {
    let reject!: (e: Error) => void;
    vi.mocked(invoke).mockImplementationOnce(
      () => new Promise((_, r) => (reject = r)),
    );
    const { result } = setup(new Set(["albums:1"]));
    let pending!: Promise<void>;
    act(() => {
      pending = result.current.unsave(album);
    });
    await act(async () => {
      await result.current.save({ type: "tracks", id: "2" });
    });
    await act(async () => {
      reject(new Error("boom"));
      await expect(pending).rejects.toThrow("boom");
    });
    expect(result.current.isSaved(album)).toBe(true);
    expect(result.current.isSaved({ type: "tracks", id: "2" })).toBe(true);
    expect(result.current.count).toBe(2);
  });

  it("null keys: save calls API without touching atom", async () => {
    const { store, result } = setup(null);
    await act(async () => {
      await result.current.save(album);
    });
    expect(store.get(saveForLaterKeysAtom)).toBeNull();
    expect(result.current.count).toBe(0);
    expect(result.current.isSaved(album)).toBe(false);
    expect(invoke).toHaveBeenCalledTimes(1);
  });
});
