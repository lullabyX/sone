import { ChevronRight, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { Profile } from "../types";
import {
  updateProfileMeta,
  updateProfileBio,
  updateProfileLinks,
  uploadProfilePicture,
} from "../api/tidal";
import { useToast } from "../contexts/ToastContext";
import { useEscapeDismiss } from "../hooks/useEscapeDismiss";
import { DISMISS_PRIORITY } from "../lib/dismissStack";
import { safeErrorMessage } from "../lib/errorUtils";
import { splitLinks, assembleExternalLinks } from "../lib/socialLinks";
import SocialMediaPanel from "./SocialMediaPanel";
import AvatarCropper from "./AvatarCropper";
import { pickProfileHeroImage } from "./ProfilePage";
import { fetchCachedImageUrl } from "./TidalImage";

const BIO_MAX = 5000;

interface ProfileEditModalProps {
  profile: Profile;
  open: boolean;
  onClose: () => void;
  onSaved: () => void;
  onDeletePicture: () => void;
}

export default function ProfileEditModal({
  profile,
  open,
  onClose,
  onSaved,
  onDeletePicture,
}: ProfileEditModalProps) {
  const { t } = useTranslation(["library", "common"]);
  const { showToast } = useToast();
  const panelRef = useRef<HTMLDivElement>(null);

  const initial = splitLinks(profile.externalLinks);
  const [name, setName] = useState(profile.name);
  const [handle, setHandle] = useState(profile.handle ?? "");
  const [website, setWebsite] = useState(initial.website);
  const [bio, setBio] = useState(profile.bio ?? "");
  const [socials, setSocials] = useState<Record<string, string>>(
    initial.socials,
  );
  const [showSocial, setShowSocial] = useState(false);
  const [saving, setSaving] = useState(false);
  const [avatar, setAvatar] = useState<string | null>(null);
  const [cropSrc, setCropSrc] = useState<string | null>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!open) return;
    const src = pickProfileHeroImage(profile.pictureFiles);
    if (!src) {
      setAvatar(null);
      return;
    }
    let cancelled = false;
    fetchCachedImageUrl(src)
      .then((b) => {
        if (!cancelled) setAvatar(b);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [open, profile.pictureFiles]);

  useEscapeDismiss(open, onClose, DISMISS_PRIORITY.modal);

  if (!open) return null;

  const artistId = profile.artistId;
  const canSave = artistId != null && !saving;

  const handleSave = async () => {
    if (artistId == null) return;
    setSaving(true);
    try {
      const nextName = name.trim();
      const nextHandle = handle.trim();
      const nameChanged = nextName !== profile.name;
      const handleChanged = nextHandle !== (profile.handle ?? "");
      if (nameChanged || handleChanged) {
        await updateProfileMeta(
          artistId,
          nameChanged ? nextName : null,
          handleChanged ? nextHandle : null,
          true,
        );
        await updateProfileMeta(
          artistId,
          nameChanged ? nextName : null,
          handleChanged ? nextHandle : null,
          false,
        );
      }
      if (bio !== (profile.bio ?? "")) {
        // The biography resource is keyed by the artist id, so PATCH
        // /artistBiographies/{artistId} creates-or-updates it — no separate
        // bioId needed (TIDAL's own editor patches the artist id here).
        await updateProfileBio(String(artistId), bio);
      }
      await updateProfileLinks(
        artistId,
        assembleExternalLinks(website, socials),
      );
      showToast(t("profileEdit.saved"));
      onSaved();
      onClose();
    } catch (err) {
      showToast(safeErrorMessage(err, t("profileEdit.saveFailed")), "error");
    } finally {
      setSaving(false);
    }
  };

  const handleFile = (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    const url = URL.createObjectURL(file);
    setCropSrc(url);
  };

  const handleCropConfirm = async (base64Jpeg: string) => {
    if (cropSrc) URL.revokeObjectURL(cropSrc);
    setCropSrc(null);
    if (artistId == null) return;
    setSaving(true);
    try {
      await uploadProfilePicture(artistId, base64Jpeg);
      showToast(t("profileEdit.pictureUploaded"));
      onSaved();
    } catch (err) {
      showToast(
        safeErrorMessage(err, t("profileEdit.pictureUploadFailed")),
        "error",
      );
    } finally {
      setSaving(false);
    }
  };

  const handleCropCancel = () => {
    if (cropSrc) URL.revokeObjectURL(cropSrc);
    setCropSrc(null);
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 backdrop-blur-sm">
      <input
        ref={fileInputRef}
        type="file"
        accept="image/*"
        className="hidden"
        onChange={handleFile}
      />
      {cropSrc && (
        <AvatarCropper
          imageSrc={cropSrc}
          onCancel={handleCropCancel}
          onConfirm={handleCropConfirm}
        />
      )}
      {showSocial ? (
        <SocialMediaPanel
          socials={socials}
          onChange={setSocials}
          onBack={() => setShowSocial(false)}
          onClose={onClose}
        />
      ) : (
        <div
          ref={panelRef}
          className="w-[460px] max-w-[92vw] bg-th-elevated rounded-2xl shadow-2xl border border-th-modal-edge flex flex-col overflow-hidden max-h-[86vh]"
        >
          <div className="flex items-center justify-between px-5 py-3 border-b border-th-border-subtle">
            <h2 className="text-[16px] font-bold text-th-text-primary">
              {t("profileEdit.heading")}
            </h2>
            <button
              onClick={onClose}
              aria-label={t("common:close")}
              className="w-8 h-8 rounded-full flex items-center justify-center hover:bg-th-inset text-th-text-muted hover:text-th-text-primary transition-colors"
            >
              <X size={18} />
            </button>
          </div>

          <div className="px-5 py-4 overflow-y-auto scrollbar-thin scrollbar-thumb-th-button scrollbar-track-transparent flex flex-col gap-4">
            <p className="text-[12px] text-th-text-muted">
              {t("profileEdit.visibility")}
            </p>

            <div className="flex items-center gap-4">
              <div className="w-16 h-16 rounded-full bg-th-inset overflow-hidden shrink-0">
                {avatar && (
                  <img
                    src={avatar}
                    alt=""
                    className="w-full h-full object-cover"
                    draggable={false}
                  />
                )}
              </div>
              <div className="text-[13px]">
                <p className="font-semibold text-th-text-primary">
                  {t("profileEdit.picture")}
                </p>
                <p className="mt-0.5 flex items-center gap-2">
                  <button
                    onClick={() => fileInputRef.current?.click()}
                    className="text-th-accent hover:underline"
                  >
                    {t("profileEdit.choosePicture")}
                  </button>
                  <span className="text-th-text-faint">·</span>
                  <button
                    onClick={onDeletePicture}
                    className="text-red-400 hover:underline"
                  >
                    {t("common:delete")}
                  </button>
                </p>
              </div>
            </div>

            <label className="flex flex-col gap-1">
              <span className="text-[11px] font-semibold text-th-text-secondary">
                {t("profileEdit.name")}
              </span>
              <input
                type="text"
                value={name}
                onChange={(e) => setName(e.target.value)}
                className="bg-th-inset rounded-md px-3 py-2 text-[14px] text-th-text-primary outline-none focus:ring-1 focus:ring-th-accent"
              />
            </label>

            <div className="flex flex-col gap-1">
              <label className="flex flex-col gap-1">
                <span className="text-[11px] font-semibold text-th-text-secondary">
                  {t("profileEdit.username")}
                </span>
                <input
                  type="text"
                  value={handle}
                  onChange={(e) => setHandle(e.target.value)}
                  className="bg-th-inset rounded-md px-3 py-2 text-[14px] text-th-text-primary outline-none focus:ring-1 focus:ring-th-accent"
                />
              </label>
              <p className="text-[11px] text-th-text-faint">
                {t("profileEdit.usernameHint")}
              </p>
            </div>

            <label className="flex flex-col gap-1">
              <span className="text-[11px] font-semibold text-th-text-secondary">
                {t("profileEdit.link")}
              </span>
              <input
                type="text"
                placeholder={t("profileEdit.link")}
                value={website}
                onChange={(e) => setWebsite(e.target.value)}
                className="bg-th-inset rounded-md px-3 py-2 text-[14px] text-th-text-primary placeholder:text-th-text-faint outline-none focus:ring-1 focus:ring-th-accent"
              />
            </label>

            <div className="flex flex-col gap-1">
              <label className="flex flex-col gap-1">
                <span className="text-[11px] font-semibold text-th-text-secondary">
                  {t("profileEdit.bio")}
                </span>
                <textarea
                  placeholder={t("profileEdit.bio")}
                  value={bio}
                  disabled={artistId == null}
                  maxLength={BIO_MAX}
                  onChange={(e) => setBio(e.target.value)}
                  rows={4}
                  className="bg-th-inset rounded-md px-3 py-2 text-[14px] text-th-text-primary placeholder:text-th-text-faint outline-none focus:ring-1 focus:ring-th-accent resize-y disabled:opacity-50"
                />
              </label>
              {artistId != null ? (
                <p className="text-[11px] text-th-text-faint">
                  {t("profileEdit.charactersLeft", {
                    count: BIO_MAX - bio.length,
                  })}
                </p>
              ) : (
                <p className="text-[11px] text-th-text-faint">
                  {t("profileEdit.bioUnavailable")}
                </p>
              )}
            </div>

            <button
              onClick={() => setShowSocial(true)}
              className="flex items-center justify-between bg-th-inset rounded-md px-3 py-3 text-[14px] text-th-text-primary hover:bg-th-button transition-colors"
            >
              <span>{t("social.media")}</span>
              <ChevronRight size={18} className="text-th-text-muted" />
            </button>
          </div>

          <div className="px-5 py-3 border-t border-th-border-subtle flex justify-end">
            <button
              onClick={handleSave}
              disabled={!canSave}
              className="px-6 py-2 bg-th-text-primary text-th-base rounded-full text-sm font-bold hover:scale-105 transition-transform disabled:opacity-40 disabled:hover:scale-100"
            >
              {saving ? t("profileEdit.saving") : t("common:save")}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
