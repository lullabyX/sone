import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";

/** Keeps the tray menu in the app's language. */
export function useLanguageSync(): void {
  const { t } = useTranslation("menus");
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
  }, [t]);
}
