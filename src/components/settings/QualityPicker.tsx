import { useTranslation } from "react-i18next";
import { useAtom } from "jotai";
import { invoke } from "@tauri-apps/api/core";
import { maxQualityAtom } from "../../atoms/playback";

const TIERS = [
  { id: "HIGH", label: "High", specKey: "quality.high" },
  { id: "LOSSLESS", label: "Lossless", specKey: "quality.lossless" },
  {
    id: "HI_RES_LOSSLESS",
    label: "Hi-Res Lossless",
    specKey: "quality.hiRes",
  },
] as const;

export default function QualityPicker() {
  const { t } = useTranslation("settings");
  const [maxQuality, setMaxQuality] = useAtom(maxQualityAtom);

  return (
    <div className="rounded-[15px] bg-th-surface border border-th-border-subtle overflow-hidden">
      {TIERS.map((tier) => {
        const sel = maxQuality === tier.id;
        return (
          <button
            key={tier.id}
            onClick={() => {
              setMaxQuality(tier.id);
              invoke("set_max_quality", { quality: tier.id }).catch(() => {});
            }}
            style={
              sel
                ? {
                    background:
                      "linear-gradient(90deg, color-mix(in srgb, var(--th-accent) 11%, transparent), transparent 72%)",
                  }
                : undefined
            }
            className="relative w-full flex items-center gap-4 px-5 py-2.5 text-left border-t border-th-border-subtle first:border-t-0 transition-colors hover:bg-th-hl-faint"
          >
            {sel && (
              <span className="absolute left-0 top-0 bottom-0 w-[2px] bg-th-accent" />
            )}
            <span
              className={`w-[18px] h-[18px] shrink-0 rounded-full border-2 flex items-center justify-center ${
                sel ? "border-th-accent" : "border-th-text-faint"
              }`}
            >
              <span
                className={`w-2 h-2 rounded-full bg-th-accent transition-transform ${
                  sel ? "scale-100" : "scale-0"
                }`}
              />
            </span>
            <span className="flex-1 min-w-0">
              <span
                className={`block text-[12.5px] font-bold uppercase tracking-[.8px] ${
                  sel ? "text-th-accent" : "text-th-text-primary"
                }`}
              >
                {tier.label}
              </span>
              <span className="block text-[11.5px] text-th-text-muted mt-0.5">
                {t(tier.specKey)}
              </span>
            </span>
          </button>
        );
      })}
    </div>
  );
}
