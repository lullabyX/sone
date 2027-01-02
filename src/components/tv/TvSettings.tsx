import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { ParseKeys } from "i18next";
import { useAtom, useAtomValue, useSetAtom, useStore } from "jotai";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { Check, LogOut, SlidersHorizontal } from "lucide-react";
import {
  allowAiAtom,
  allowExplicitAtom,
  autoplayAtom,
  bitPerfectAtom,
  currentTrackAtom,
  exclusiveDeviceAtom,
  exclusiveModeAtom,
  releaseOnPauseAtom,
  gaplessAtom,
  manualQueueAtom,
  maxQualityAtom,
  queueAtom,
  volumeNormalizationAtom,
} from "../../atoms/playback";
import { themeAtom } from "../../atoms/theme";
import { videoCoversAtom } from "../../atoms/ui";
import {
  tvLyricsAtom,
  tvModeAtom,
  tvOverscanAtom,
  tvTextSizeAtom,
  tvVolumeOnTvAtom,
} from "../../atoms/tv";
import { useToast } from "../../contexts/ToastContext";
import { usePlaybackActions } from "../../hooks/usePlaybackActions";
import { useAuth } from "../../hooks/useAuth";
import { useLanguagePicker } from "../../hooks/useLanguagePicker";
import { resetPlaybackForContentChange } from "../../lib/playbackReset";
import { focusElement } from "../../lib/spatialNav";
import { PRESET_THEMES } from "../../lib/theme";
import { TvAboutSection } from "./TvAbout";
import { TvEqualizerRows } from "./TvEqualizerRows";
import { confirmMenu } from "./tvMenu";
import { useTvInitialFocus, useTvNav } from "./TvNavContext";
import { TvSettingsRow, TvSettingsSection } from "./TvSettingsParts";
import TvMarginCalibration, { formatTvOverscan } from "./TvMarginCalibration";

const QUALITY_TIERS: {
  id: string;
  label: string;
  specKey: ParseKeys<["tv", "settings"]>;
}[] = [
  { id: "HIGH", label: "High", specKey: "settings:quality.high" },
  { id: "LOSSLESS", label: "Lossless", specKey: "settings:quality.lossless" },
  {
    id: "HI_RES_LOSSLESS",
    label: "Hi-Res Lossless",
    specKey: "settings:quality.hiRes",
  },
];

/**
 * Settings that matter on a TV, driven by the remote: audio quality and
 * output, playback behaviour, theme and TV options. Everything else (account
 * services, network, window chrome) sits behind "More settings", which opens
 * the desktop settings sheet.
 */
