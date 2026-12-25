import { useRef, useState } from "react";
import { useAtomValue, useStore } from "jotai";
import { useTranslation } from "react-i18next";
import { RotateCcw, Trash2 } from "lucide-react";
import type {
  EqState,
  OutputView,
  Preset,
  UndoToken,
} from "../../api/equalizer";
import { castTargetAtom } from "../../atoms/cast";
import { shownEqStateAtom } from "../../atoms/equalizer";
import { bitPerfectAtom } from "../../atoms/playback";
import { currentVideoAtom } from "../../atoms/video";
import { useToast } from "../../contexts/ToastContext";
import { useEqFileProblem } from "../../hooks/useEqFileProblem";
import { useEqShortcut, useToggledMessage } from "../../hooks/useEqShortcut";
import { useEqualizer } from "../../hooks/useEqualizer";
import { outputName, presetDetail, presetName } from "../equalizer/eqText";
import { useFreshState } from "../equalizer/useFreshState";
import { confirmMenu, type TvMenuItem } from "./tvMenu";
import { useTvNav } from "./TvNavContext";
import { TvSettingsRow } from "./TvSettingsParts";

/** False once the focus has left what was pressed. */
const staysOnPressed = () => {
  const pressed = document.activeElement;
  return () => document.activeElement === pressed;
};

/** The one the device list beside these rows shows. */
const outputOf = (state: EqState | null) => state?.next ?? state?.current;

const inUse = ({ presets }: EqState, { preset }: OutputView) =>
  presets.find((p) => p.id === preset) ?? null;

const choosable = ({ presets }: EqState, output: OutputView) =>
  presets.filter((p) => !p.trial || p.id === output.preset);

/** Choosing it replaces moved dots by others: own presets bring their own,
 *  and take them along if nothing replaces them. */
const losesDots = (of: OutputView, used: Preset | null, next: Preset | null) =>
  of.tasteMoved &&
  (next ?? used)?.kind === "own" &&
  of.taste.some((gain, i) => gain !== (next?.taste?.[i] ?? 0));

const startsLater = (state: EqState | null, key: string) =>
  state?.status === "afterTrack" || state?.next?.key === key;

/** The equalizer's switch and presets for the output in use, or the one that
 *  comes with the next track. */
