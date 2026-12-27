import { useState, useEffect } from "react";
import { useTranslation } from "react-i18next";
import { useAtom } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import {
  decorationsAtom,
  hideTitleBarAtom,
  miniplayerShadowAtom,
} from "../../atoms/ui";
import { tvModeAtom } from "../../atoms/tv";
import { useToast } from "../../contexts/ToastContext";
import Toggle from "../Toggle";
import SettingRow from "./SettingRow";
import LanguageSection from "./LanguageSection";
import RenderingSection from "./RenderingSection";
import UpdatesSection from "./UpdatesSection";

type TitleBarMode = "system" | "custom" | "hidden";

const TITLE_BAR_MODES: TitleBarMode[] = ["system", "custom", "hidden"];

export default function GeneralTab() {
  const { t } = useTranslation(["settings", "common"]);
  const [decorations, setDecorations] = useAtom(decorationsAtom);
  const [hideTitleBar, setHideTitleBar] = useAtom(hideTitleBarAtom);
  const [miniplayerShadow, setMiniplayerShadow] = useAtom(miniplayerShadowAtom);
  const [minimizeToTray, setMinimizeToTray] = useState(false);
  const [tvMode, setTvMode] = useAtom(tvModeAtom);
  const { showToast } = useToast();

  useEffect(() => {
    invoke<boolean>("get_minimize_to_tray")
      .then(setMinimizeToTray)
      .catch(() => {});
  }, []);

  const mode: TitleBarMode = hideTitleBar
    ? "hidden"
    : decorations
      ? "system"
      : "custom";

  const setMode = (next: TitleBarMode) => {
    if (next === "system") {
      setDecorations(true);
      if (hideTitleBar) setHideTitleBar(false);
      invoke("set_decorations", { enabled: true }).catch(() => {
        setDecorations(false);
        showToast(t("titleBar.failed"));
      });
    } else if (next === "custom") {
      setDecorations(false);
      setHideTitleBar(false);
      invoke("set_decorations", { enabled: false }).catch(() => {
        setDecorations(true);
        showToast(t("titleBar.failed"));
      });
    } else {
      setHideTitleBar(true);
      if (decorations) {
        setDecorations(false);
        invoke("set_decorations", { enabled: false }).catch(() => {
          setDecorations(true);
          showToast(t("titleBar.failed"));
        });
      }
    }
  };

  return (
    <div>
      <LanguageSection />
      <p className="text-[10.5px] font-bold tracking-[1.4px] uppercase text-th-text-faint mb-2.5">
        {t("titleBar.title")}
      </p>
      <div className="rounded-[14px] bg-th-surface border border-th-border-subtle overflow-hidden">
        {TITLE_BAR_MODES.map((id) => {
          const sel = mode === id;
          return (
            <button
              key={id}
              onClick={() => setMode(id)}
              style={
                sel
                  ? {
                      background:
                        "linear-gradient(90deg, color-mix(in srgb, var(--th-accent) 11%, transparent), transparent 72%)",
                    }
                  : undefined
              }
              className="relative w-full flex items-center gap-4 px-5 py-2.5 text-left border-t border-th-border-subtle first:border-t-0 transition-colors hover:bg-th-hl-faint"
            >
              {sel && (
                <span className="absolute left-0 top-0 bottom-0 w-[2px] bg-th-accent" />
              )}
              <span
                className={`w-[18px] h-[18px] shrink-0 rounded-full border-2 flex items-center justify-center ${
                  sel ? "border-th-accent" : "border-th-text-faint"
                }`}
              >
                <span
                  className={`w-2 h-2 rounded-full bg-th-accent transition-transform ${
                    sel ? "scale-100" : "scale-0"
                  }`}
                />
              </span>
              <span className="flex-1 min-w-0">
                <span
                  className={`block text-[13.5px] font-bold ${
                    sel ? "text-th-accent" : "text-th-text-primary"
                  }`}
                >
                  {t(`titleBar.${id}.label`)}
                </span>
                <span className="block text-[11.5px] text-th-text-muted mt-0.5">
                  {t(`titleBar.${id}.description`)}
                </span>
              </span>
            </button>
          );
        })}
      </div>

      <p className="text-[10.5px] font-bold tracking-[1.4px] uppercase text-th-text-faint mt-6 mb-1">
        {t("window.title")}
      </p>
      <div className="rounded-[14px] bg-th-surface border border-th-border-subtle overflow-hidden divide-y divide-th-border-subtle">
        <SettingRow
          title={t("window.closeToTray")}
          subtitle={t("window.closeToTrayHint")}
        >
          <button
            onClick={() => {
              const next = !minimizeToTray;
              setMinimizeToTray(next);
              invoke("set_minimize_to_tray", { enabled: next }).catch(() => {});
            }}
          >
            <Toggle on={minimizeToTray} />
          </button>
        </SettingRow>
        <SettingRow
          title={t("window.miniplayerShadow")}
          subtitle={t("window.miniplayerShadowHint")}
        >
          <button onClick={() => setMiniplayerShadow(!miniplayerShadow)}>
            <Toggle on={miniplayerShadow} />
          </button>
        </SettingRow>
      </div>

      <p className="text-[10.5px] font-bold tracking-[1.4px] uppercase text-th-text-faint mt-6 mb-1">
        {t("tv.title")}
      </p>
      <div className="rounded-[14px] bg-th-surface border border-th-border-subtle overflow-hidden divide-y divide-th-border-subtle">
        <SettingRow title={t("common:tvMode")} subtitle={t("tv.hint")}>
          <button onClick={() => setTvMode(!tvMode)}>
            <Toggle on={tvMode} />
          </button>
        </SettingRow>
      </div>
      <RenderingSection />
      <UpdatesSection />
    </div>
  );
}
