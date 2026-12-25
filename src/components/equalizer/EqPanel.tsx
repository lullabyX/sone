import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type RefObject,
} from "react";
import { useTranslation } from "react-i18next";
import { useAtom, useAtomValue, useSetAtom } from "jotai";
import type { FoundModel, OutputView, Preset } from "../../api/equalizer";
import { castTargetAtom } from "../../atoms/cast";
import { eqWindowAtom } from "../../atoms/equalizer";
import { useEqualizer } from "../../hooks/useEqualizer";
import { useEscapeDismiss } from "../../hooks/useEscapeDismiss";
import { DISMISS_PRIORITY } from "../../lib/dismissStack";
import BitPerfectNotice from "./BitPerfectNotice";
import CastingNote from "./CastingNote";
import EqEditor from "./EqEditor";
import {
  clickWithoutFocus,
  isFocusByKeyboard,
  keepSpaceOnButtons,
  useKeptFocus,
} from "./focus";
import MainView, { Heading, type EqView } from "./MainView";
import { outputName } from "./eqText";
import PasteView from "./PasteView";
import PresetPicker from "./PresetPicker";
import QuestionView from "./QuestionView";
import SubView from "./SubView";
import { useClosedByLayers } from "./useClosedByLayers";
import { useFreshState } from "./useFreshState";
import { useHeadphoneSearch } from "./useHeadphoneSearch";
import { usePicking } from "./usePicking";
import VersionsView from "./VersionsView";

/** A click there leaves the panel open. It is part of the player bar itself. */
const STAYS_OPEN = ".player-bar, .sone-toasts, [data-menu-portal]";

/** The output is usually known before that, so nothing flashes. */
const WAIT_FOR_OUTPUT_MS = 300;

/** What can be opened from the main view. Its controls show only for these. */
const READY: readonly (EqView | "editor")[] = ["change", "versions", "editor"];

/** A view other than the main one. */
interface Opened {
  /** Another one for each time a view is opened. */
  step: number;
  view: Exclude<EqView, "main">;
  /** What it was opened for, as last seen. SONE can play elsewhere by now. */
  output: OutputView;
  /** The headphones whose versions are shown. */
  preset: Preset | null;
  /** The headphones to ask about. */
  model: FoundModel | null;
}

interface EqPanelProps {
  /** Gets the focus back. */
  buttonRef: RefObject<HTMLButtonElement | null>;
}

export default function EqPanel({ buttonRef }: EqPanelProps) {
  const [eqWindow, setEqWindow] = useAtom(eqWindowAtom);
  const close = useCallback(() => setEqWindow("closed"), [setEqWindow]);
  // TV mode has no player bar, and the panel shouldn't be open after it.
  useEffect(() => close, [close]);
  const toPanel = useCallback(() => setEqWindow("panel"), [setEqWindow]);
  const [lastWindow, setLastWindow] = useState(eqWindow);
  const [isBack, setIsBack] = useState(false);
  if (eqWindow !== lastWindow) {
    setLastWindow(eqWindow);
    setIsBack(lastWindow === "editor");
  }
  if (eqWindow === "editor")
    return <EqEditor onBack={toPanel} onClose={close} />;
  return eqWindow === "panel" ? (
    <OpenPanel buttonRef={buttonRef} isBack={isBack} onClose={close} />
  ) : null;
}

function useHasWaited(ms: number): boolean {
  const [hasWaited, setHasWaited] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setHasWaited(true), ms);
    return () => clearTimeout(timer);
  }, [ms]);
  return hasWaited;
}

interface OpenPanelProps extends EqPanelProps {
  /** Coming back from the editor. */
  isBack: boolean;
  onClose: () => void;
}

