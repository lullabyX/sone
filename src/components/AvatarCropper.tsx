import { useCallback, useState } from "react";
import { useTranslation } from "react-i18next";
import Cropper, { type Area } from "react-easy-crop";
import { X, ZoomIn } from "lucide-react";
import { useEscapeDismiss } from "../hooks/useEscapeDismiss";
import { DISMISS_PRIORITY } from "../lib/dismissStack";
import { getCroppedBlob, blobToBase64 } from "../lib/cropImage";

interface AvatarCropperProps {
  imageSrc: string;
  title?: string;
  hint?: string;
  confirmLabel?: string;
  onCancel: () => void;
  onConfirm: (base64Jpeg: string) => void;
}

export default function AvatarCropper({
  imageSrc,
  title,
  hint,
  confirmLabel,
  onCancel,
  onConfirm,
}: AvatarCropperProps) {
  const { t } = useTranslation(["library", "common"]);
  const [crop, setCrop] = useState({ x: 0, y: 0 });
  const [zoom, setZoom] = useState(1);
  const [areaPixels, setAreaPixels] = useState<Area | null>(null);
  const [busy, setBusy] = useState(false);
  useEscapeDismiss(true, onCancel, DISMISS_PRIORITY.modal);

  const onCropComplete = useCallback((_: Area, pixels: Area) => {
    setAreaPixels(pixels);
  }, []);

  const handleSet = async () => {
    if (!areaPixels) return;
    setBusy(true);
    try {
      const blob = await getCroppedBlob(imageSrc, areaPixels);
      const base64 = await blobToBase64(blob);
      onConfirm(base64);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="fixed inset-0 z-[10000] flex items-center justify-center bg-black/70 backdrop-blur-sm">
      <div className="w-[520px] max-w-[94vw] bg-th-elevated rounded-2xl shadow-2xl border border-th-modal-edge flex flex-col overflow-hidden">
        <div className="flex items-center justify-between px-5 py-3 border-b border-th-border-subtle">
          <h3 className="text-[16px] font-bold text-th-text-primary">
            {title ?? t("avatar.crop")}
          </h3>
          <button
            onClick={onCancel}
            aria-label={t("common:close")}
            className="w-8 h-8 rounded-full flex items-center justify-center hover:bg-th-inset text-th-text-muted hover:text-th-text-primary transition-colors"
          >
            <X size={18} />
          </button>
        </div>

        <div className="px-5 py-4">
          <p className="text-[12px] text-th-text-muted mb-3">
            {hint ?? t("avatar.cropHint")}
          </p>
          <div className="relative w-full aspect-square bg-black rounded-lg overflow-hidden">
            {/* The cropper mixes on-screen and layout sizes, so it only works
                unzoomed: undo the UI zoom around it. */}
            <div
              className="absolute inset-0"
              style={{ zoom: "calc(1 / var(--zoom, 1))" }}
            >
              <Cropper
                image={imageSrc}
                crop={crop}
                zoom={zoom}
                aspect={1}
                onCropChange={setCrop}
                onZoomChange={setZoom}
                onCropComplete={onCropComplete}
              />
            </div>
          </div>
          <div className="flex items-center gap-3 mt-4">
            <ZoomIn size={16} className="text-th-text-muted" />
            <input
              type="range"
              min={1}
              max={3}
              step={0.01}
              value={zoom}
              onChange={(e) => setZoom(Number(e.target.value))}
              aria-label={t("avatar.zoom")}
              className="flex-1 accent-th-accent"
            />
          </div>
        </div>

        <div className="px-5 py-3 border-t border-th-border-subtle flex justify-end gap-2">
          <button
            onClick={onCancel}
            className="px-5 py-2 rounded-full text-sm font-semibold text-th-text-secondary hover:text-th-text-primary transition-colors"
          >
            {t("common:cancel")}
          </button>
          <button
            onClick={handleSet}
            disabled={!areaPixels || busy}
            className="px-6 py-2 bg-th-accent text-th-on-accent rounded-full text-sm font-bold hover:scale-105 transition-transform disabled:opacity-40 disabled:hover:scale-100"
          >
            {busy ? t("avatar.working") : (confirmLabel ?? t("avatar.set"))}
          </button>
        </div>
      </div>
    </div>
  );
}