export function TvEqualizerRows() {
  const { t } = useTranslation(["tv", "player", "common"]);
  const nav = useTvNav();
  const store = useStore();
  const { showToast } = useToast();
  const {
    state,
    setOn,
    usePreset: applyPreset,
    resumePreset,
    resetTaste,
    findOutput,
  } = useEqualizer();
  const toggleFirst = useEqShortcut();
  const sayToggled = useToggledMessage();
  const casting = useAtomValue(castTargetAtom) !== null;
  const isSetBitPerfect = useAtomValue(bitPerfectAtom);
  const hasVideo = useAtomValue(currentVideoAtom) !== null;

  const output = outputOf(state);
  const isKnown = !!output?.key;
  // Finding one is left to the first press.
  useFreshState(isKnown);
  useEqFileProblem(true);
  const isUnrecognized = !isKnown && !!(state?.next || output?.name);
  const problem = casting
    ? t("common:output.notUsedCasting")
    : isSetBitPerfect || state?.status === "bitPerfect"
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

  const presses = useRef(0);

  const nameOf = (preset: Preset | null) =>
    preset ? presetName(preset) : t("player:equalizer.choose.none");
  const say = (message: string) => {
    showToast(message, "success", undefined, undefined, "equalizer");
  };
  const fromNextTrack = (message: string) =>
    t("settings.equalizer.fromNextTrack", { message });

  const press = async () => {
    if (!isKnown) return toggleFirst(staysOnPressed());
    const { key } = output;
    if (!(await setOn(key, !isOn))) return;
    if (isOn && state?.next)
      say(fromNextTrack(t("player:equalizer.toggled.off")));
    else sayToggled(isOn ? "off" : "on", startsLater(state, key));
  };

  /** The rows can be about another output by now. This is still for the one
   *  that the menu names, as in the panel. */
  const change = async (
    { key, name }: OutputView,
    act: (key: string) => Promise<UndoToken | true | null>,
    message: (isLater: boolean) => string,
  ) => {
    if (store.get(castTargetAtom)) return sayToggled("casting");
    if (store.get(shownEqStateAtom)?.status === "bitPerfect")
      return sayToggled("bitPerfect");
    if ((await act(key)) === null) return;
    const now = store.get(shownEqStateAtom);
    if (outputOf(now)?.key === key) return say(message(startsLater(now, key)));
    const saved = { output: outputName({ key, name }) };
    const current = now?.current;
    say(
      current?.key && current.key !== key
        ? t("settings.equalizer.savedFor", {
            ...saved,
            current: outputName(current),
          })
        : t("settings.equalizer.saved", saved),
    );
  };

  const openPresets = (opened: EqState, of: OutputView) => {
    const used = inUse(opened, of);
    const presets = choosable(opened, of);
    const says = (message: string) => (isLater: boolean) =>
      isLater ? fromNextTrack(message) : message;
    const choose = (
      preset: Preset | null,
      act = (key: string): Promise<UndoToken | true | null> =>
        applyPreset(key, preset?.id ?? null),
    ) =>
      change(
        of,
        act,
        preset
          ? (isLater) =>
              t(
                isLater
                  ? "settings.equalizer.presetOnAfterTrack"
                  : "settings.equalizer.presetOn",
                { name: nameOf(preset) },
              )
          : says(nameOf(null)),
      );
    /** The one in use, which keeps its dots. Someone who switched the equalizer
     *  off wants to hear it. */
    const resume = async (preset: Preset | null) => {
      const id = preset?.id ?? null;
      const now = store.get(shownEqStateAtom);
      const live = [now?.current, now?.next].find((o) => o?.key === of.key);
      const { on, preset: used } = live ?? of;
      if (used !== id || (preset && !on))
        return choose(
          preset,
          async (key) => (await resumePreset(key, id)) || null,
        );
      // Nothing changes, but a download that waits must not replace it.
      if (!store.get(castTargetAtom) && now?.status !== "bitPerfect")
        await resumePreset(of.key, id);
    };
    // The messages have no Undo on a TV, so what is lost is asked about.
    const pick = (
      preset: Preset | null,
    ): Pick<TvMenuItem, "onSelect" | "submenu"> => {
      if (preset === used) return { onSelect: () => resume(preset) };
      if (!losesDots(of, used, preset))
        return { onSelect: () => choose(preset) };
      return {
        submenu: () =>
          confirmMenu({
            title: t("settings.equalizer.discardTitle"),
            subtitle: t("settings.equalizer.cantUndo"),
            confirmLabel: t("settings.equalizer.discard"),
            icon: Trash2,
            onConfirm: () => choose(preset),
          }),
      };
    };
    const reset: TvMenuItem = {
      label: t("settings.equalizer.reset"),
      icon: RotateCcw,
      submenu: () =>
        confirmMenu({
          title: t("settings.equalizer.resetTitle"),
          subtitle: t("settings.equalizer.cantUndo"),
          confirmLabel: t("settings.equalizer.reset"),
          icon: RotateCcw,
          onConfirm: () =>
            change(of, resetTaste, says(t("player:equalizer.resetDone"))),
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
          ...pick(null),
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
          ...pick(preset),
        })),
      ],
    });
  };

  const open = async () => {
    const mine = ++presses.current;
    const isHere = staysOnPressed();
    const isWanted = () => mine === presses.current && isHere();
    if (!isKnown && !(await findOutput(isWanted))) return;
    const now = store.get(shownEqStateAtom);
    const of = outputOf(now);
    if (now && of?.key && isWanted()) openPresets(now, of);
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
