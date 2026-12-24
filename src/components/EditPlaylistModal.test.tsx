import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { Provider } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import { updatedPlaylistsAtom, userPlaylistsAtom } from "../atoms/playlists";
import { __resetPlaylistEditsForTests } from "../lib/playlistEdits";
import { signedIn } from "./tv/tvTestUtils";

const showToast = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("../contexts/ToastContext", () => ({
  useToast: () => ({ showToast }),
}));
vi.mock("./AvatarCropper", () => ({
  default: ({ onConfirm }: { onConfirm: (jpeg: string) => void }) => (
    <button onClick={() => onConfirm("SlBFRw==")}>Use this cover</button>
  ),
}));

import { EditPlaylistModal } from "./AddToPlaylistMenu";

let custom = false;
let setCover: () => Promise<string | null>;
let imageLoads = true;

function setup(accessType?: string) {
  const store = signedIn(42);
  store.set(userPlaylistsAtom, [
    { uuid: "p", title: "Mix", image: "old" } as never,
  ]);
  const onClose = vi.fn();
  const onUpdated = vi.fn();
  render(
    <Provider store={store}>
      <EditPlaylistModal
        playlist={{
          uuid: "p",
          title: "Mix",
          description: " As it was ",
          image: "old",
          accessType,
        }}
        onClose={onClose}
        onUpdated={onUpdated}
      />
    </Provider>,
  );
  return { store, onClose, onUpdated };
}

const updates = () =>
  vi
    .mocked(invoke)
    .mock.calls.filter(([c]) => c === "update_playlist")
    .map(([, args]) => args);
const coverCalls = () =>
  vi.mocked(invoke).mock.calls.filter(([c]) => c === "set_playlist_cover");

const accessSwitch = () =>
  screen
    .getByText("Make it public")
    .parentElement!.parentElement!.querySelector("button")!;

async function pickCover() {
  fireEvent.change(screen.getByLabelText("Cover image"), {
    target: { files: [new File(["x"], "a.png", { type: "image/png" })] },
  });
  fireEvent.click(await screen.findByText("Use this cover"));
}

describe("EditPlaylistModal cover", () => {
  beforeEach(() => {
    __resetPlaylistEditsForTests();
    showToast.mockReset();
    custom = false;
    imageLoads = true;
    setCover = async () => "new";
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "playlist_has_custom_cover") return custom;
      if (cmd === "set_playlist_cover") return setCover();
      return undefined;
    });
    URL.createObjectURL = vi.fn(() => "blob:x");
    URL.revokeObjectURL = vi.fn();
    vi.stubGlobal(
      "Image",
      class {
        onload?: () => void;
        onerror?: () => void;
        set src(_: string) {
          queueMicrotask(() => (imageLoads ? this.onload : this.onerror)?.());
        }
      },
    );
  });

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });

  it("leaves the cover alone when it wasn't changed", async () => {
    const { onClose } = setup();
    fireEvent.click(screen.getByText("Save"));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(coverCalls()).toHaveLength(0);
  });

  it("uploads the cropped cover on Save and shows it in the lists", async () => {
    const { store, onClose } = setup();
    await pickCover();
    expect(coverCalls()).toHaveLength(0);
    fireEvent.click(screen.getByText("Save"));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(coverCalls()[0][1]).toEqual({
      playlistId: "p",
      imageB64: "SlBFRw==",
    });
    expect(store.get(userPlaylistsAtom)[0].image).toBe("new");
    expect(store.get(updatedPlaylistsAtom).get("p")?.image).toBe("new");
  });

  it("offers Remove only for a custom cover, and clears it on Save", async () => {
    custom = true;
    const { onClose } = setup();
    fireEvent.click(await screen.findByText("Remove"));
    expect(screen.queryByText("Remove")).toBeNull();
    fireEvent.click(screen.getByText("Save"));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(coverCalls()[0][1]).toEqual({ playlistId: "p", imageB64: null });
  });

  it("Remove on a fresh pick goes back to the automatic cover", async () => {
    const { onClose } = setup();
    expect(screen.queryByText("Remove")).toBeNull();
    await pickCover();
    fireEvent.click(screen.getByText("Remove"));
    fireEvent.click(screen.getByText("Save"));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(coverCalls()).toHaveLength(0);
  });

  it("stays open when the upload fails, with the details saved", async () => {
    setCover = () => Promise.reject(new Error("no"));
    const { onClose } = setup();
    await pickCover();
    fireEvent.change(screen.getByDisplayValue("Mix"), {
      target: { value: "Mix 2" },
    });
    fireEvent.click(screen.getByText("Save"));
    await screen.findByText(/Couldn't upload the cover/);
    expect(updates()).toEqual([{ playlistId: "p", title: "Mix 2" }]);
    expect(onClose).not.toHaveBeenCalled();
    expect(screen.getByText("Save")).toBeTruthy();
  });

  it("says so when the file isn't an image it can open", async () => {
    imageLoads = false;
    setup();
    fireEvent.change(screen.getByLabelText("Cover image"), {
      target: { files: [new File(["x"], "a.heic")] },
    });
    await screen.findByText(/Couldn't open that image/);
  });

  it("Escape while cropping closes only the cropper", async () => {
    const { onClose } = setup();
    fireEvent.change(screen.getByLabelText("Cover image"), {
      target: { files: [new File(["x"], "a.png")] },
    });
    await screen.findByText("Use this cover");
    fireEvent.keyDown(window, { key: "Escape" });
    await screen.findByText("Edit playlist");
    expect(onClose).not.toHaveBeenCalled();
  });

  it("sends only what was changed", async () => {
    const { onClose, onUpdated } = setup("PUBLIC");
    fireEvent.change(screen.getByPlaceholderText(/description/i), {
      target: { value: "New " },
    });
    fireEvent.click(screen.getByText("Save"));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(updates()).toEqual([{ playlistId: "p", description: "New" }]);
    expect(onUpdated).toHaveBeenCalledWith({ description: "New" });
  });

  it("sends nothing when nothing was changed", async () => {
    const { onClose } = setup("PUBLIC");
    fireEvent.click(screen.getByText("Save"));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(updates()).toEqual([]);
  });

  it("sends nothing for a change that was undone", async () => {
    const { onClose } = setup("PUBLIC");
    const text = screen.getByPlaceholderText(/description/i);
    fireEvent.change(text, { target: { value: "New" } });
    fireEvent.change(text, { target: { value: " As it was " } });
    const name = screen.getByDisplayValue("Mix");
    fireEvent.change(name, { target: { value: "Mix 2" } });
    fireEvent.change(name, { target: { value: "Mix" } });
    fireEvent.click(accessSwitch());
    fireEvent.click(accessSwitch());
    fireEvent.click(screen.getByText("Save"));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(updates()).toEqual([]);
  });

  it("saves a cleared description", async () => {
    const { onClose } = setup("PUBLIC");
    fireEvent.change(screen.getByPlaceholderText(/description/i), {
      target: { value: "" },
    });
    fireEvent.click(screen.getByText("Save"));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(updates()).toEqual([{ playlistId: "p", description: "" }]);
  });

  it("changes the visibility only from its switch, once it is known", async () => {
    const { onClose } = setup("PUBLIC");
    fireEvent.click(accessSwitch());
    fireEvent.click(screen.getByText("Save"));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(updates()).toEqual([{ playlistId: "p", accessType: "UNLISTED" }]);
    cleanup();

    setup();
    expect(accessSwitch()).toHaveProperty("disabled", true);
  });
});