export default function TvSettings() {
  const { t } = useTranslation(["tv", "common", "settings"]);
  const nav = useTvNav();
  const store = useStore();
  const { showToast } = useToast();
  const { setBitPerfect, setVolume } = usePlaybackActions();
  const [maxQuality, setMaxQuality] = useAtom(maxQualityAtom);
  const [autoplay, setAutoplay] = useAtom(autoplayAtom);
  const [gapless, setGapless] = useAtom(gaplessAtom);
  const [releaseOnPause, setReleaseOnPause] = useAtom(releaseOnPauseAtom);
  const [normalize, setNormalize] = useAtom(volumeNormalizationAtom);
  const [videoCovers, setVideoCovers] = useAtom(videoCoversAtom);
  const [allowExplicit, setAllowExplicit] = useAtom(allowExplicitAtom);
  const [allowAi, setAllowAi] = useAtom(allowAiAtom);
  const [exclusive, setExclusive] = useAtom(exclusiveModeAtom);
  const [device, setDevice] = useAtom(exclusiveDeviceAtom);
  const bitPerfect = useAtomValue(bitPerfectAtom);
  const [theme, setTheme] = useAtom(themeAtom);
  const [lyricsOn, setLyricsOn] = useAtom(tvLyricsAtom);
  const overscan = useAtomValue(tvOverscanAtom);
  const [calibrating, setCalibrating] = useState(false);
  const [volumeOnTv, setVolumeOnTv] = useAtom(tvVolumeOnTvAtom);
  const [textSize, setTextSize] = useAtom(tvTextSizeAtom);
  const setTvMode = useSetAtom(tvModeAtom);
  const { userName, logout } = useAuth();
  const language = useLanguagePicker();
  const [gaplessSupported, setGaplessSupported] = useState(false);
  const [devices, setDevices] = useState<{ id: string; name: string }[] | null>(
    null,
  );
  const [reload, setReload] = useState(0);
  const deviceListRef = useRef<HTMLDivElement>(null);
  const focusFoundDevice = useRef(false);

  useTvInitialFocus(true);

  useEffect(() => {
    invoke<boolean>("get_gapless_supported")
      .then(setGaplessSupported)
      .catch(() => {});
  }, []);

  // Same as the desktop user menu: list devices while exclusive output is
  // on, and pick the first one when none is chosen yet. The list SONE
  // already has shows first, then a fresh look: an output can appear after
  // SONE has started. The look-again goes straight to the fresh look.
  useEffect(() => {
    if (!exclusive) return;
    let stale = false;
    const show = (list: { id: string; name: string }[]) => {
      if (stale) return;
      setDevices(list);
      if (!store.get(exclusiveDeviceAtom) && list.length > 0) {
        setDevice(list[0].id);
        invoke("set_exclusive_device", { device: list[0].id }).catch(() => {});
      }
    };
    const list = (args?: { refresh: true }) =>
      invoke<{ id: string; name: string }[]>("list_audio_devices", args);
    const fresh = () => list({ refresh: true }).then(show);
    (reload > 0 ? fresh() : list().then(show).then(fresh)).catch(() => {
      if (!stale) setDevices((known) => known ?? []);
    });
    return () => {
      stale = true;
    };
  }, [exclusive, store, setDevice, reload]);

  // "No output devices found" goes away when a look-again finds one: focus
  // the first device instead of leaving focus nowhere. In the same commit,
  // before a frame-later check (the screen's first focus) can take the
  // emptied focus elsewhere.
  useLayoutEffect(() => {
    if (!focusFoundDevice.current || !devices) return;
    focusFoundDevice.current = false;
    if (devices.length === 0) return;
    const row = deviceListRef.current?.querySelector<HTMLElement>(
      "[data-tv-focusable]",
    );
    const active = document.activeElement;
    if (row && (!active || active === document.body)) focusElement(row);
  }, [devices]);

  const gaplessDisabled = !gaplessSupported && !exclusive && !bitPerfect;

  // As on the desktop: turning a content type off clears the queue, so it is
  // confirmed first when something is playing or queued.
  const applyContentOff = (which: "explicit" | "ai") => {
    if (which === "explicit") setAllowExplicit(false);
    else setAllowAi(false);
    resetPlaybackForContentChange(store);
  };
  const onContentToggle = (which: "explicit" | "ai", on: boolean) => {
    if (!on) {
      if (which === "explicit") setAllowExplicit(true);
      else setAllowAi(true);
      return;
    }
    const hasPlayback =
      !!store.get(currentTrackAtom) ||
      store.get(queueAtom).length > 0 ||
      store.get(manualQueueAtom).length > 0;
    if (!hasPlayback) {
      applyContentOff(which);
      return;
    }
    nav.openMenu(
      confirmMenu({
        title:
          which === "ai"
            ? t("settings:contentOff.aiTitle")
            : t("settings:contentOff.explicitTitle"),
        subtitle: t("settings:contentOff.message"),
        confirmLabel: t("settings:contentOff.confirm"),
        onConfirm: () => applyContentOff(which),
      }),
    );
  };

  return (
    <div className="max-w-[44rem] px-[2rem] pt-[2.5rem] pb-[3rem]">
      <h1 className="text-[2rem] font-extrabold text-th-text-primary px-[1rem] mb-[1.5rem]">
        {t("common:settings")}
      </h1>

      <TvSettingsSection title={t("settings:quality.title")}>
        {QUALITY_TIERS.map((tier, i) => (
          <TvSettingsRow
            key={tier.id}
            title={tier.label}
            subtitle={t(tier.specKey)}
            checked={maxQuality === tier.id}
            autoFocus={i === 0}
            onSelect={() => {
              setMaxQuality(tier.id);
              invoke("set_max_quality", { quality: tier.id }).catch(() => {});
            }}
          />
        ))}
      </TvSettingsSection>

      <TvSettingsSection title={t("settings.output")}>
        <TvSettingsRow
          title={t("common:output.exclusive")}
          subtitle={t("settings.exclusiveHint")}
          toggle={exclusive}
          onSelect={() => {
            const next = !exclusive;
            setExclusive(next);
            if (!next && bitPerfect) setBitPerfect(false);
            invoke("set_exclusive_mode", { enabled: next }).catch(() => {});
            showToast(
              next
                ? t("common:output.exclusiveOn")
                : t("common:output.exclusiveOff"),
            );
          }}
        />
        {exclusive && devices?.length === 0 && (
          <TvSettingsRow
            title={t("settings.noDevices")}
            subtitle={t("settings.noDevicesHint")}
            onSelect={() => {
              focusFoundDevice.current = true;
              setReload((n) => n + 1);
            }}
          />
        )}
        {exclusive && (
          <div ref={deviceListRef} className="contents">
            {devices?.map((d) => (
              <TvSettingsRow
                key={d.id}
                title={d.name}
                subtitle={t("settings.outputDevice")}
                checked={device === d.id}
                onSelect={() => {
                  // Setting it again would drop the prepared next track.
                  if (d.id === device) return;
                  setDevice(d.id);
                  invoke("set_exclusive_device", { device: d.id }).catch(
                    () => {},
                  );
                }}
              />
            ))}
          </div>
        )}
        {exclusive && (
          <TvSettingsRow
            title={t("common:output.bitPerfect")}
            subtitle={t("settings.bitPerfectHint")}
            toggle={bitPerfect}
            onSelect={() => {
              const next = !bitPerfect;
              setBitPerfect(next);
              showToast(
                next
                  ? t("common:output.bitPerfectOn")
                  : t("common:output.bitPerfectOff"),
              );
            }}
          />
        )}
        <TvEqualizerRows />
      </TvSettingsSection>

      <TvSettingsSection title={t("settings:tabs.playback")}>
        <TvSettingsRow
          title={t("settings:playback.autoplay")}
          subtitle={t("settings:playback.autoplayHint")}
          toggle={autoplay}
          onSelect={() => setAutoplay(!autoplay)}
        />
        <TvSettingsRow
          title={t("settings:playback.gapless")}
          subtitle={
            gaplessDisabled
              ? t("settings:playback.gaplessUnsupported")
              : t("settings:playback.gaplessHint")
          }
          toggle={gapless && !gaplessDisabled}
          disabled={gaplessDisabled}
          onSelect={() => {
            const next = !gapless;
            setGapless(next);
            invoke("set_gapless", { enabled: next }).catch(() => {});
          }}
        />
        <TvSettingsRow
          title={t("settings:playback.releaseOnPause")}
          subtitle={t("settings:playback.releaseOnPauseHint")}
          toggle={releaseOnPause}
          onSelect={() => setReleaseOnPause(!releaseOnPause)}
        />
        <TvSettingsRow
          title={t("settings:playback.normalize")}
          subtitle={
            bitPerfect
              ? t("settings:playback.normalizeOff")
              : t("settings:playback.normalizeHint")
          }
          toggle={normalize}
          disabled={bitPerfect}
          onSelect={() => {
            const next = !normalize;
            setNormalize(next);
            invoke("set_volume_normalization", { enabled: next }).catch(
              () => {},
            );
          }}
        />
        <TvSettingsRow
          title={t("settings:playback.animatedCovers")}
          subtitle={t("settings:playback.animatedCoversHint")}
          toggle={videoCovers}
          onSelect={() => setVideoCovers(!videoCovers)}
        />
      </TvSettingsSection>

      <TvSettingsSection title={t("settings.content")}>
        <TvSettingsRow
          title={t("settings:playback.allowExplicit")}
          subtitle={t("settings:playback.allowExplicitHint")}
          toggle={allowExplicit}
          onSelect={() => onContentToggle("explicit", allowExplicit)}
        />
        <TvSettingsRow
          title={t("settings:playback.allowAi")}
          subtitle={t("settings:playback.allowAiHint")}
          toggle={allowAi}
          onSelect={() => onContentToggle("ai", allowAi)}
        />
      </TvSettingsSection>

      <TvSettingsSection title={t("settings.theme")}>
        <div
          data-tv-remember
          className="grid grid-cols-5 gap-[0.8rem] px-[0.5rem] py-[0.4rem]"
        >
          {PRESET_THEMES.map((preset) => {
            const active =
              theme.accent === preset.accent && theme.bgBase === preset.bgBase;
            return (
              <button
                key={preset.name}
                data-tv-focusable
                onClick={() => setTheme(preset)}
                className="tv-card text-left"
              >
                <span
                  className="tv-card-art relative flex items-center justify-center aspect-[4/3] rounded-[0.6rem] border border-th-border-subtle"
                  style={{ background: preset.bgBase }}
                >
                  <span
                    className="w-[1.8rem] h-[1.8rem] rounded-full"
                    style={{ background: preset.accent }}
                  />
                  {active && (
                    <Check
                      className="absolute top-[0.4rem] right-[0.4rem] w-[1rem] h-[1rem]"
                      style={{ color: preset.accent }}
                    />
                  )}
                </span>
                <span
                  className={`block mt-[0.4rem] text-[0.75rem] font-semibold truncate ${
                    active ? "text-th-accent" : "text-th-text-secondary"
                  }`}
                >
                  {preset.name}
                </span>
              </button>
            );
          })}
        </div>
      </TvSettingsSection>

      {language.options.length > 0 && (
        <TvSettingsSection title={t("settings:language.title")}>
          <TvSettingsRow
            title={t("settings:language.appLanguage")}
            value={
              <span className="text-[0.8rem] text-th-text-muted">
                {
                  language.options.find((o) => o.pref === language.selected)
                    ?.name
                }
              </span>
            }
            onSelect={() =>
              nav.openMenu({
                title: t("settings:language.appLanguage"),
                items: language.options.map(({ pref, name }) => ({
                  label: name,
                  checked: language.selected === pref,
                  onSelect: () => language.choose(pref),
                })),
              })
            }
          />
        </TvSettingsSection>
      )}

      <TvSettingsSection title={t("common:tvMode")}>
        <TvSettingsRow
          title={t("settings.showLyrics")}
          subtitle={t("settings.showLyricsHint")}
          toggle={lyricsOn}
          onSelect={() => setLyricsOn(!lyricsOn)}
        />
        <TvSettingsRow
          title={t("settings.textSize")}
          subtitle={t("settings.textSizeHint")}
          value={
            <span className="text-[0.8rem] text-th-text-muted">
              {textSize === "large"
                ? t("settings.textLarge")
                : t("settings.textNormal")}
            </span>
          }
          onSelect={() =>
            setTextSize(textSize === "large" ? "normal" : "large")
          }
        />
        <TvSettingsRow
          title={t("screenMargin.title")}
          subtitle={t("screenMargin.hint")}
          value={
            <span className="text-[0.8rem] text-th-text-muted">
              {formatTvOverscan(overscan)}
            </span>
          }
          onSelect={() => setCalibrating(true)}
        />
        {calibrating && (
          <TvMarginCalibration onClose={() => setCalibrating(false)} />
        )}
        <TvSettingsRow
          title={t("common:volume")}
          subtitle={t("settings.volumeHint")}
          value={
            <span className="text-[0.8rem] text-th-text-muted">
              {volumeOnTv ? t("settings.volumeOnTv") : "SONE"}
            </span>
          }
          onSelect={() => {
            const on = !volumeOnTv;
            setVolumeOnTv(on);
            if (!on) return;
            // Full level, so the TV's volume has the whole range. Under
            // bit-perfect output it already is.
            if (!bitPerfect) void setVolume(1);
            showToast(t("settings.volumeSetToTv"));
          }}
        />
        <TvSettingsRow
          title={t("settings.more")}
          subtitle={t("settings.moreHint")}
          value={
            <SlidersHorizontal className="w-[1.1rem] h-[1.1rem] text-th-text-muted" />
          }
          onSelect={() => nav.openMoreSettings()}
        />
        <TvSettingsRow
          title={t("exitTvMode")}
          subtitle={t("settings.exitHint")}
          value={
            <LogOut className="w-[1.1rem] h-[1.1rem] text-th-text-muted" />
          }
          onSelect={() => setTvMode(false)}
        />
      </TvSettingsSection>

      <TvSettingsSection title={t("common:account")}>
        <TvSettingsRow
          title={t("settings.profile")}
          subtitle={t("settings.profileHint")}
          onSelect={() => nav.push({ type: "profile" })}
        />
        <TvSettingsRow
          title={
            userName
              ? t("settings.signedInAs", {
                  name:
                    userName === "TIDAL User"
                      ? t("common:tidalUser")
                      : userName,
                })
              : t("settings.signedIn")
          }
          subtitle={t("settings.logOutHint")}
          value={
            <LogOut className="w-[1.1rem] h-[1.1rem] text-th-text-muted" />
          }
          onSelect={() =>
            nav.openMenu(
              confirmMenu({
                title: t("settings.logOutTitle"),
                subtitle: t("settings.logOutMessage"),
                confirmLabel: t("common:logOut"),
                icon: LogOut,
                onConfirm: () => logout(),
              }),
            )
          }
        />
      </TvSettingsSection>

      <TvAboutSection />
    </div>
  );
}