function OpenPanel({ buttonRef, isBack, onClose }: OpenPanelProps) {
  const { t } = useTranslation(["player", "errors"]);
  const { state } = useEqualizer();
  const setEqWindow = useSetAtom(eqWindowAtom);
  const panelRef = useRef<HTMLDivElement>(null);
  const hasWaited = useHasWaited(WAIT_FOR_OUTPUT_MS);
  const [opened, setOpened] = useState<Opened | null>(null);
  /** The view left last, until something other than its button is focused. */
  const leftRef = useRef<EqView | "editor" | null>(isBack ? "editor" : null);
  const stepRef = useRef(0);
  const open = (next: Omit<Opened, "step">) =>
    setOpened({ ...next, step: ++stepRef.current });
  const search = useHeadphoneSearch();
  // A download can end when its click is long past, and someone is looking for
  // something else.
  const place = `${opened?.step ?? 0} ${search.query}`;
  const placeRef = useRef(place);
  useLayoutEffect(() => {
    placeRef.current = place;
  });
  const isStillHere = () => placeRef.current === place;
  const picking = usePicking();
  useFreshState();

  const casting = useAtomValue(castTargetAtom) !== null;
  // Casting, bit-perfect isn't used either.
  const isBitPerfect = !casting && state?.status === "bitPerfect";
  const isKnown = !!state && state.current.key !== "";
  const isShown =
    isBitPerfect || isKnown || hasWaited || !!opened || !!state?.current.name;

  const seen =
    opened &&
    state &&
    [state.current, state.next].find((o) => o?.key === opened.output.key);
  if (seen && seen !== opened.output) setOpened({ ...opened, output: seen });

  const toMain = () => {
    leftRef.current = opened?.view === "versions" ? "versions" : "change";
    search.type("");
    setOpened(null);
  };
  const back = () => {
    if (opened?.view === "question" || opened?.view === "paste")
      open({ ...opened, view: "change" });
    else toMain();
  };
  const done = () => {
    if (isStillHere()) toMain();
  };

  useEscapeDismiss(
    true,
    () => {
      if (opened && !isBitPerfect) return back();
      if (
        isFocusByKeyboard() &&
        panelRef.current?.contains(document.activeElement)
      )
        buttonRef.current?.focus();
      onClose();
    },
    DISMISS_PRIORITY.equalizer,
  );

  useEffect(() => {
    const onMouseDown = (e: MouseEvent) => {
      if (!(e.target as Element).closest(STAYS_OPEN)) onClose();
    };
    document.addEventListener("mousedown", onMouseDown);
    return () => document.removeEventListener("mousedown", onMouseDown);
  }, [onClose]);
  useClosedByLayers(onClose);

  // A mouse click never focuses the button, so it was the keyboard.
  useLayoutEffect(() => {
    if (!isShown || document.activeElement !== buttonRef.current) return;
    const panel = panelRef.current;
    (panel?.querySelector<HTMLElement>("button") ?? panel)?.focus();
  }, [isShown, buttonRef]);

  const keptFocus = useKeptFocus(
    panelRef,
    () => `[data-opens="${leftRef.current}"], [role="combobox"]`,
    isBack,
  );

  if (!isShown) return null;

  const opener = (to: Exclude<EqView, "main"> | "editor") => {
    if (!READY.includes(to) || !isKnown) return undefined;
    return () => {
      if (to === "editor") setEqWindow("editor");
      else {
        const { current, presets } = state;
        const preset = presets.find((p) => p.id === current.preset) ?? null;
        open({ view: to, output: current, preset, model: null });
      }
    };
  };

  const pickModel = async (output: string, modelId: string) => {
    const result = await picking.pickModel(output, modelId);
    if (!result || !opened || !isStillHere()) return;
    if (result === "used") toMain();
    else open({ ...opened, view: "question", model: result });
  };
  const pickVersion = async (output: string, versionId: string) => {
    if (await picking.pickVersion(output, versionId, false)) done();
  };

  const subView = () => {
    if (!opened || !state) return null;
    const { view, output, preset, model } = opened;
    const { current, presets, delayMs, canHold, quieterDb } = state;
    const hasMoved = current.key !== "" && current.key !== output.key;
    const title = {
      change: presets.length
        ? t("equalizer.choosePreset")
        : t("equalizer.chooseHeadphones"),
      question: t("equalizer.question.title"),
      paste: t("equalizer.paste.title"),
      versions: t("equalizer.otherVersions"),
    }[view];
    return (
      <SubView
        title={title}
        output={output}
        movedTo={hasMoved && outputName(current) ? current : null}
        onBack={back}
      >
        {view === "change" && (
          <PresetPicker
            output={output}
            presets={presets}
            search={search}
            picking={picking}
            onPickModel={(id) => void pickModel(output.key, id)}
            onPaste={() => open({ ...opened, view: "paste" })}
            onDone={done}
          />
        )}
        {view === "question" && model && (
          <QuestionView
            found={model}
            picking={picking}
            onPick={(id) => void pickVersion(output.key, id)}
          />
        )}
        {view === "paste" && (
          <PasteView
            output={output.key}
            onUse={picking.supersede}
            onDone={done}
          />
        )}
        {view === "versions" && preset && (
          <VersionsView
            output={output}
            preset={preset}
            hold={{
              delayMs,
              disabled: hasMoved || !canHold,
              isShortGap: !hasMoved && current.on && quieterDb > 0,
            }}
            onTried={(id) => {
              if (isStillHere())
                setOpened(
                  (o) => o && { ...o, output: { ...o.output, preset: id } },
                );
            }}
          />
        )}
      </SubView>
    );
  };

  return (
    <div
      ref={panelRef}
      role="dialog"
      aria-label={t("equalizer.title")}
      tabIndex={-1}
      onMouseDown={clickWithoutFocus}
      onKeyDown={keepSpaceOnButtons}
      onFocus={(e) => {
        keptFocus.onFocus();
        const target = e.target as HTMLElement;
        if (target !== panelRef.current && !target.dataset.opens)
          leftRef.current = null;
      }}
      onBlur={keptFocus.onBlur}
      // The 40px keep the window's own buttons free.
      className="fixed right-4 bottom-[98px] w-[400px] max-w-[calc(100%-32px)] max-h-[calc(100%-98px-40px)] overflow-x-hidden overflow-y-auto custom-scrollbar flex flex-col gap-3 p-4 bg-th-surface rounded-xl border border-th-border-popover shadow-2xl shadow-black/60 outline-none cursor-default animate-fadeIn"
    >
      {isBitPerfect ? (
        <BitPerfectNotice heading={<Heading output={state.current} />} />
      ) : opened ? (
        subView()
      ) : !isKnown ? (
        <>
          <Heading />
          <CastingNote />
          <p className="py-4 text-center text-balance text-[13px] text-th-text-muted">
            {state?.current.name
              ? t("equalizer.notRecognized")
              : t("errors:equalizer.noOutput")}
          </p>
        </>
      ) : (
        <MainView state={state} opener={opener} />
      )}
    </div>
  );
}
