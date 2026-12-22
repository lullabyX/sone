import { useEffect, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  dispatchTvKey,
  faceButtons,
  heldKeys,
  padKeys,
  readPads,
  STANDARD_FACE_BUTTONS,
  type FaceButtons,
} from "./tvGamepad";

const TV_PAD_REPEAT_DELAY_MS = 400;
const TV_PAD_REPEAT_MS = 110;
// The desktop never sees gamepad input, so its idle timer would blank the
// screen mid-navigation; report presses as activity, at most this often.
const TV_PAD_ACTIVITY_MS = 10_000;
const REPEATS = new Set([
  "ArrowUp",
  "ArrowDown",
  "ArrowLeft",
  "ArrowRight",
  "AudioVolumeUp",
  "AudioVolumeDown",
]);

/**
 * Turns gamepad input into the keys a remote sends. Polls once a frame
 * while a pad is connected; held arrows and volume repeat like a held
 * remote key.
 */
export function useTvGamepad(enabled: boolean): void {
  const held = useRef(new Set<string>());
  const repeatAt = useRef(new Map<string, number>());
  const triggerAxes = useRef(new Map<string, Set<number>>());

  useEffect(() => {
    if (!enabled || typeof navigator.getGamepads !== "function") return;
    let frame: number | null = null;
    let face: FaceButtons | null = null;
    let activityAt = -Infinity;
    Promise.resolve()
      .then(() => invoke<unknown>("get_webkit_version"))
      .then(faceButtons, () => STANDARD_FACE_BUTTONS)
      .then((f) => (face = f));
    const pads = () => navigator.getGamepads?.() ?? [];

    const release = () => {
      for (const key of held.current) dispatchTvKey("keyup", key);
      held.current = new Set();
      repeatAt.current.clear();
    };
    const tick = () => {
      frame = requestAnimationFrame(tick);
      if (document.hidden) return;
      const next = heldKeys(
        readPads(pads(), triggerAxes.current),
        held.current,
        face,
      );
      const { down, up } = padKeys(held.current, next);
      held.current = next;
      const now = performance.now();
      if (next.size > 0 && now - activityAt >= TV_PAD_ACTIVITY_MS) {
        activityAt = now;
        Promise.resolve()
          .then(() => invoke("report_user_activity"))
          .catch(() => {});
      }
      for (const key of up) {
        repeatAt.current.delete(key);
        dispatchTvKey("keyup", key);
      }
      for (const [key, at] of repeatAt.current) {
        if (now < at) continue;
        repeatAt.current.set(key, now + TV_PAD_REPEAT_MS);
        dispatchTvKey("keydown", key, true);
      }
      for (const key of down) {
        if (REPEATS.has(key)) {
          repeatAt.current.set(key, now + TV_PAD_REPEAT_DELAY_MS);
        }
        dispatchTvKey("keydown", key);
      }
    };
    const start = () => {
      if (frame === null) frame = requestAnimationFrame(tick);
    };
    const stop = () => {
      if (frame !== null) cancelAnimationFrame(frame);
      frame = null;
      release();
    };
    const onDisconnect = (e: Event) => {
      const gone = (e as GamepadEvent).gamepad;
      const left = pads().some(
        (p) => p && p.connected !== false && p.index !== gone?.index,
      );
      if (!left) stop();
    };

    if (pads().some(Boolean)) start();
    window.addEventListener("gamepadconnected", start);
    window.addEventListener("gamepaddisconnected", onDisconnect);
    return () => {
      window.removeEventListener("gamepadconnected", start);
      window.removeEventListener("gamepaddisconnected", onDisconnect);
      stop();
    };
  }, [enabled]);
}
