import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useAtom, useAtomValue, useStore } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import {
  autoplayAtom,
  trackNotificationsAtom,
  trackNotificationTextAtom,
  bitPerfectAtom,
  volumeNormalizationAtom,
  gaplessAtom,
  exclusiveModeAtom,
  allowExplicitAtom,
  allowAiAtom,
  currentTrackAtom,
  queueAtom,
  manualQueueAtom,
} from "../../atoms/playback";
import { videoCoversAtom } from "../../atoms/ui";
import { resetPlaybackForContentChange } from "../../lib/playbackReset";
import Toggle from "../Toggle";
import SettingRow from "./SettingRow";
import TrackTextField from "./TrackTextField";
import QualityPicker from "./QualityPicker";
import ContentOffDialog, { type ContentKind } from "./ContentOffDialog";

export default function PlaybackTab() {
  const { t } = useTranslation(["settings", "player"]);
  const [autoplay, setAutoplay] = useAtom(autoplayAtom);
  const [trackNotifications, setTrackNotifications] = useAtom(
    trackNotificationsAtom,
  );
  const [notificationText, setNotificationText] = useAtom(
    trackNotificationTextAtom,
  );
  const [videoCovers, setVideoCovers] = useAtom(videoCoversAtom);
  const [volumeNormalization, setVolumeNormalization] = useAtom(
    volumeNormalizationAtom,
  );
  const [allowExplicit, setAllowExplicit] = useAtom(allowExplicitAtom);
  const [allowAi, setAllowAi] = useAtom(allowAiAtom);
  const [gapless, setGapless] = useAtom(gaplessAtom);
  const bitPerfect = useAtomValue(bitPerfectAtom);
  const exclusiveMode = useAtomValue(exclusiveModeAtom);
  const [gaplessSupported, setGaplessSupported] = useState(false);
  const store = useStore();

  useEffect(() => {
    invoke<boolean>("get_gapless_supported")
      .then(setGaplessSupported)
      .catch(() => {});
  }, []);

  const gaplessDisabled = !gaplessSupported && !exclusiveMode && !bitPerfect;

  const [pendingOff, setPendingOff] = useState<ContentKind | null>(null);

  const hasPlayback = () =>
    !!store.get(currentTrackAtom) ||
    store.get(queueAtom).length > 0 ||
    store.get(manualQueueAtom).length > 0;

  const applyOff = (which: ContentKind) => {
    if (which === "explicit") setAllowExplicit(false);
    else setAllowAi(false);
    resetPlaybackForContentChange(store);
    setPendingOff(null);
  };

  const onContentToggle = (which: ContentKind, current: boolean) => {
    if (!current) {
      if (which === "explicit") setAllowExplicit(true);
      else setAllowAi(true);
      return;
    }
    if (hasPlayback()) setPendingOff(which);
    else applyOff(which);
  };

  return (
    <div>
      <p className="text-[10.5px] font-bold tracking-[1.4px] uppercase text-th-text-faint mb-2.5">
        {t("quality.title")}
      </p>
      <QualityPicker />
      <p className="text-[11px] text-th-text-muted mt-2.5">
        {t("quality.hint")}
      </p>

      <p className="text-[10.5px] font-bold tracking-[1.4px] uppercase text-th-text-faint mt-6 mb-1">
        {t("tabs.playback")}
      </p>
      <div
        className="rounded-[14px] bg-th-surface border border-th-border-subtle overflow-hidden divide-y divide-th-border-subtle"
        style={{ boxShadow: "inset 0 2px 8px rgba(0,0,0,.32)" }}
      >
        <SettingRow
          title={t("playback.autoplay")}
          subtitle={t("playback.autoplayHint")}
        >
          <button onClick={() => setAutoplay(!autoplay)}>
            <Toggle on={autoplay} />
          </button>
        </SettingRow>

        <SettingRow
          title={t("playback.gapless")}
          subtitle={t("playback.gaplessHint")}
          disabled={gaplessDisabled}
          tooltip={
            gaplessDisabled ? t("playback.gaplessUnsupported") : undefined
          }
        >
          <button
            disabled={gaplessDisabled}
            className="disabled:cursor-not-allowed"
            onClick={async () => {
              const next = !gapless;
              setGapless(next);
              await invoke("set_gapless", { enabled: next }).catch(() => {});
            }}
          >
            <Toggle on={gapless && !gaplessDisabled} />
          </button>
        </SettingRow>

        <SettingRow
          title={t("playback.normalize")}
          subtitle={
            bitPerfect
              ? t("playback.normalizeOff")
              : t("playback.normalizeHint")
          }
          disabled={bitPerfect}
          tooltip={bitPerfect ? t("playback.normalizeOffTooltip") : undefined}
        >
          <button
            disabled={bitPerfect}
            className="disabled:cursor-not-allowed"
            onClick={() => {
              if (bitPerfect) return;
              const next = !volumeNormalization;
              setVolumeNormalization(next);
              invoke("set_volume_normalization", { enabled: next }).catch(
                () => {},
              );
            }}
          >
            <Toggle on={volumeNormalization} />
          </button>
        </SettingRow>

        <SettingRow
          title={t("playback.animatedCovers")}
          subtitle={t("playback.animatedCoversHint")}
        >
          <button onClick={() => setVideoCovers(!videoCovers)}>
            <Toggle on={videoCovers} />
          </button>
        </SettingRow>

        <SettingRow
          title={t("playback.trackNotifications")}
          subtitle={t("playback.trackNotificationsHint")}
        >
          <button onClick={() => setTrackNotifications(!trackNotifications)}>
            <Toggle on={trackNotifications} />
          </button>
        </SettingRow>
        {trackNotifications && (
          <div className="px-4 py-3 space-y-1.5">
            <TrackTextField
              id="track-notification-text"
              label={t("playback.trackNotificationText")}
              value={notificationText}
              placeholder={t("player:trackNotification")}
              onChange={setNotificationText}
            />
          </div>
        )}

        <SettingRow
          title={t("playback.allowExplicit")}
          subtitle={t("playback.allowExplicitHint")}
        >
          <button onClick={() => onContentToggle("explicit", allowExplicit)}>
            <Toggle on={allowExplicit} />
          </button>
        </SettingRow>

        <SettingRow
          title={t("playback.allowAi")}
          subtitle={t("playback.allowAiHint")}
        >
          <button onClick={() => onContentToggle("ai", allowAi)}>
            <Toggle on={allowAi} />
          </button>
        </SettingRow>
      </div>

      {pendingOff && (
        <ContentOffDialog
          kind={pendingOff}
          onCancel={() => setPendingOff(null)}
          onConfirm={() => applyOff(pendingOff)}
        />
      )}
    </div>
  );
}
