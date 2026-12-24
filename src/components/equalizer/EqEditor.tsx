import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { useTranslation } from "react-i18next";
import { useAtomValue } from "jotai";
import { AlertCircle } from "lucide-react";
import type { Band, EqState, OutputView } from "../../api/equalizer";
import { bandEditAtom } from "../../atoms/equalizer";
import { useElementSize } from "../../hooks/useElementSize";
import { useEqualizer } from "../../hooks/useEqualizer";
import { useEscapeDismiss } from "../../hooks/useEscapeDismiss";
import { DISMISS_PRIORITY } from "../../lib/dismissStack";
import { formatNumber } from "../../lib/localeFormat";
import {
  formatField,
  LIMITS,
  MAX_BANDS,
  newBand,
  type Field,
  type FieldProblem,
} from "./bandFields";
import BandTable from "./BandTable";
import BitPerfectNotice from "./BitPerfectNotice";
import CorrectionGraph from "./CorrectionGraph";
import { canUndoEdits, outputName, presetName } from "./eqText";
import {
  clickWithoutFocus,
  isFocusByKeyboard,
  keepSpaceOnButtons,
  useFocusBack,
  useKeptFocus,
} from "./focus";
import HoldButton from "./HoldButton";
import { Heading, OnSwitch } from "./MainView";
import NameForm from "./NameForm";
import PresetCredit from "./PresetCredit";
import { useBandEdits } from "./useBandEdits";
import { useClosedByLayers } from "./useClosedByLayers";
import { useFreshState } from "./useFreshState";
import { useStatusText } from "./useStatusText";
import { useUndoToast } from "./useUndoToast";

interface EqEditorProps {
  /** Back to the panel. */
  onBack: () => void;
  onClose: () => void;
}

/** The window for exact values, opened from the panel. */
export default function EqEditor({ onBack, onClose }: EqEditorProps) {
  const { state } = useEqualizer();
  // The panel offers it only for a known output.
  const canOpen = state !== null && state.current.key !== "";
  const [first] = useState(canOpen ? state.current : null);
  useEffect(() => {
    if (!first) onBack();
  }, [first, onBack]);
  return first && state ? (
    <OpenEditor first={first} state={state} onBack={onBack} onClose={onClose} />
  ) : null;
}

const NO_BANDS: Band[] = [];
/** Narrower than this, the table goes below the graph. */
const SIDE_BY_SIDE_PX = 640;
const WINDOW =
  "fixed right-4 bottom-[98px] max-w-[calc(100%-32px)] max-h-[calc(100%-98px-40px)] overflow-x-hidden overflow-y-auto custom-scrollbar flex flex-col p-4 bg-th-surface rounded-xl border border-th-border-popover shadow-2xl shadow-black/60 outline-none cursor-default animate-fadeIn";
const lineClass = "truncate text-[12px] leading-[18px] text-th-text-muted";
const buttonClass =
  "shrink-0 h-8 px-2.5 rounded-lg text-[13px] font-medium transition-colors duration-150";
const buttonLook = (disabled: boolean) =>
  disabled
    ? "bg-th-hl-faint text-th-text-disabled cursor-default"
    : "bg-th-button text-th-text-primary hover:bg-th-button-hover";

const rowOf = (el: HTMLElement | null, index: number) =>
  el?.querySelector<HTMLElement>(`[data-band="${index}"]`);

/** For a point that is dragged, as nothing renders then. */
function showNumbers(el: HTMLElement | null, index: number, band: Band) {
  const inputs = rowOf(el, index)?.querySelectorAll("input") ?? [];
  for (const input of inputs) {
    const field = input.dataset.field as Field;
    input.value = formatField(field, band[field]);
  }
}

interface OpenEditorProps extends EqEditorProps {
  /** The output it was opened for. */
  first: OutputView;
  state: EqState;
}

