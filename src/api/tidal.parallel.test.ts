import { beforeEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { clearCache, getAlbumPage, getMixItems } from "./tidal";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve({})),
}));

beforeEach(() => {
  clearCache();
  vi.mocked(invoke).mockClear();
});

it("albums and mixes stay in the queue unless a page asks", async () => {
  await getAlbumPage(1);
  await getMixItems("m1");
  expect(invoke).toHaveBeenCalledWith("get_album_page", {
    albumId: 1,
    parallel: false,
  });
  expect(invoke).toHaveBeenCalledWith("get_mix_items", {
    mixId: "m1",
    parallel: false,
  });
});

it("a page can load an album or a mix in parallel", async () => {
  await getAlbumPage(2, { parallel: true });
  await getMixItems("m2", { parallel: true });
  expect(invoke).toHaveBeenCalledWith("get_album_page", {
    albumId: 2,
    parallel: true,
  });
  expect(invoke).toHaveBeenCalledWith("get_mix_items", {
    mixId: "m2",
    parallel: true,
  });
});
