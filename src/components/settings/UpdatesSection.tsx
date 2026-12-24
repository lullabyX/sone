import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useAtomValue, useStore } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import { getVersion } from "@tauri-apps/api/app";
import {
  appimageUpdateStateAtom,
  lastUpdateCheckAtom,
} from "../../atoms/updates";
import { useToast } from "../../contexts/ToastContext";
import {
  downloadPercent,
  recordUpdateCheck,
  restartAfterUpdate,
  showUpdateToast,
} from "../../lib/appimageUpdate";
import { safeErrorMessage } from "../../lib/errorUtils";
import { formatDate } from "../../lib/localeFormat";
import type { UpdateInfo } from "../../lib/updateToast";
import Toggle from "../Toggle";
import SettingRow from "./SettingRow";

export default function UpdatesSection() {
  const { t } = useTranslation("settings");
  const [active, setActive] = useState(false);
  const [checkOnLaunch, setCheckOnLaunch] = useState(true);
  const [version, setVersion] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);
  const state = useAtomValue(appimageUpdateStateAtom);
  const lastChecked = useAtomValue(lastUpdateCheckAtom);
  const store = useStore();
  const { showToast } = useToast();

  useEffect(() => {
    invoke<boolean>("get_appimage_updater_active")
      .then((on) => setActive(on === true))
      .catch(() => {});
    invoke<boolean>("get_update_check_on_launch")
      .then((on) => setCheckOnLaunch(on !== false))
      .catch(() => {});
    getVersion()
      .then(setVersion)
      .catch(() => {});
  }, []);

  if (!active) return null;

  const toggleCheckOnLaunch = () => {
    const next = !checkOnLaunch;
    setCheckOnLaunch(next);
    invoke("set_update_check_on_launch", { enabled: next }).catch(() =>
      setCheckOnLaunch(!next),
    );
  };

  const checkNow = () => {
    setChecking(true);
    invoke<UpdateInfo>("check_for_update")
      .then((info) => {
        recordUpdateCheck(store, info);
        if (info.available) showUpdateToast(info, store, showToast);
        else showToast(t("updates.upToDate"), "info");
      })
      .catch((err) =>
        showToast(safeErrorMessage(err, t("updates.checkFailed")), "error"),
      )
      .finally(() => setChecking(false));
  };

  const status =
    state.phase === "downloading"
      ? t("updates.downloadProgress", {
          percent: downloadPercent(state.downloaded, state.total),
        })
      : version
        ? t("updates.installedVersion", { version })
        : undefined;
  const subtitle = (status || lastChecked !== null) && (
    <>
      {status && <span className="block">{status}</span>}
      {lastChecked !== null && (
        <span className="block">
          {t("updates.lastChecked", {
            date: formatDate(new Date(lastChecked), {}),
          })}
        </span>
      )}
    </>
  );
  const buttonClass =
    "px-3 py-1 text-[12px] border border-th-border-subtle rounded-md text-th-text-secondary hover:text-th-text-primary hover:border-th-accent/50 transition-colors shrink-0 disabled:opacity-45";

  return (
    <>
      <p className="text-[10.5px] font-bold tracking-[1.4px] uppercase text-th-text-faint mt-6 mb-1">
        {t("updates.title")}
      </p>
      <div className="rounded-[14px] bg-th-surface border border-th-border-subtle overflow-hidden divide-y divide-th-border-subtle">
        <SettingRow title={t("updates.checkOnLaunch")}>
          <button
            role="switch"
            aria-checked={checkOnLaunch}
            aria-label={t("updates.checkOnLaunch")}
            onClick={toggleCheckOnLaunch}
          >
            <Toggle on={checkOnLaunch} />
          </button>
        </SettingRow>
        <SettingRow title={t("updates.check")} subtitle={subtitle}>
          <button
            onClick={checkNow}
            disabled={checking || state.phase === "downloading"}
            className={buttonClass}
          >
            {t("updates.checkNow")}
          </button>
        </SettingRow>
        {state.phase === "installed" && (
          <SettingRow
            title={t("updates.installed", { version: state.version })}
          >
            <button
              onClick={() => restartAfterUpdate(showToast)}
              className={buttonClass}
            >
              {t("updates.restartNow")}
            </button>
          </SettingRow>
        )}
      </div>
    </>
  );
}
