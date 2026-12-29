import { CircleHelp, Laptop, MonitorSpeaker, RefreshCw } from "lucide-react";
import type { CastDevice } from "../../atoms/cast";
import i18n from "../../i18n";
import { CAST_HELP_URL } from "../../lib/projectLinks";
import { linkMenu, type TvMenuItem, type TvMenuSpec } from "./tvMenu";

export interface TvCastMenuState {
  devices: CastDevice[];
  target: CastDevice | null;
  scanning: boolean;
  videoPlaying: boolean;
}

export interface TvCastMenuActions {
  castTo: (device: CastDevice | null) => void | Promise<void>;
  rescan: () => void;
}

/** What a device needs to be found, and the full help as a QR code: a TV
 *  can't open a browser. */
function castHelpMenu(): TvMenuSpec {
  return {
    ...linkMenu(CAST_HELP_URL, i18n.t("player:cast.helpTitle")),
    items: [
      {
        label: i18n.t("player:cast.helpNetwork"),
        multiline: true,
        info: true,
      },
      {
        label: i18n.t("player:cast.helpFirewall"),
        multiline: true,
        info: true,
      },
      { label: CAST_HELP_URL, multiline: true },
    ],
  };
}

/** The "Play on" menu: this computer first, then every device found. */
export function castMenu(
  { devices, target, scanning, videoPlaying }: TvCastMenuState,
  { castTo, rescan }: TvCastMenuActions,
): TvMenuSpec {
  // The current device stays listed even when a scan misses it.
  const listed =
    target && !devices.some((d) => d.id === target.id)
      ? [target, ...devices]
      : devices;

  const items: TvMenuItem[] = [
    {
      label: i18n.t("player:cast.thisComputer"),
      icon: Laptop,
      checked: !target,
      onSelect: target ? () => castTo(null) : undefined,
      info: !target,
    },
    ...listed.map(
      (device): TvMenuItem => ({
        label: device.name,
        icon: MonitorSpeaker,
        checked: target?.id === device.id,
        detail: videoPlaying
          ? i18n.t("player:cast.videoPlaying")
          : (device.model ?? undefined),
        onSelect:
          videoPlaying || target?.id === device.id
            ? undefined
            : () => castTo(device),
        info: target?.id === device.id,
      }),
    ),
  ];

  if (scanning) {
    items.push({ label: i18n.t("player:cast.looking"), info: true });
  } else {
    if (listed.length === 0)
      items.push({
        label: i18n.t("player:cast.none"),
        detail: i18n.t("player:cast.notFoundHint"),
        info: true,
      });
    items.push({
      label: i18n.t("player:cast.scanAgain"),
      icon: RefreshCw,
      onSelect: rescan,
    });
    if (listed.length === 0)
      items.push({
        label: i18n.t("player:cast.help"),
        icon: CircleHelp,
        submenu: castHelpMenu,
      });
  }

  return {
    title: `${i18n.t("player:cast.playOn")} · ${i18n.t("player:cast.beta")}`,
    subtitle: target
      ? i18n.t("player:cast.playingOn", { device: target.name })
      : i18n.t("player:cast.playingHere"),
    items,
  };
}
