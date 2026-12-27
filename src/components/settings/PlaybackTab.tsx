import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useAtom, useAtomValue, useStore } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import {
  autoplayAtom,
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
import QualityPicker from "./QualityPicker";
import ContentOffDialog, { type ContentKind } from "./ContentOffDialog";

const DAC_DELAYS_MS = [0, 500, 1000, 2000];

export default function PlaybackTab() {
  const { t, i18n } = useTranslation("settings");
  const milliseconds = new Intl.NumberFormat(i18n.language, {
    style: "unit",
    unit: "millisecond",
  });
  const [autoplay, setAutoplay] = useAtom(autoplayAtom);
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
  const [dacDelay, setDacDelay] = useState(0);
  const store = useStore();

  useEffect(() => {
    invoke<number>("get_dac_start_delay")
      .then((ms) => setDacDelay(ms ?? 0))
      .catch(() => {});
  }, []);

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

        {(exclusiveMode || bitPerfect) && (
          <SettingRow
            title={t("playback.dacDelay")}
            subtitle={t("playback.dacDelayHint")}
          >
            <div className="flex gap-1">
              {DAC_DELAYS_MS.map((ms) => (
                <button
                  key={ms}
                  aria-pressed={ms === dacDelay}
                  onClick={() => {
                    setDacDelay(ms);
                    invoke("set_dac_start_delay", { ms }).catch(() => {});
                  }}
                  className={`px-2 py-1 rounded-md text-[12px] tabular-nums ${
                    ms === dacDelay
                      ? "bg-th-accent text-th-on-accent"
                      : "text-th-text-secondary hover:bg-th-hl-faint"
                  }`}
                >
                  {milliseconds.format(ms)}
                </button>
              ))}
            </div>
          </SettingRow>
        )}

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
