import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { openUrl } from "@tauri-apps/plugin-opener";
import type { createStore } from "jotai";
import {
  appimageUpdateStateAtom,
  lastUpdateCheckAtom,
  updateInfoAtom,
} from "../atoms/updates";
import type { useToast } from "../contexts/ToastContext";
import i18n from "../i18n";
import { safeErrorMessage } from "./errorUtils";
import type { UpdateInfo } from "./updateToast";

export type AppImageUpdateState =
  | { phase: "idle" }
  | { phase: "downloading"; downloaded: number; total: number }
  | { phase: "installed"; version: string }
  | { phase: "error"; message: string };

type Store = ReturnType<typeof createStore>;
type ShowToast = ReturnType<typeof useToast>["showToast"];

export function updateToastAction(info: UpdateInfo): "update" | "view" {
  return info.available && info.appimageUpdatable ? "update" : "view";
}

export async function runAppImageUpdate(
  set: (s: AppImageUpdateState) => void,
): Promise<void> {
  let unlisten: (() => void) | undefined;
  try {
    set({ phase: "downloading", downloaded: 0, total: 0 });
    unlisten = await listen<{ downloaded: number; total: number }>(
      "appimage-update-progress",
      ({ payload }) =>
        set({
          phase: "downloading",
          downloaded: payload.downloaded,
          total: payload.total,
        }),
    );
    const version = await invoke<string>("install_appimage_update");
    set({ phase: "installed", version });
  } catch (err) {
    set({
      phase: "error",
      message: safeErrorMessage(err, i18n.t("settings:updates.failed")),
    });
  } finally {
    unlisten?.();
  }
}

export function downloadPercent(downloaded: number, total: number): number {
  return total > 0 ? Math.min(100, Math.floor((downloaded * 100) / total)) : 0;
}

export function restartAfterUpdate(showToast: ShowToast): void {
  invoke("restart_after_update").catch((err) =>
    showToast(
      safeErrorMessage(err, i18n.t("settings:updates.restartFailed")),
      "error",
    ),
  );
}

function showInstalledToast(showToast: ShowToast, version: string): void {
  showToast(
    i18n.t("settings:updates.installed", { version }),
    "success",
    30000,
    {
      label: i18n.t("settings:updates.restartNow"),
      onClick: () => restartAfterUpdate(showToast),
    },
  );
}

export function recordUpdateCheck(store: Store, info: UpdateInfo): void {
  store.set(updateInfoAtom, info);
  store.set(lastUpdateCheckAtom, Date.now());
}

function viewRelease(url: string) {
  return {
    label: i18n.t("settings:updates.viewRelease"),
    onClick: () => {
      openUrl(url).catch(() => {});
    },
  };
}

export async function installUpdate(
  store: Store,
  showToast: ShowToast,
  info: UpdateInfo,
): Promise<void> {
  const current = store.get(appimageUpdateStateAtom);
  if (current.phase === "downloading") return;
  if (current.phase === "installed") {
    showInstalledToast(showToast, current.version);
    return;
  }
  showToast(
    i18n.t("settings:updates.downloading", { version: info.latest }),
    "info",
  );
  await runAppImageUpdate((s) => store.set(appimageUpdateStateAtom, s));
  const done = store.get(appimageUpdateStateAtom);
  if (done.phase === "installed") showInstalledToast(showToast, done.version);
  else if (done.phase === "error")
    showToast(done.message, "error", 30000, viewRelease(info.url));
}

export function showUpdateToast(
  info: UpdateInfo,
  store: Store,
  showToast: ShowToast,
): void {
  const message = i18n.t("settings:updates.available", {
    version: info.latest,
  });
  if (updateToastAction(info) === "update") {
    showToast(message, "info", 30000, {
      label: i18n.t("settings:updates.install"),
      onClick: () => void installUpdate(store, showToast, info),
    });
  } else {
    showToast(message, "info", 30000, viewRelease(info.url));
  }
}
