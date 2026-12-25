import { describe, it, expect, beforeEach, vi } from "vitest";
import { renderHook, cleanup } from "@testing-library/react";
import { Provider, createStore } from "jotai";
import type { PropsWithChildren } from "react";

import { useShortcuts } from "./useShortcuts";
import { shortcutsAtom, DEFAULT_BINDINGS } from "../lib/shortcuts";
import { claimKey } from "../lib/keyClaim";

function press(init: KeyboardEventInit) {
  window.dispatchEvent(
    new KeyboardEvent("keydown", { ...init, bubbles: true }),
  );
}

function pressIn(el: HTMLElement, init: KeyboardEventInit) {
  el.dispatchEvent(new KeyboardEvent("keydown", { ...init, bubbles: true }));
}

function mount(
  dispatch: Parameters<typeof useShortcuts>[0],
  bindings = DEFAULT_BINDINGS,
) {
  const store = createStore();
  store.set(shortcutsAtom, bindings);
  const wrapper = ({ children }: PropsWithChildren) => (
    <Provider store={store}>{children}</Provider>
  );
  renderHook(() => useShortcuts(dispatch), { wrapper });
}

describe("useShortcuts", () => {
  beforeEach(() => cleanup());

  it("fires volume up on Ctrl+ArrowUp", () => {
    const volumeUp = vi.fn();
    mount({ volumeUp });
    press({ code: "ArrowUp", ctrlKey: true });
    expect(volumeUp).toHaveBeenCalledTimes(1);
  });

  it("ignores a bare ArrowUp so it can scroll", () => {
    const volumeUp = vi.fn();
    mount({ volumeUp });
    press({ code: "ArrowUp" });
    expect(volumeUp).not.toHaveBeenCalled();
  });

  it("fires search on Ctrl+K and not on Ctrl+S", () => {
    const focusSearch = vi.fn();
    mount({ focusSearch });
    press({ code: "KeyS", ctrlKey: true });
    expect(focusSearch).not.toHaveBeenCalled();
    press({ code: "KeyK", ctrlKey: true });
    expect(focusSearch).toHaveBeenCalledTimes(1);
  });

  it("fires shuffle on Alt+S and repeat on Alt+R", () => {
    const toggleShuffle = vi.fn();
    const toggleRepeat = vi.fn();
    mount({ toggleShuffle, toggleRepeat });
    press({ code: "KeyS", altKey: true });
    press({ code: "KeyR", altKey: true });
    expect(toggleShuffle).toHaveBeenCalledTimes(1);
    expect(toggleRepeat).toHaveBeenCalledTimes(1);
  });

  it("switches the equalizer on Alt+E, not on the AltGr+E that types ę", () => {
    const toggleEqualizer = vi.fn();
    mount({ toggleEqualizer });
    const input = document.createElement("input");
    document.body.appendChild(input);
    input.focus();
    // AltGr sets no `altKey` in WebKitGTK.
    pressIn(input, { code: "KeyE", key: "ę" });
    pressIn(input, { code: "KeyE", key: "e", ctrlKey: true, altKey: true });
    pressIn(input, { code: "KeyE", key: "E", shiftKey: true, altKey: true });
    expect(toggleEqualizer).not.toHaveBeenCalled();
    pressIn(input, { code: "KeyE", key: "e", altKey: true });
    pressIn(input, { code: "KeyE", key: "e", altKey: true, repeat: true });
    expect(toggleEqualizer).toHaveBeenCalledTimes(1);
    input.remove();
  });

  it("keeps Alt combos live in a text field while bare letters stay muted", () => {
    const toggleShuffle = vi.fn();
    const muteToggle = vi.fn();
    mount({ toggleShuffle, muteToggle });

    const input = document.createElement("input");
    document.body.appendChild(input);
    input.focus();

    pressIn(input, { code: "KeyM" });
    expect(muteToggle).not.toHaveBeenCalled();

    pressIn(input, { code: "KeyS", altKey: true });
    expect(toggleShuffle).toHaveBeenCalledTimes(1);

    input.remove();
  });

  it("leaves Ctrl+arrow word jumps to a focused text field", () => {
    const nextTrack = vi.fn();
    const prevTrack = vi.fn();
    const volumeUp = vi.fn();
    mount({ nextTrack, prevTrack, volumeUp });

    const input = document.createElement("input");
    document.body.appendChild(input);
    input.focus();

    pressIn(input, { code: "ArrowRight", ctrlKey: true });
    pressIn(input, { code: "ArrowLeft", ctrlKey: true, shiftKey: true });
    pressIn(input, { code: "ArrowUp", ctrlKey: true });
    expect(nextTrack).not.toHaveBeenCalled();
    expect(prevTrack).not.toHaveBeenCalled();
    expect(volumeUp).not.toHaveBeenCalled();

    input.remove();
    press({ code: "ArrowRight", ctrlKey: true });
    expect(nextTrack).toHaveBeenCalledTimes(1);
  });

  it("leaves a rebound clipboard combo to a focused text field", () => {
    const likeToggle = vi.fn();
    mount(
      { likeToggle },
      {
        ...DEFAULT_BINDINGS,
        likeToggle: { code: "KeyV", mod: true, shift: false, alt: false },
      },
    );

    const input = document.createElement("textarea");
    document.body.appendChild(input);
    input.focus();
    pressIn(input, { code: "KeyV", ctrlKey: true });
    expect(likeToggle).not.toHaveBeenCalled();
    input.remove();
  });

  it("keeps app-level Ctrl combos live in a text field", () => {
    const focusSearch = vi.fn();
    const closeWindow = vi.fn();
    mount({ focusSearch, closeWindow });

    const input = document.createElement("input");
    document.body.appendChild(input);
    input.focus();
    pressIn(input, { code: "KeyK", ctrlKey: true });
    pressIn(input, { code: "KeyW", ctrlKey: true });
    expect(focusSearch).toHaveBeenCalledTimes(1);
    expect(closeWindow).toHaveBeenCalledTimes(1);
    input.remove();
  });

  it("dispatches a fixed action on its default even when storage moved it", () => {
    const refreshData = vi.fn();
    mount(
      { refreshData },
      {
        ...DEFAULT_BINDINGS,
        refreshData: { code: "F1", mod: false, shift: false, alt: false },
      },
    );
    press({ code: "F1" });
    expect(refreshData).not.toHaveBeenCalled();
    press({ code: "KeyR", ctrlKey: true, shiftKey: true });
    expect(refreshData).toHaveBeenCalledTimes(1);
  });

  it("keeps a fixed combo when a later-sorting action stores it", () => {
    const refreshData = vi.fn();
    const volumeUp = vi.fn();
    mount(
      { refreshData, volumeUp },
      {
        ...DEFAULT_BINDINGS,
        volumeUp: { code: "KeyR", mod: true, shift: true, alt: false },
      },
    );
    press({ code: "KeyR", ctrlKey: true, shiftKey: true });
    expect(refreshData).toHaveBeenCalledTimes(1);
    expect(volumeUp).not.toHaveBeenCalled();
  });

  it("dispatches a fixed action even when storage cleared its binding", () => {
    const refreshData = vi.fn();
    mount({ refreshData }, { ...DEFAULT_BINDINGS, refreshData: null });
    press({ code: "KeyR", ctrlKey: true, shiftKey: true });
    expect(refreshData).toHaveBeenCalledTimes(1);
  });

  it("fires close on Ctrl+W and quit on Ctrl+Q", () => {
    const closeWindow = vi.fn();
    const quitApp = vi.fn();
    mount({ closeWindow, quitApp });
    press({ code: "KeyW", ctrlKey: true });
    press({ code: "KeyQ", ctrlKey: true });
    expect(closeWindow).toHaveBeenCalledTimes(1);
    expect(quitApp).toHaveBeenCalledTimes(1);
  });

  it("does not repeat close or quit while the key is held", () => {
    const closeWindow = vi.fn();
    const quitApp = vi.fn();
    mount({ closeWindow, quitApp });
    press({ code: "KeyW", ctrlKey: true, repeat: true });
    press({ code: "KeyQ", ctrlKey: true, repeat: true });
    expect(closeWindow).not.toHaveBeenCalled();
    expect(quitApp).not.toHaveBeenCalled();
  });

  it("ignores a key an earlier handler already consumed", () => {
    const muteToggle = vi.fn();
    mount({ muteToggle });
    const eat = (e: KeyboardEvent) => e.preventDefault();
    window.addEventListener("keydown", eat, true);
    press({ code: "KeyM", cancelable: true });
    window.removeEventListener("keydown", eat, true);
    expect(muteToggle).not.toHaveBeenCalled();
  });

  it("treats focus moved into a text field during the keydown as typing", () => {
    const likeToggle = vi.fn();
    mount({ likeToggle });
    const input = document.createElement("input");
    const button = document.createElement("button");
    document.body.append(input, button);
    button.focus();
    const redirect = () => input.focus();
    window.addEventListener("keydown", redirect, true);
    pressIn(button, { code: "KeyL" });
    window.removeEventListener("keydown", redirect, true);
    input.remove();
    button.remove();
    expect(likeToggle).not.toHaveBeenCalled();
  });

  it("ignores a key the TV interface claimed", () => {
    const muteToggle = vi.fn();
    mount({ muteToggle });
    const claim = (e: Event) => claimKey(e);
    window.addEventListener("keydown", claim, true);
    press({ code: "KeyM" });
    window.removeEventListener("keydown", claim, true);
    expect(muteToggle).not.toHaveBeenCalled();
  });
});
