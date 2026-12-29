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
import { castTargetAtom } from "../../atoms/cast";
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
import CastingNote from "./CastingNote";
import CorrectionGraph from "./CorrectionGraph";
import EditorActions from "./EditorActions";
import EditorHeader from "./EditorHeader";
import { hasCorrection, outputName } from "./eqText";
import {
  clickWithoutFocus,
  isFocusByKeyboard,
  keepSpaceOnButtons,
  useKeptFocus,
} from "./focus";
import { Heading } from "./MainView";
import { SIDE_BY_SIDE_PX } from "./toastSpace";
import { useBandEdits, type Place } from "./useBandEdits";
import { useClosedByLayers } from "./useClosedByLayers";
import { useFreshState } from "./useFreshState";
import { usePointerMoved } from "./usePointerMoved";
import { useStatusText } from "./useStatusText";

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
const WINDOW =
  "fixed right-4 bottom-[98px] max-w-[calc(100%-32px)] max-h-[calc(100%-98px-40px)] overflow-x-hidden overflow-y-auto custom-scrollbar flex flex-col p-4 bg-th-surface rounded-xl border border-th-border-popover shadow-2xl shadow-black/60 outline-none cursor-default animate-fadeIn";
const lineClass = "truncate text-[12px] leading-[18px] text-th-text-muted";

const rowOf = (el: HTMLElement | null, index: number) =>
  el?.querySelector<HTMLElement>(`[data-band="${index}"]`);

/** For a point that is dragged, as nothing renders then. */
function showNumbers(
  el: HTMLElement | null,
  index: number,
  band: Band | undefined,
) {
  if (!band) return;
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
  const { setOn } = useEqualizer();
  const windowRef = useRef<HTMLDivElement>(null);
  const hasPointerMoved = usePointerMoved();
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
  const [lostDrags, setLostDrags] = useState(0);
  const statusText = useStatusText(state);
  useFreshState();

  const { current, next, presets } = state;
  const casting = useAtomValue(castTargetAtom) !== null;
  // Casting, bit-perfect isn't used either.
  const isBitPerfect = !casting && state.status === "bitPerfect";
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
    onDragLost: () => setLostDrags((n) => n + 1),
  });
  const isReplaced = seen
    ? seen.preset !== opened.preset
    : opened.preset !== null && !preset;
  useEffect(() => {
    if (isReplaced && !isNaming && !edits.isChangingPreset()) onBack();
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

  const changeOn = async (on: boolean) => {
    // While SONE plays elsewhere, the state doesn't have this output.
    if (await setOn(output.key, on))
      setOpened((o) => ({ ...o, output: { ...o.output, on } }));
  };

  const isDraggingRef = useRef(false);
  const onDragStart = useCallback(
    (index: number) => {
      isDraggingRef.current = true;
      setPointed(index);
      rowOf(windowRef.current, index)?.scrollIntoView({ block: "nearest" });
      // Confirms what is being typed, which the drag then starts from.
      const field = document.activeElement;
      if (field instanceof HTMLInputElement) field.blur();
      return edits.startDrag(index);
    },
    [edits],
  );
  const onDrag = useCallback(
    (index: number, place: Place) => {
      edits.drag(place);
      showNumbers(windowRef.current, index, edits.now()[index]);
    },
    [edits],
  );
  const onDragEnd = useCallback(() => {
    isDraggingRef.current = false;
    edits.endDrag();
  }, [edits]);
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

  const title = hasCorrection(preset)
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
      <div ref={sizeRef} className="shrink-0">
        <EditorHeader
          title={title}
          output={output}
          preset={preset}
          state={state}
          hasMoved={hasMoved}
          onOn={changeOn}
          onHeard={setIsOriginal}
          onDone={onBack}
        />
      </div>
      <CastingNote />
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
              playingOn={current.key}
              lostDrags={lostDrags}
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
          <EditorActions
            preset={preset}
            isOff={isOff}
            isFull={isFull}
            isNaming={isNaming}
            addRef={addRef}
            edits={edits}
            onAdd={add}
            onNaming={setIsNaming}
          />
          {others && (
            <p
              // Only if it is cut off, as the tip covers the buttons above.
              onPointerEnter={(e) => {
                const line = e.currentTarget;
                const isCut = line.scrollWidth > line.clientWidth;
                line.title = isCut && hasPointerMoved(e) ? others : "";
              }}
              className={`shrink-0 mt-1.5 ${lineClass}`}
            >
              {t("equalizer.editor.alsoUsedOn", { outputs: others })}
            </p>
          )}
        </div>
      </div>
    </div>
  );
}
