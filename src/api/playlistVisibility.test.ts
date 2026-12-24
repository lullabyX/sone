import { describe, expect, it, vi } from "vitest";
import type { PlaylistFoldersResponse } from "../types";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

import { normalizePlaylistFolders } from "./tidal";

function accessOf(visibility: object) {
  const { items } = normalizePlaylistFolders({
    items: [
      {
        itemType: "PLAYLIST",
        data: { uuid: "p", title: "Mine", creator: { id: 42 }, ...visibility },
      },
    ],
    totalNumberOfItems: 1,
    cursor: null,
  } as unknown as PlaylistFoldersResponse);
  return items[0].kind === "playlist" ? items[0].data.accessType : null;
}

describe("the visibility of a playlist in the library list", () => {
  it.each([
    [{ sharingLevel: "PUBLIC" }, "PUBLIC"],
    [{ sharingLevel: "PRIVATE" }, "UNLISTED"],
    [{ publicPlaylist: true, sharingLevel: "PRIVATE" }, "PUBLIC"],
    [{ publicPlaylist: false }, "UNLISTED"],
    [{}, undefined],
  ])("%o is %s", (visibility, expected) => {
    expect(accessOf(visibility)).toBe(expected);
  });
});