function OpenEditor({ first, state, onBack, onClose }: OpenEditorProps) {
  const { t } = useTranslation(["player", "errors"]);
  const { setOn, undoEdits } = useEqualizer();
  const offerUndo = useUndoToast();
  const windowRef = useRef<HTMLDivElement>(null);
  const addRef = useRef<HTMLButtonElement>(null);
  const [sizeRef, { w: width }] = useElementSize<HTMLDivElement>();
  const problemId = useId();
  /** As last seen, as SONE can play elsewhere by now, and the preset that is
   *  edited. */
  const [opened, setOpened] = useState({ output: first, preset: first.preset });
  const [problem, setProblem] = useState<[Field, FieldProblem] | null>(null);
  const [pointed, setPointed] = useState<number | null>(null);
  const [focused, setFocused] = useState<number | null>(null);
  const [isOriginal, setIsOriginal] = useState(false);
  const [isNaming, setIsNaming] = useState(false);
  const saveRef = useFocusBack(isNaming);
  const statusText = useStatusText(state);
  useFreshState();

  const { current, next, presets } = state;
  const isBitPerfect = state.status === "bitPerfect";
  const seen = [current, next].find((o) => o?.key === opened.output.key);
  if (seen && seen !== opened.output) setOpened({ ...opened, output: seen });
  const { output } = opened;
  const preset = presets.find((p) => p.id === opened.preset) ?? null;

  const edits = useBandEdits({
    output: output.key,
    preset: opened.preset,
    onSettled: (id) =>
      setOpened(({ output, preset }) => ({
        output:
          id === output.preset
            ? output
            : { ...output, preset: id, alsoUsedOn: [] },
        preset: id ?? preset,
      })),
    onReplaced: onBack,
  });
  const isReplaced = seen
    ? seen.preset !== opened.preset
    : opened.preset !== null && !preset;
  useEffect(() => {
    if (isReplaced && !edits.isChangingPreset()) onBack();
  });

  const unsaved = useAtomValue(bandEditAtom);
  const isFromNothing = opened.preset === null;
  const bands =
    preset?.bands ??
    (isFromNothing && unsaved?.preset === null ? unsaved.bands : NO_BANDS);
  const isOff = !output.on;
  const changeBand = useCallback(
    (index: number, part: Partial<Band>) =>
      edits.change(
        edits.now().map((b, i) => (i === index ? { ...b, ...part } : b)),
      ),
    [edits],
  );

  /** What the keyboard goes on with, once it is there. */
  const nextFocusRef = useRef<[row: number, what: string] | null>(null);
  useLayoutEffect(() => {
    if (!nextFocusRef.current) return;
    const [row, what] = nextFocusRef.current;
    nextFocusRef.current = null;
    if (!isFocusByKeyboard()) return;
    const el = rowOf(windowRef.current, row)?.querySelector<HTMLElement>(what);
    (el ?? addRef.current)?.focus();
  });

  const remove = useCallback(
    (index: number) => {
      const rest = edits.now().filter((_, i) => i !== index);
      nextFocusRef.current = [
        Math.min(index, rest.length - 1),
        "[data-remove]",
      ];
      setPointed(null);
      edits.change(rest);
    },
    [edits],
  );
  const isFull = bands.length >= MAX_BANDS;
  const addedRef = useRef<number | null>(null);
  const add = () => {
    if (isOff || isFull) return;
    const before = edits.now();
    addedRef.current = before.length;
    nextFocusRef.current = [before.length, "[data-field]"];
    edits.change([...before, newBand(before)]);
  };
  useLayoutEffect(() => {
    const index = addedRef.current;
    addedRef.current = null;
    if (index === null || isFocusByKeyboard()) return;
    rowOf(windowRef.current, index)?.scrollIntoView({ block: "nearest" });
    setPointed(index);
  }, [bands.length]);

  const undoAll = async () => {
    if (isOff || !preset) return;
    await edits.finish();
    const token = await undoEdits(preset.id);
    if (token !== null) offerUndo(t("equalizer.editor.undone"), token);
  };

  const isDraggingRef = useRef(false);
  const onDragStart = useCallback(
    (index: number) => {
      isDraggingRef.current = true;
      setPointed(index);
      rowOf(windowRef.current, index)?.scrollIntoView({ block: "nearest" });
      edits.startDrag();
    },
    [edits],
  );
  const onDrag = useCallback(
    (next: Band[], index: number) => {
      showNumbers(windowRef.current, index, next[index]);
      edits.drag(next);
    },
    [edits],
  );
  const onDragEnd = useCallback(
    (next: Band[] | null, index: number) => {
      isDraggingRef.current = false;
      if (!next) return edits.endDrag();
      showNumbers(windowRef.current, index, next[index]);
      edits.change(next);
    },
    [edits],
  );
  const onPoint = useCallback((index: number | null) => {
    if (!isDraggingRef.current) setPointed(index);
  }, []);
  const onFocusRow = useCallback((index: number | null) => {
    setFocused(index);
    if (index !== null) setPointed(null);
  }, []);
  const onProblem = useCallback(
    (field: Field, what: FieldProblem | null) =>
      setProblem(what && [field, what]),
    [],
  );

  useEscapeDismiss(
    true,
    isBitPerfect ? onClose : onBack,
    DISMISS_PRIORITY.equalizer,
  );
  useClosedByLayers(onClose);
  const keptFocus = useKeptFocus(windowRef, undefined, true);

  const title = preset
    ? t("equalizer.editCorrection")
    : t("equalizer.advancedEditor");
  const windowProps = {
    role: "dialog",
    "aria-label": title,
    tabIndex: -1,
    onMouseDown: clickWithoutFocus,
    onKeyDown: keepSpaceOnButtons,
    ...keptFocus,
  };
  if (isBitPerfect)
    return (
      <div ref={windowRef} {...windowProps} className={`w-[400px] ${WINDOW}`}>
        <BitPerfectNotice heading={<Heading output={current} />} />
      </div>
    );

  const hasMoved = current.key !== "" && current.key !== output.key;
  const marked = pointed ?? focused;
  const isWide = width === 0 || width >= SIDE_BY_SIDE_PX;
  const dimmed = isOff ? "opacity-40" : "";
  const suggested = t("equalizer.unnamed.myPreset");
  const others = output.alsoUsedOn.map(outputName).join(", ");
  const problemText = () => {
    if (!problem) return null;
    const [field, what] = problem;
    if (what === "notNumber") return t("equalizer.editor.notNumber");
    const [min, max] = LIMITS[field];
    return t(`equalizer.editor.range.${field}`, {
      min: formatNumber(min),
      max: formatNumber(max),
    });
  };

  return (
    <div
      ref={windowRef}
      {...windowProps}
      className={`w-[960px] gap-3 ${WINDOW}`}
    >
      <div
        ref={sizeRef}
        className="shrink-0 flex flex-wrap items-center justify-between gap-x-6 gap-y-2"
      >
        <div className="min-w-0 flex-[1_1_260px]">
          <Heading title={title} output={output} />
          {/* The first adjustment makes a preset, which moves nothing. */}
          <p className="min-h-[18px] text-[12px] leading-[18px] text-th-text-muted break-words">
            {preset && (
              <>
                <span className="font-semibold text-th-text-primary">
                  {presetName(preset)}
                </span>
                {(preset.credit ?? preset.basedOn) && " · "}
                <PresetCredit preset={preset} isInline />
              </>
            )}
          </p>
        </div>
        <div className="flex max-w-full items-center gap-3">
          <div className="flex min-w-[180px]">
            <HoldButton
              output={output.key}
              delayMs={state.delayMs}
              disabled={hasMoved || !state.canHold}
              isShortGap={!hasMoved && output.on && state.quieterDb > 0}
              onHeard={setIsOriginal}
            />
          </div>
          <OnSwitch
            on={output.on}
            onChange={async (on) => {
              // While SONE plays elsewhere, the state doesn't have this output.
              if (await setOn(output.key, on))
                setOpened((o) => ({ ...o, output: { ...o.output, on } }));
            }}
          />
          <button
            type="button"
            onClick={onBack}
            className="shrink-0 h-9 px-4 rounded-lg text-[13px] font-semibold bg-th-accent text-th-on-accent hover:bg-th-accent-hover transition-colors duration-150"
          >
            {t("equalizer.editor.done")}
          </button>
        </div>
      </div>
      {hasMoved && outputName(current) && (
        <p className="shrink-0 -mt-1 text-[12px] leading-4 text-th-text-primary break-words">
          {t("equalizer.movedAway", { output: outputName(current) })}
        </p>
      )}
      <div
        className={`flex gap-x-5 gap-y-3 ${
          isWide ? "min-h-[190px] flex-[0_1_426px]" : "shrink-0 flex-col"
        }`}
      >
        <div
          className={`flex min-w-0 min-h-0 flex-col ${isWide ? "flex-[1.15_1_428px]" : "h-[230px]"}`}
        >
          <div
            className={`min-h-0 flex-1 transition-opacity duration-150 ${isOriginal ? "opacity-25" : dimmed}`}
          >
            <CorrectionGraph
              bands={bands}
              marked={marked}
              disabled={isOff}
              onPoint={onPoint}
              onDragStart={onDragStart}
              onDrag={onDrag}
              onDragEnd={onDragEnd}
            />
          </div>
          <div className={`shrink-0 mt-2 ${dimmed}`}>
            <p
              className={`min-h-[18px] text-[12px] leading-[18px] text-th-text-muted ${isOff ? "invisible" : ""}`}
            >
              {[
                bands.length > 0 && t("equalizer.editor.hint"),
                output.taste.some((db) => db !== 0) &&
                  t("equalizer.editor.dotsApply"),
              ]
                .filter(Boolean)
                .join(" ")}
            </p>
            <p className={`h-[18px] ${lineClass}`}>{!hasMoved && statusText}</p>
          </div>
        </div>
        <div
          className={`flex min-w-0 min-h-0 flex-col ${isWide ? "flex-[1_0_372px]" : "h-[270px]"}`}
        >
          <div className="flex flex-1 min-h-0 flex-col -ml-1.5">
            <BandTable
              bands={bands}
              marked={marked}
              disabled={isOff}
              problemId={problemId}
              onPoint={onPoint}
              onFocusRow={onFocusRow}
              onChange={changeBand}
              onRemove={remove}
              onProblem={onProblem}
            />
          </div>
          <p
            id={problemId}
            role="status"
            className="shrink-0 flex h-7 pb-1 items-center gap-1.5 text-[12px] text-th-text-primary"
          >
            {problem ? (
              <>
                <AlertCircle size={14} className="shrink-0 text-th-error" />
                <span className="truncate">{problemText()}</span>
              </>
            ) : (
              isFull && (
                <span className="truncate text-th-text-muted">
                  {t("errors:equalizer.tooManyBands", { max: MAX_BANDS })}
                </span>
              )
            )}
          </p>
          <div className="shrink-0 flex h-8 items-center gap-2">
            {isNaming ? (
              <NameForm
                suggested={suggested}
                // Without a name it is called the same, but in any language.
                onSave={(name) => edits.saveAs(name === suggested ? "" : name)}
                onClose={() => setIsNaming(false)}
              />
            ) : (
              <>
                <button
                  ref={addRef}
                  type="button"
                  aria-disabled={isOff || isFull}
                  onClick={add}
                  className={`${buttonClass} ${buttonLook(isOff || isFull)}`}
                >
                  {t("equalizer.editor.add")}
                </button>
                {preset && canUndoEdits(preset) && (
                  <button
                    type="button"
                    aria-disabled={isOff}
                    onClick={() => void undoAll()}
                    className={`${buttonClass} ${buttonLook(isOff)}`}
                  >
                    {t("equalizer.editor.undoAll")}
                  </button>
                )}
                {preset && (
                  <button
                    ref={saveRef}
                    type="button"
                    aria-disabled={isOff}
                    onClick={() => !isOff && setIsNaming(true)}
                    className={`ml-auto ${buttonClass} ${buttonLook(isOff)}`}
                  >
                    {t("equalizer.saveNew")}
                  </button>
                )}
              </>
            )}
          </div>
          {others && (
            <p title={others} className={`shrink-0 mt-1.5 ${lineClass}`}>
              {t("equalizer.editor.alsoUsedOn", { outputs: others })}
            </p>
          )}
        </div>
      </div>
    </div>
  );
}
