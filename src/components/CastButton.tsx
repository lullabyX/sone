import { memo, useCallback, useEffect, useRef, useState } from "react";
import { useAtom, useAtomValue } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { useTranslation } from "react-i18next";
import { Cast, Check, Laptop, Loader2, MonitorSpeaker } from "lucide-react";
import {
  castDevicesAtom,
  castTargetAtom,
  type CastDevice,
} from "../atoms/cast";
import { currentVideoAtom } from "../atoms/video";
import { useCastSwitch } from "../hooks/useCastEvents";
import { useContextMenu } from "../hooks/useContextMenu";
import { CAST_HELP_URL } from "../lib/projectLinks";
import MenuPortal from "./MenuPortal";

const rowClass =
  "w-full flex items-center gap-3 px-4 py-2.5 hover:bg-th-hl-faint transition-colors text-left text-[14px] disabled:opacity-60";

function PickerRow({
  icon: Icon,
  label,
  detail,
  active,
  busy,
  disabled,
  onSelect,
}: {
  icon: typeof Laptop;
  label: string;
  detail?: string | null;
  active: boolean;
  busy: boolean;
  disabled: boolean;
  onSelect: () => void;
}) {
  return (
    <button
      className={`${rowClass} ${
        active
          ? "text-th-accent"
          : "text-th-text-secondary hover:text-th-text-primary"
      }`}
      onClick={onSelect}
      disabled={disabled}
    >
      <Icon
        size={18}
        className={`shrink-0 ${active ? "" : "text-th-text-muted"}`}
      />
      <span className="flex-1 min-w-0">
        <span className="block truncate">{label}</span>
        {detail && (
          <span className="block truncate text-[12px] text-th-text-faint">
            {detail}
          </span>
        )}
      </span>
      {busy ? (
        <Loader2 size={16} className="shrink-0 animate-spin" />
      ) : (
        active && <Check size={16} className="shrink-0" />
      )}
    </button>
  );
}

function CastPicker({
  anchorRef,
  onClose,
}: {
  anchorRef: React.RefObject<HTMLButtonElement | null>;
  onClose: () => void;
}) {
  const { t } = useTranslation("player");
  const [devices, setDevices] = useAtom(castDevicesAtom);
  const target = useAtomValue(castTargetAtom);
  const videoPlaying = !!useAtomValue(currentVideoAtom);
  const { castTo } = useCastSwitch();
  const [scanning, setScanning] = useState(false);
  // undefined = no switch in flight; null = this computer.
  const [switchingTo, setSwitchingTo] = useState<string | null | undefined>();
  const { menuRef, style } = useContextMenu({ anchorRef, onClose });

  const scan = useCallback(async () => {
    setScanning(true);
    try {
      setDevices(await invoke<CastDevice[]>("cast_discover"));
    } catch (e) {
      console.error("Failed to look for cast devices:", e);
    } finally {
      setScanning(false);
    }
  }, [setDevices]);

  useEffect(() => {
    void scan();
  }, [scan]);

  const select = async (device: CastDevice | null) => {
    setSwitchingTo(device?.id ?? null);
    try {
      await castTo(device);
    } finally {
      setSwitchingTo(undefined);
    }
    onClose();
  };

  // The current device stays listed even when a scan misses it.
  const listed =
    target && !devices.some((d) => d.id === target.id)
      ? [target, ...devices]
      : devices;
  const switching = switchingTo !== undefined;

  return (
    <MenuPortal>
      <div
        ref={menuRef}
        className="z-[9999] w-[260px] bg-th-surface rounded-xl border border-th-border-popover shadow-2xl shadow-black/60 overflow-hidden flex flex-col py-1"
        style={style}
        onClick={(e) => e.stopPropagation()}
        onContextMenu={(e) => e.stopPropagation()}
      >
        <div className="flex items-center gap-2 px-4 pt-2 pb-1 text-[12px] font-semibold text-th-text-muted">
          {t("cast.playOn")}
          <span className="text-[10px] font-bold text-th-accent bg-th-accent/12 border border-th-accent/35 rounded-full px-2 py-px">
            {t("cast.beta")}
          </span>
        </div>
        <PickerRow
          icon={Laptop}
          label={t("cast.thisComputer")}
          active={!target}
          busy={switchingTo === null}
          disabled={switching}
          onSelect={() => void select(null)}
        />
        {listed.map((device) => (
          <PickerRow
            key={device.id}
            icon={MonitorSpeaker}
            label={device.name}
            detail={videoPlaying ? t("cast.videoPlaying") : device.model}
            active={target?.id === device.id}
            busy={switchingTo === device.id}
            disabled={switching || videoPlaying}
            onSelect={() => void select(device)}
          />
        ))}
        {scanning ? (
          <div className="flex items-center gap-3 px-4 py-2.5 text-[13px] text-th-text-muted">
            <Loader2 size={18} className="shrink-0 animate-spin" />
            <span>{t("cast.looking")}</span>
          </div>
        ) : (
          listed.length === 0 && (
            <div className="px-4 py-2.5 text-[13px]">
              <div className="flex items-center justify-between gap-3">
                <span className="text-th-text-muted">{t("cast.none")}</span>
                <button
                  className="text-th-accent hover:underline"
                  onClick={() => void scan()}
                >
                  {t("cast.scanAgain")}
                </button>
              </div>
              <p className="mt-1 text-[12px] text-th-text-faint">
                <span>{t("cast.notFoundHint")}</span>{" "}
                <button
                  className="text-th-accent hover:underline"
                  onClick={() => void openUrl(CAST_HELP_URL).catch(() => {})}
                >
                  {t("cast.help")}
                </button>
              </p>
            </div>
          )
        )}
      </div>
    </MenuPortal>
  );
}

const CastButton = memo(function CastButton() {
  const { t } = useTranslation("player");
  const target = useAtomValue(castTargetAtom);
  const [open, setOpen] = useState(false);
  const anchorRef = useRef<HTMLButtonElement>(null);
  const close = useCallback(() => setOpen(false), []);

  return (
    <>
      <button
        ref={anchorRef}
        onClick={() => setOpen((o) => !o)}
        className={`${
          target
            ? "text-th-accent"
            : "text-th-text-faint hover:text-th-text-primary"
        } transition-colors duration-150`}
        aria-label={t("cast.playOn")}
        title={
          target
            ? t("cast.playingOn", { device: target.name })
            : t("cast.playOn")
        }
      >
        <Cast size={16} strokeWidth={2} />
      </button>
      {open && <CastPicker anchorRef={anchorRef} onClose={close} />}
    </>
  );
});

export default CastButton;
