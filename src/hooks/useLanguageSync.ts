import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { eqSetDefaultNames } from "../api/equalizer";

/** Keeps the tray menu and the equalizer in the app's language. */
export function useLanguageSync(): void {
  const { t } = useTranslation(["menus", "player"]);
  useEffect(() => {
    invoke("set_tray_labels", {
      labels: {
        show: t("tray.show"),
        playPause: t("tray.playPause"),
        next: t("tray.next"),
        previous: t("tray.previous"),
        quit: t("tray.quit"),
      },
    }).catch((err) => console.warn("Failed to set the tray labels:", err));
    eqSetDefaultNames({
      myPreset: t("player:equalizer.unnamed.myPreset"),
      customCorrection: t("player:equalizer.unnamed.customCorrection"),
    }).catch((err) => console.warn("Failed to set the preset names:", err));
  }, [t]);
}
