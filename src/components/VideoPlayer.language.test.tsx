import { afterEach, expect, it, vi } from "vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { Provider, createStore } from "jotai";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(undefined)),
}));

import { currentVideoAtom, videoExpandedAtom } from "../atoms/video";
import { ToastProvider } from "../contexts/ToastContext";
import i18n from "../i18n";
import type { TidalVideo } from "../types";
import VideoPlayer from "./VideoPlayer";

afterEach(async () => {
  cleanup();
  await act(() => i18n.changeLanguage("en"));
  i18n.removeResourceBundle("de", "player");
});

it("translates the picture qualities", async () => {
  const store = createStore();
  store.set(currentVideoAtom, { id: 9, title: "V", duration: 1 } as TidalVideo);
  store.set(videoExpandedAtom, true);
  render(
    <Provider store={store}>
      <ToastProvider>
        <VideoPlayer />
      </ToastProvider>
    </Provider>,
  );
  const button = document.querySelector('[data-control="quality"]')!;
  expect(button.textContent).toBe("High");
  expect(button.getAttribute("title")).toBe("Quality");

  i18n.addResourceBundle("de", "player", {
    video: {
      qualityHigh: "Hoch",
      qualityMedium: "Mittel",
      qualityLow: "Gering",
    },
  });
  await act(() => i18n.changeLanguage("de"));
  fireEvent.click(button);
  expect(button.textContent).toBe("Hoch");
  expect(screen.getByText("Mittel")).toBeTruthy();
  expect(screen.getByText("Gering")).toBeTruthy();
});
