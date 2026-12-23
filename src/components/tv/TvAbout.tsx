import { useEffect, useState } from "react";
import { useAtomValue, useStore } from "jotai";
import { useTranslation } from "react-i18next";
import { getVersion } from "@tauri-apps/api/app";
import { Bug, Globe } from "lucide-react";
import { appimageUpdateStateAtom, updateInfoAtom } from "../../atoms/updates";
import { useToast } from "../../contexts/ToastContext";
import {
  downloadPercent,
  installUpdate,
  restartAfterUpdate,
  updateToastAction,
} from "../../lib/appimageUpdate";
import { NEW_ISSUE_URL, REPO_URL } from "../../lib/projectLinks";
import { linkMenu } from "./tvMenu";
import { useTvNav } from "./TvNavContext";
import { TvQrCode } from "./TvQrCode";
import { TvSettingsRow, TvSettingsSection } from "./TvSettingsParts";

export function TvAboutSection() {
  const { t } = useTranslation(["tv", "common", "settings"]);
  const nav = useTvNav();
  const info = useAtomValue(updateInfoAtom);
  const state = useAtomValue(appimageUpdateStateAtom);
  const store = useStore();
  const { showToast } = useToast();
  const [version, setVersion] = useState<string | null>(null);
  // A TV can't open a browser: the links are QR codes for a phone.
  const openAbout = () =>
    nav.openMenu({
      title: t("about.title"),
      subtitle: version ? t("about.version", { version }) : undefined,
      items: [
        {
          label: t("about.projectPage"),
          icon: Globe,
          submenu: () => linkMenu(REPO_URL, t("about.projectPage")),
        },
        {
          label: t("about.reportProblem"),
          icon: Bug,
          submenu: () => linkMenu(NEW_ISSUE_URL, t("about.reportProblem")),
        },
      ],
    });

  useEffect(() => {
    getVersion()
      .then(setVersion)
      .catch(() => {});
  }, []);

  return (
    <TvSettingsSection title={t("common:aboutApp")}>
      <TvSettingsRow
        title="SONE"
        subtitle={t("about.hint")}
        value={
          version ? (
            <span className="text-[0.8rem] text-th-text-muted">{version}</span>
          ) : undefined
        }
        onSelect={openAbout}
      />
      {info && updateToastAction(info) === "update" ? (
        state.phase === "installed" ? (
          <TvSettingsRow
            title={t("settings:updates.installed", {
              version: state.version,
            })}
            value={<UpdateChip label={t("settings:updates.restartNow")} />}
            onSelect={() => restartAfterUpdate(showToast)}
          />
        ) : (
          <TvSettingsRow
            title={t("settings:updates.available", { version: info.latest })}
            subtitle={
              state.phase === "downloading"
                ? t("settings:updates.downloadProgress", {
                    percent: downloadPercent(state.downloaded, state.total),
                  })
                : state.phase === "error"
                  ? state.message
                  : undefined
            }
            value={<UpdateChip label={t("settings:updates.install")} />}
            onSelect={() => void installUpdate(store, showToast, info)}
          />
        )
      ) : (
        info?.available && (
          <>
            {/* The update lines do nothing when selected; they take focus only so
                the remote can scroll the section into view. */}
            <TvSettingsRow
              title={t("settings:updates.available", { version: info.latest })}
              subtitle={t("about.updateHint")}
              onSelect={() => {}}
            />
            <div className="px-[1rem]">
              <div
                data-tv-focusable
                tabIndex={0}
                role="group"
                aria-label={t("about.releasePageCode")}
                className="tv-track inline-block rounded-[1.4rem] p-[0.3rem]"
              >
                <TvQrCode
                  value={info.url}
                  label={t("about.releasePage")}
                  className="w-[9rem] h-[9rem]"
                />
              </div>
            </div>
          </>
        )
      )}
    </TvSettingsSection>
  );
}

function UpdateChip({ label }: { label: string }) {
  return (
    <span className="text-[0.8rem] font-semibold text-th-accent">{label}</span>
  );
}
