import { useState } from "react";
import { useAtomValue, useStore } from "jotai";
import { useTranslation } from "react-i18next";
import { RotateCcw } from "lucide-react";
import type {
  EqState,
  OutputView,
  Preset,
  UndoToken,
} from "../../api/equalizer";
import { shownEqStateAtom } from "../../atoms/equalizer";
import { bitPerfectAtom } from "../../atoms/playback";
import { currentVideoAtom } from "../../atoms/video";
import { useToast } from "../../contexts/ToastContext";
import { useEqShortcut, useToggledMessage } from "../../hooks/useEqShortcut";
import { useEqualizer } from "../../hooks/useEqualizer";
import { outputName, presetDetail, presetName } from "../equalizer/eqText";
import { confirmMenu, type TvMenuItem } from "./tvMenu";
import { useTvNav } from "./TvNavContext";
import { TvSettingsRow } from "./TvSettingsParts";

/** The one the device list beside these rows shows. */
const outputOf = (state: EqState | null) => state?.next ?? state?.current;

const inUse = ({ presets }: EqState, { preset }: OutputView) =>
  presets.find((p) => p.id === preset) ?? null;

const choosable = ({ presets }: EqState, output: OutputView) =>
  presets.filter((p) => !p.trial || p.id === output.preset);

const startsLater = (state: EqState | null, key: string) =>
  state?.status === "afterTrack" || state?.next?.key === key;

/** The equalizer's switch and presets for the output in use, or the one that
 *  comes with the next track. */
export function TvEqualizerRows() {
  const { t } = useTranslation(["tv", "player"]);
  const nav = useTvNav();
  const store = useStore();
  const { showToast } = useToast();
  const {
    state,
    setOn,
    usePreset: applyPreset,
    resetTaste,
    findOutput,
  } = useEqualizer();
  const toggleFirst = useEqShortcut();
  const sayToggled = useToggledMessage();
  const isSetBitPerfect = useAtomValue(bitPerfectAtom);
  const hasVideo = useAtomValue(currentVideoAtom) !== null;

  const output = outputOf(state);
  const isKnown = !!output?.key;
  const isUnrecognized = !isKnown && !!(state?.next || output?.name);
  const problem =
    isSetBitPerfect || state?.status === "bitPerfect"
      ? t("player:equalizer.bitPerfect.title")
      : isUnrecognized
        ? t("player:equalizer.notRecognized")
        : null;
  // Until it is known, as a new output has it.
  const isOn = isKnown ? output.on : !isUnrecognized;

  const isEmpty =
    !state ||
    !output ||
    (!choosable(state, output).length && !output.tasteMoved);
  // Once it could be opened it stays so, or the focus would have no place.
  const [canOpen, setCanOpen] = useState(false);
  if (!isEmpty && !canOpen) setCanOpen(true);

  const nameOf = (preset: Preset | null) =>
    preset ? presetName(preset) : t("player:equalizer.choose.none");
  const say = (message: string) => {
    showToast(message, "success", undefined, undefined, "equalizer");
  };

  const press = async () => {
    if (!isKnown) return toggleFirst();
    const { key } = output;
    if (await setOn(key, !isOn))
      sayToggled(isOn ? "off" : "on", startsLater(state, key));
  };

  /** SONE can play elsewhere by now. This is still for the output that the
   *  menu names, as in the panel. */
  const change = async (
    { key, name }: OutputView,
    act: (key: string) => Promise<UndoToken | null>,
    message: (isLater: boolean) => string,
  ) => {
    if (store.get(shownEqStateAtom)?.status === "bitPerfect")
      return sayToggled("bitPerfect");
    if ((await act(key)) === null) return;
    const now = store.get(shownEqStateAtom);
    const current = now && outputName(now.current);
    const hasMoved = ![now?.current.key, now?.next?.key].includes(key);
    say(
      hasMoved && current
        ? t("settings.equalizer.savedFor", {
            output: outputName({ key, name }),
            current,
          })
        : message(startsLater(now, key)),
    );
  };

  const openPresets = (opened: EqState, of: OutputView) => {
    const used = inUse(opened, of);
    const presets = choosable(opened, of);
    const choose = (preset: Preset | null) => () =>
      change(
        of,
        (key) => applyPreset(key, preset?.id ?? null),
        (isLater) =>
          preset
            ? t(
                isLater
                  ? "settings.equalizer.presetOnAfterTrack"
                  : "settings.equalizer.presetOn",
                { name: nameOf(preset) },
              )
            : nameOf(null),
      );
    const reset: TvMenuItem = {
      label: t("settings.equalizer.reset"),
      icon: RotateCcw,
      // The message has no Undo on a TV.
      submenu: () =>
        confirmMenu({
          title: t("settings.equalizer.resetTitle"),
          subtitle: t("settings.equalizer.resetMessage"),
          confirmLabel: t("settings.equalizer.reset"),
          icon: RotateCcw,
          onConfirm: () =>
            change(of, resetTaste, () => t("player:equalizer.resetDone")),
        }),
    };
    nav.openMenu({
      title: t("settings.equalizer.preset"),
      subtitle: outputName(of),
      items: [
        // First, as the list can be long.
        ...(of.tasteMoved ? [reset] : []),
        {
          label: nameOf(null),
          checked: !used,
          autoFocus: !used,
          onSelect: choose(null),
        },
        presets.length > 0
          ? { label: t("player:equalizer.choose.yours"), heading: true }
          : {
              label: t("settings.equalizer.empty"),
              multiline: true,
            },
        ...presets.map((preset) => ({
          id: preset.id,
          label: nameOf(preset),
          detail: presetDetail(preset),
          checked: preset === used,
          autoFocus: preset === used,
          onSelect: choose(preset),
        })),
      ],
    });
  };

  const open = async () => {
    const pressed = document.activeElement;
    if (!isKnown && !(await findOutput())) return;
    const now = store.get(shownEqStateAtom);
    const of = outputOf(now);
    if (now && of?.key && document.activeElement === pressed)
      openPresets(now, of);
  };

  const place = () => {
    if (!state || !output || !isKnown) return null;
    const name = outputName(output);
    if (state.next) return t("player:equalizer.nextOutput", { output: name });
    return isOn && state.status === "afterTrack"
      ? `${name} · ${t("player:equalizer.afterTrack")}`
      : name;
  };
  const presetText = () => {
    if (!state || !output || isEmpty) return t("settings.equalizer.empty");
    const name = nameOf(inUse(state, output));
    const text = output.tasteMoved
      ? t("settings.equalizer.changed", { name })
      : name;
    return state.next ? `${text} · ${outputName(output)}` : text;
  };
  const video = hasVideo ? t("player:equalizer.video") : null;

  return (
    <>
      <TvSettingsRow
        title={t("player:equalizer.title")}
        subtitle={problem ?? [place(), video].filter(Boolean).join(" · ")}
        toggle={isOn}
        disabled={problem !== null}
        onSelect={() => void press()}
      />
      <TvSettingsRow
        title={t("settings.equalizer.preset")}
        subtitle={problem ?? presetText()}
        disabled={problem !== null}
        onSelect={problem !== null || canOpen ? () => void open() : undefined}
      />
    </>
  );
}
