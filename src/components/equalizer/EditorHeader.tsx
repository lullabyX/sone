import { useTranslation } from "react-i18next";
import type { EqState, OutputView, Preset } from "../../api/equalizer";
import { presetName } from "./eqText";
import HoldButton from "./HoldButton";
import { Heading, OnSwitch } from "./MainView";
import PresetCredit from "./PresetCredit";

interface EditorHeaderProps {
  title: string;
  /** The one that is edited, as last seen. */
  output: OutputView;
  preset: Preset | null;
  state: EqState;
  /** SONE plays on another output by now. */
  hasMoved: boolean;
  onOn: (isOn: boolean) => void;
  onHeard: (isOriginal: boolean) => void;
  onDone: () => void;
}

/** What is edited, and what can be done with the whole of it. */
export default function EditorHeader({
  title,
  output,
  preset,
  state,
  hasMoved,
  onOn,
  onHeard,
  onDone,
}: EditorHeaderProps) {
  const { t } = useTranslation("player");
  return (
    <div className="flex flex-wrap items-center justify-between gap-x-6 gap-y-2">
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
            isOn={output.on}
            disabled={hasMoved || !state.canHold}
            isShortGap={!hasMoved && output.on && state.quieterDb > 0}
            onHeard={onHeard}
          />
        </div>
        <OnSwitch on={output.on} onChange={onOn} />
        <button
          type="button"
          onClick={onDone}
          className="shrink-0 h-9 px-4 rounded-lg text-[13px] font-semibold bg-th-accent text-th-on-accent hover:bg-th-accent-hover transition-colors duration-150"
        >
          {t("equalizer.editor.done")}
        </button>
      </div>
    </div>
  );
}
