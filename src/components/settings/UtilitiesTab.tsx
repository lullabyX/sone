import { useState, useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { useAtomValue } from "jotai";
import { Check, Copy, Folder } from "lucide-react";
import { localDeletionAtom, localLibraryAtom } from "../../atoms/local";
import { tvModeAtom } from "../../atoms/tv";
import { useToast } from "../../contexts/ToastContext";
import { refreshApp } from "../../lib/refreshApp";
import Toggle from "../Toggle";
import DeleteLocalDataDialog from "./DeleteLocalDataDialog";
import SettingRow from "./SettingRow";

function LocalMusicData() {
  const { t } = useTranslation("settings");
  const library = useAtomValue(localLibraryAtom);
  const deletion = useAtomValue(localDeletionAtom);
  const [asking, setAsking] = useState(false);
  const rowRef = useRef<HTMLDivElement>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);

  const hasData =
    !!library && (library.folders.length > 0 || library.songs.length > 0);
  const disabled =
    deletion === "running" || (!hasData && deletion !== "failed");

  const cancel = () => {
    setAsking(false);
    buttonRef.current?.focus();
  };
  const deleted = () => {
    setAsking(false);
    // Not the button, which is disabled once the empty library has loaded.
    rowRef.current?.focus();
  };

  return (
    <div className="border-t border-th-border-subtle">
      <div ref={rowRef} tabIndex={-1} className="outline-none">
        <SettingRow
          title={t("utilities.localData")}
          subtitle={t("utilities.localDataHint")}
          disabled={disabled}
        >
          <button
            ref={buttonRef}
            disabled={disabled}
            onClick={() => setAsking(true)}
            className="px-3 py-1 text-[12px] border border-th-border-subtle rounded-md text-th-error enabled:hover:border-th-error/50 transition-colors shrink-0"
          >
            {t("utilities.localDataDelete")}
          </button>
        </SettingRow>
      </div>
      {asking && (
        <DeleteLocalDataDialog onCancel={cancel} onDeleted={deleted} />
      )}
    </div>
  );
}

export default function UtilitiesTab() {
  const { t } = useTranslation("settings");
  const { showToast } = useToast();
  const [enableLogging, setEnableLogging] = useState(true);
  const [logFolder, setLogFolder] = useState("");
  const [copied, setCopied] = useState(false);
  // Read ahead of the click: WebKit only lets a click write to the clipboard
  // while it is still being handled.
  const systemInfo = useRef<string | null>(null);
  const copiedTimer = useRef<ReturnType<typeof setTimeout>>(undefined);
  // A file manager or a clipboard is no use with a remote.
  const tvMode = useAtomValue(tvModeAtom);

  useEffect(() => {
    invoke<boolean>("get_enable_logging")
      .then(setEnableLogging)
      .catch(() => {});
    invoke<string>("get_log_folder")
      .then(setLogFolder)
      .catch(() => {});
    invoke<string>("get_system_info")
      .then((info) => {
        systemInfo.current = info;
      })
      .catch(() => {});
    return () => clearTimeout(copiedTimer.current);
  }, []);

  const copySystemInfo = async () => {
    try {
      const info =
        systemInfo.current ?? (await invoke<string>("get_system_info"));
      await navigator.clipboard.writeText(info);
      setCopied(true);
      clearTimeout(copiedTimer.current);
      copiedTimer.current = setTimeout(() => setCopied(false), 2000);
    } catch (e) {
      console.error("Failed to copy system info:", e);
      showToast(t("utilities.systemInfoCopyFailed"), "error");
    }
  };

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

      {!tvMode && (
        <div className="border-t border-th-border-subtle">
          <SettingRow
            title={t("utilities.systemInfo")}
            subtitle={t("utilities.systemInfoHint")}
          >
            <button
              onClick={() => void copySystemInfo()}
              className="flex items-center gap-1.5 shrink-0 px-3 py-1 text-[12px] border border-th-border-subtle rounded-md text-th-text-secondary hover:text-th-text-primary hover:border-th-accent/50 transition-colors"
            >
              {copied ? (
                <Check className="w-3.5 h-3.5" />
              ) : (
                <Copy className="w-3.5 h-3.5" />
              )}
              {copied
                ? t("utilities.systemInfoCopied")
                : t("utilities.copySystemInfo")}
            </button>
          </SettingRow>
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

      {!tvMode && <LocalMusicData />}
    </div>
  );
}
