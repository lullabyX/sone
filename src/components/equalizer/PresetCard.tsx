import { useTranslation } from "react-i18next";
import type { Preset } from "../../api/equalizer";
import { presetName } from "./eqText";
import PresetCredit from "./PresetCredit";

interface PresetCardProps {
  preset: Preset | null;
  /** There is a preset to choose from already. */
  hasPresets: boolean;
  /** Without them, their controls aren't shown. */
  onChange?: () => void;
  onVersions?: () => void;
}

/** The version, unless the credit says the same. */
function versionOf({ version, credit }: Preset): string | null {
  if (!version || version === credit?.maker || version === credit?.measuredBy)
    return null;
  const prefix = `${credit?.measuredBy} • `;
  return version.startsWith(prefix) ? version.slice(prefix.length) : version;
}

const linkClass =
  "shrink-0 text-[12px] font-semibold text-th-accent hover:underline";

/** The preset in use, or the invitation to choose one. */
export default function PresetCard({
  preset,
  hasPresets,
  onChange,
  onVersions,
}: PresetCardProps) {
  const { t } = useTranslation("player");

  if (!preset)
    return onChange ? (
      <button
        type="button"
        onClick={onChange}
        className="shrink-0 w-full px-4 py-2.5 rounded-lg text-left text-[14px] font-semibold bg-th-accent text-th-on-accent hover:bg-th-accent-hover transition-colors duration-150"
      >
        {hasPresets ? (
          t("equalizer.choosePreset")
        ) : (
          <>
            {t("equalizer.chooseHeadphones")}
            <span className="block text-[12px] font-normal">
              {t("equalizer.chooseHeadphonesHint")}
            </span>
          </>
        )}
      </button>
    ) : null;

  const name = presetName(preset);
  const isOwn = preset.kind === "own";
  const detail = isOwn ? t("equalizer.ownPreset") : versionOf(preset);
  // Not all of a headphone preset's adjustments may be left.
  const hasCorrection = !isOwn || preset.bands.length > 0;
  const hasCredit = preset.credit !== null || preset.basedOn !== null;

  return (
    <div className="shrink-0 rounded-lg bg-th-hl-faint divide-y divide-th-border-subtle">
      <div className="flex items-center gap-3 px-3 py-2">
        <div className="min-w-0 flex-1">
          <p
            title={name}
            className="truncate text-[14px] leading-5 font-semibold text-th-text-primary"
          >
            {name}
          </p>
          <p className="flex items-center gap-1.5 text-[12px] leading-[18px] text-th-text-muted">
            {hasCorrection && (
              <>
                {/* The grey line of the curve. */}
                <span
                  aria-hidden="true"
                  data-sample
                  className="shrink-0 w-3.5 h-0.5 rounded-full bg-th-text-muted"
                />
                <span className="shrink-0">{t("equalizer.correction")}</span>
              </>
            )}
            {hasCorrection && detail && <span aria-hidden="true">·</span>}
            {detail && (
              <span data-version title={detail} className="truncate">
                {detail}
              </span>
            )}
          </p>
        </div>
        {onChange && (
          <button type="button" onClick={onChange} className={linkClass}>
            {t("equalizer.change")}
          </button>
        )}
      </div>
      {(hasCredit || onVersions) && (
        <div className="flex items-center gap-3 px-3 py-1.5">
          <p className="min-w-0 flex-1 text-[12px] leading-[18px] text-th-text-muted">
            <PresetCredit preset={preset} />
          </p>
          {onVersions && (
            <button type="button" onClick={onVersions} className={linkClass}>
              {t("equalizer.otherVersions")}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
