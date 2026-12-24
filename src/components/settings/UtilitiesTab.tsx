import { useState, useEffect } from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { useAtomValue } from "jotai";
import { Folder } from "lucide-react";
import { tvModeAtom } from "../../atoms/tv";
import { refreshApp } from "../../lib/refreshApp";
import Toggle from "../Toggle";
import SettingRow from "./SettingRow";

export default function UtilitiesTab() {
  const { t } = useTranslation("settings");
  const [enableLogging, setEnableLogging] = useState(true);
  const [logFolder, setLogFolder] = useState("");
  // A file manager is no use with a remote.
  const tvMode = useAtomValue(tvModeAtom);

  useEffect(() => {
    invoke<boolean>("get_enable_logging")
      .then(setEnableLogging)
      .catch(() => {});
    invoke<string>("get_log_folder")
      .then(setLogFolder)
      .catch(() => {});
  }, []);

  const openLogFolder = async () => {
    try {
      await invoke("open_log_folder");
    } catch (e) {
      console.error("Failed to open log folder:", e);
    }
  };

  return (
    <div>
      <p className="text-[10.5px] font-bold tracking-[1.4px] uppercase text-th-text-faint mb-1">
        {t("tabs.utilities")}
      </p>

      {/* Write logs — toggle row + log-folder sub-row (one setting, no divider between) */}
      <SettingRow
        title={t("utilities.writeLogs")}
        subtitle={t("utilities.writeLogsHint")}
      >
        <button
          onClick={() => {
            const next = !enableLogging;
            setEnableLogging(next);
            invoke("set_enable_logging", { enabled: next }).catch(() => {});
          }}
        >
          <Toggle on={enableLogging} />
        </button>
      </SettingRow>

      {enableLogging && (
        <div className="px-4 pb-3.5">
          <span className="block text-[10px] font-bold tracking-[0.9px] uppercase text-th-text-faint mb-[7px]">
            {t("utilities.logFolder")}
          </span>
          <div className="flex items-center gap-2">
            <code
              title={logFolder}
              className="flex-1 min-w-0 px-[11px] py-2 rounded-[9px] bg-th-inset border border-th-border-subtle font-mono text-[11px] text-th-text-secondary whitespace-nowrap overflow-hidden text-ellipsis"
            >
              {logFolder || "\u00a0"}
            </code>
            {!tvMode && (
              <button
                onClick={openLogFolder}
                className="flex items-center gap-1.5 shrink-0 px-3 py-2 text-[12px] border border-th-border-subtle rounded-md text-th-text-secondary hover:text-th-text-primary hover:border-th-accent/50 transition-colors"
              >
                <Folder className="w-3.5 h-3.5" />
                {t("utilities.openFolder")}
              </button>
            )}
          </div>
        </div>
      )}

      {/* Refresh App — separate setting, divider above */}
      <div className="border-t border-th-border-subtle">
        <SettingRow
          title={t("utilities.refreshApp")}
          subtitle={t("utilities.refreshAppHint")}
        >
          <button
            onClick={() => void refreshApp()}
            className="px-3 py-1 text-[12px] border border-th-border-subtle rounded-md text-th-text-secondary hover:text-th-text-primary hover:border-th-accent/50 transition-colors shrink-0"
          >
            {t("utilities.refreshAppButton")}
          </button>
        </SettingRow>
      </div>
    </div>
  );
}
