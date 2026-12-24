import type { CSSProperties } from "react";
import { useTranslation } from "react-i18next";

export default function AiBadge({ style }: { style?: CSSProperties }) {
  const { t } = useTranslation();
  return (
    <span
      aria-label={t("aiGenerated")}
      title={t("aiGenerated")}
      style={style}
      className="shrink-0 inline-flex items-center justify-center px-1 h-[15px] rounded-[3px] bg-th-text-faint/15 text-th-text-muted text-[9px] font-bold leading-none tracking-wide"
    >
      {t("ai")}
    </span>
  );
}
