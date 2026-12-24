import { afterEach, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { searchTidal } from "../api/tidal";
import SearchView from "./SearchView";

vi.mock("../api/tidal", () => ({ searchTidal: vi.fn() }));
vi.mock("../hooks/usePlaybackActions", () => ({
  usePlaybackActions: () => ({}),
}));
vi.mock("../hooks/useMediaPlay", () => ({ useMediaPlay: () => vi.fn() }));
vi.mock("../hooks/useNavigation", () => ({ useNavigation: () => ({}) }));
vi.mock("../hooks/useFavorites", () => ({ useFavorites: () => ({}) }));

afterEach(cleanup);

it.each([
  [
    { kind: "Network", message: "connection refused" },
    "Connection failed: connection refused",
  ],
  [
    { kind: "Api", message: { status: 500, body: "server down" } },
    "server down",
  ],
  [{ kind: "Api", message: { status: 500 } }, "An unexpected error occurred"],
])("says why a search failed", async (err, text) => {
  vi.mocked(searchTidal).mockRejectedValue(err);
  render(<SearchView query="x" onBack={() => {}} />);
  expect(await screen.findByText("Search failed")).toBeTruthy();
  expect(screen.getByText(text)).toBeTruthy();
});
