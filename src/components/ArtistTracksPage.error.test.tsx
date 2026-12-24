import { afterEach, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { getArtistTopTracksAll } from "../api/tidal";
import ArtistTracksPage from "./ArtistTracksPage";

vi.mock("../api/tidal", () => ({ getArtistTopTracksAll: vi.fn() }));
vi.mock("../hooks/usePlaySource", () => ({ usePlaySource: () => vi.fn() }));

afterEach(cleanup);

it.each([
  [
    { kind: "ProxyBlocked", message: { reason: "Proxy host is empty" } },
    "Proxy host is empty",
  ],
  [
    { kind: "Api", message: { status: 500, body: "server down" } },
    "server down",
  ],
  [{ kind: "Api", message: { status: 500 } }, "Failed to load tracks"],
])("says why the tracks didn't load", async (err, text) => {
  vi.mocked(getArtistTopTracksAll).mockRejectedValue(err);
  render(<ArtistTracksPage artistId={1} artistName="Band" />);
  expect(await screen.findByText("Couldn't load tracks")).toBeTruthy();
  expect(screen.getByText(text)).toBeTruthy();
  expect(screen.queryByText("No tracks available")).toBeNull();
});
