import { Plus, Search, X, Loader2 } from "lucide-react";
import { useState, useRef, useEffect, useCallback } from "react";
import { useAtom, useSetAtom, useAtomValue } from "jotai";
import { useTranslation } from "react-i18next";
import { useToast } from "../contexts/ToastContext";
import {
  getRecentPlaylistIds,
  MAX_RECENT_PLAYLISTS,
  pushRecentPlaylistId,
  usePlaylists,
  type PlaylistChanges,
} from "../hooks/usePlaylists";
import { allPlaylistsAtom, addedToFolderAtom } from "../atoms/playlists";
import { authTokensAtom } from "../atoms/auth";
import { getAllPlaylists, playlistHasCustomCover } from "../api/tidal";
import { useContextMenu } from "../hooks/useContextMenu";
import { useEscapeDismiss } from "../hooks/useEscapeDismiss";
import { DISMISS_PRIORITY } from "../lib/dismissStack";
import { type Playlist, getTidalImageUrl } from "../types";
import { playlistCountLabel } from "../utils/itemHelpers";
import TidalImage from "./TidalImage";
import AvatarCropper from "./AvatarCropper";
import MenuPortal from "./MenuPortal";
import PlaylistCoverField from "./PlaylistCoverField";
import Toggle from "./Toggle";

// ─── Public API ────────────────────────────────────────────────

interface AddToPlaylistMenuProps {
  trackIds: number[];
  anchorRef: React.RefObject<HTMLButtonElement | null>;
  placement?: "below" | "side";
  onClose: () => void;
}

const DESC_MAX_LEN = 500;
const DUPLICATE_TOAST_MS = 6000;

/** ids requested but not added, keeping repeats (one removal per added id). */
function skippedIds(requested: number[], added: number[]): number[] {
  const pending = [...added];
  return requested.filter((id) => {
    const i = pending.indexOf(id);
    if (i === -1) return true;
    pending.splice(i, 1);
    return false;
  });
}

// ─── Create-playlist modal ─────────────────────────────────────

export function CreatePlaylistModal({
  trackIds,
  onClose,
  onCreated,
}: {
  trackIds: number[];
  onClose: () => void;
  onCreated: (playlist: Playlist) => void;
}) {
  const { t } = useTranslation(["menus", "common"]);
  const { createPlaylist, addTracksToPlaylist } = usePlaylists();
  const { showToast } = useToast();

  const [title, setTitle] = useState("");
  const [description, setDescription] = useState("");
  const [isPublic, setIsPublic] = useState(false);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const titleRef = useRef<HTMLInputElement>(null);

  // Auto-focus title input
  useEffect(() => {
    titleRef.current?.focus();
  }, []);

  useEscapeDismiss(true, onClose, DISMISS_PRIORITY.contextMenu + 1);

  const handleSave = useCallback(async () => {
    if (!title.trim() || saving) return;
    setError(null);
    setSaving(true);
    try {
      const playlist = await createPlaylist(
        title.trim(),
        description.trim(),
        isPublic ? "PUBLIC" : "UNLISTED",
      );
      if (trackIds.length > 0) {
        await addTracksToPlaylist(playlist.uuid, trackIds, "ADD");
      }
      pushRecentPlaylistId(playlist.uuid);
      showToast(t("playlistForm.created", { title: title.trim() }));
      onCreated(playlist);
    } catch {
      setError(t("playlistForm.createFailed"));
      setSaving(false);
    }
  }, [
    title,
    description,
    isPublic,
    saving,
    createPlaylist,
    addTracksToPlaylist,
    trackIds,
    showToast,
    onCreated,
    t,
  ]);

  return (
    <div
      className="fixed inset-0 z-[10000] flex items-center justify-center"
      style={{ animation: "fadeIn 0.15s ease-out" }}
    >
      {/* Backdrop */}
      <div
        className="absolute inset-0 bg-black/70 backdrop-blur-sm"
        onClick={onClose}
      />

      {/* Modal panel */}
      <div
        className="relative w-full max-w-[520px] bg-th-surface rounded-xl shadow-2xl border border-th-modal-edge overflow-hidden mx-4"
        style={{ animation: "slideUp 0.2s ease-out" }}
        onClick={(e) => e.stopPropagation()}
      >
        {/* Header */}
        <div className="flex items-center justify-between px-6 pt-6 pb-4">
          <h2 className="text-[18px] font-semibold text-th-text-primary">
            {t("common:createPlaylist")}
          </h2>
          <button
            className="p-1 text-th-text-muted hover:text-th-text-primary rounded-full transition-colors"
            onClick={onClose}
          >
            <X size={20} />
          </button>
        </div>

        {/* Body */}
        <div className="px-6 pb-2 flex flex-col gap-4">
          {/* Title input */}
          <div>
            <input
              ref={titleRef}
              type="text"
              placeholder={t("playlistForm.title")}
              value={title}
              onChange={(e) => setTitle(e.target.value)}
              disabled={saving}
              className="w-full bg-transparent text-th-text-primary text-[15px] px-4 py-3.5 rounded-lg border border-th-inset-hover focus:border-th-text-faint focus:outline-none placeholder-th-text-faint transition-colors"
            />
          </div>

          {/* Description textarea */}
          <div>
            <textarea
              placeholder={t("playlistForm.description")}
              value={description}
              onChange={(e) => {
                if (e.target.value.length <= DESC_MAX_LEN)
                  setDescription(e.target.value);
              }}
              disabled={saving}
              rows={4}
              className="w-full bg-transparent text-th-text-primary text-[14px] px-4 py-3 rounded-lg border border-th-inset-hover focus:border-th-text-faint focus:outline-none placeholder-th-text-faint resize-none transition-colors"
            />
            <div className="text-right mt-1">
              <span className="text-[12px] text-th-text-faint">
                {t("playlistForm.characters", {
                  used: description.length,
                  count: DESC_MAX_LEN,
                })}
              </span>
            </div>
          </div>

          {/* Make it public */}
          <div className="flex items-center justify-between py-1">
            <div className="min-w-0">
              <p className="text-[13px] font-semibold text-th-text-primary">
                {t("playlistForm.makePublic")}
              </p>
              <p className="text-[11px] text-th-text-muted">
                {t("playlistForm.makePublicHint")}
              </p>
            </div>
            <button
              type="button"
              onClick={() => setIsPublic(!isPublic)}
              disabled={saving}
            >
              <Toggle on={isPublic} />
            </button>
          </div>

          {/* Error */}
          {error && <p className="text-[13px] text-th-error">{error}</p>}
        </div>

        {/* Footer */}
        <div className="flex justify-end px-6 pt-2 pb-6">
          <button
            onClick={handleSave}
            disabled={!title.trim() || saving}
            className="px-6 py-2.5 bg-th-accent text-th-on-accent text-[14px] font-semibold rounded-full hover:bg-th-accent-hover disabled:opacity-40 disabled:cursor-not-allowed transition-colors flex items-center gap-2"
          >
            {saving && <Loader2 size={16} className="animate-spin" />}
            {t("common:save")}
          </button>
        </div>
      </div>
    </div>
  );
}

// ─── Edit-playlist modal ──────────────────────────────────────

export function EditPlaylistModal({
  playlist,
  onClose,
  onUpdated,
}: {
  playlist: {
    uuid: string;
    title: string;
    description?: string;
    image?: string;
    accessType?: string;
  };
  onClose: () => void;
  /** The name, description or visibility was saved. */
  onUpdated: (changes: PlaylistChanges) => void;
}) {
  const { t } = useTranslation(["menus", "common"]);
  const { updatePlaylist, updatePlaylistCover } = usePlaylists();
  const { showToast } = useToast();

  // Undefined until edited: only what was edited is saved.
  const [newTitle, setTitle] = useState<string>();
  const [newDescription, setDescription] = useState<string>();
  const [newIsPublic, setIsPublic] = useState<boolean>();
  const title = newTitle ?? playlist.title;
  const description = newDescription ?? playlist.description ?? "";
  const isPublic = newIsPublic ?? playlist.accessType === "PUBLIC";
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const titleRef = useRef<HTMLInputElement>(null);
  // See PlaylistCoverField's `pick`.
  const [cover, setCover] = useState<string | null | undefined>(undefined);
  const [hasCustomCover, setHasCustomCover] = useState(false);
  const [cropSrc, setCropSrc] = useState<string | null>(null);
  const openRef = useRef(true);

  useEffect(() => {
    titleRef.current?.focus();
    openRef.current = true;
    return () => {
      openRef.current = false;
    };
  }, []);

  useEffect(() => {
    let cancelled = false;
    playlistHasCustomCover(playlist.uuid)
      .then((custom) => {
        if (!cancelled) setHasCustomCover(custom);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [playlist.uuid]);

  useEffect(() => {
    if (!cropSrc) return;
    return () => URL.revokeObjectURL(cropSrc);
  }, [cropSrc]);

  const cancelCrop = () => setCropSrc(null);
  useEscapeDismiss(
    true,
    cropSrc ? cancelCrop : onClose,
    DISMISS_PRIORITY.contextMenu + 1,
  );

  const handleFile = (file: File) => {
    setError(null);
    const url = URL.createObjectURL(file);
    const probe = new Image();
    probe.onload = () => {
      if (openRef.current) setCropSrc(url);
      else URL.revokeObjectURL(url);
    };
    probe.onerror = () => {
      URL.revokeObjectURL(url);
      setError(t("playlistCover.openFailed"));
    };
    probe.src = url;
  };

  const handleSave = useCallback(async () => {
    if (!title.trim() || saving) return;
    setError(null);
    setSaving(true);
    const changes: PlaylistChanges = {};
    if (title !== playlist.title) changes.title = title.trim();
    if (description !== (playlist.description ?? "")) {
      changes.description = description.trim();
    }
    if (isPublic !== (playlist.accessType === "PUBLIC")) {
      changes.accessType = isPublic ? "PUBLIC" : "UNLISTED";
    }
    try {
      if (Object.keys(changes).length > 0) {
        await updatePlaylist(playlist.uuid, changes);
        onUpdated(changes);
      }
    } catch {
      setError(t("playlistForm.updateFailed"));
      setSaving(false);
      return;
    }
    if (cover !== undefined) {
      try {
        await updatePlaylistCover(playlist.uuid, cover);
      } catch {
        const message = cover
          ? t("playlistCover.uploadFailed")
          : t("playlistCover.removeFailed");
        if (openRef.current) setError(message);
        else showToast(message, "error");
        setSaving(false);
        return;
      }
    }
    showToast(t("playlistForm.updated", { title: title.trim() }));
    if (openRef.current) onClose();
  }, [
    title,
    description,
    isPublic,
    saving,
    cover,
    updatePlaylist,
    updatePlaylistCover,
    playlist,
    showToast,
    onUpdated,
    t,
    onClose,
  ]);

  if (cropSrc) {
    return (
      <AvatarCropper
        imageSrc={cropSrc}
        title={t("playlistCover.crop")}
        hint={t("playlistCover.cropHint")}
        confirmLabel={t("playlistCover.use")}
        onCancel={cancelCrop}
        onConfirm={(jpeg) => {
          setCover(jpeg);
          setCropSrc(null);
        }}
      />
    );
  }

  return (
    <div
      className="fixed inset-0 z-[10000] flex items-center justify-center"
      style={{ animation: "fadeIn 0.15s ease-out" }}
    >
      <div
        className="absolute inset-0 bg-black/70 backdrop-blur-sm"
        onClick={onClose}
      />
      <div
        className="relative w-full max-w-[640px] bg-th-surface rounded-xl shadow-2xl border border-th-modal-edge overflow-hidden mx-4"
        style={{ animation: "slideUp 0.2s ease-out" }}
        onClick={(e) => e.stopPropagation()}
      >
        {/* Header */}
        <div className="flex items-center justify-between px-6 pt-6 pb-4">
          <h2 className="text-[18px] font-semibold text-th-text-primary">
            {t("common:editPlaylist")}
          </h2>
          <button
            className="p-1 text-th-text-muted hover:text-th-text-primary rounded-full transition-colors"
            onClick={onClose}
          >
            <X size={20} />
          </button>
        </div>

        {/* Body */}
        <div className="px-6 pb-2 flex flex-col gap-4">
          <div className="flex flex-col sm:flex-row gap-5">
            <PlaylistCoverField
              image={playlist.image}
              pick={cover}
              canRemove={!!cover || (hasCustomCover && cover !== null)}
              disabled={saving}
              onFile={handleFile}
              onRemove={() => setCover(hasCustomCover ? null : undefined)}
            />
            <div className="flex-1 min-w-0">
              {/* As tall as the cover, so their edges line up. */}
              <div className="h-44 flex flex-col gap-4">
                <input
                  ref={titleRef}
                  type="text"
                  placeholder={t("playlistForm.title")}
                  value={title}
                  onChange={(e) => setTitle(e.target.value)}
                  disabled={saving}
                  className="w-full bg-transparent text-th-text-primary text-[15px] px-4 py-3.5 rounded-lg border border-th-inset-hover focus:border-th-text-faint focus:outline-none placeholder-th-text-faint transition-colors"
                />
                <textarea
                  placeholder={t("playlistForm.description")}
                  value={description}
                  onChange={(e) => {
                    if (e.target.value.length <= DESC_MAX_LEN)
                      setDescription(e.target.value);
                  }}
                  disabled={saving}
                  className="flex-1 min-h-0 w-full bg-transparent text-th-text-primary text-[14px] px-4 py-3 rounded-lg border border-th-inset-hover focus:border-th-text-faint focus:outline-none placeholder-th-text-faint resize-none transition-colors"
                />
              </div>
              <div className="text-right mt-2 text-[12px] leading-5 text-th-text-faint">
                {t("playlistForm.characters", {
                  used: description.length,
                  count: DESC_MAX_LEN,
                })}
              </div>
            </div>
          </div>

          {/* Make it public */}
          <div className="flex items-center justify-between py-1">
            <div className="min-w-0">
              <p className="text-[13px] font-semibold text-th-text-primary">
                {t("playlistForm.makePublic")}
              </p>
              <p className="text-[11px] text-th-text-muted">
                {t("playlistForm.makePublicHint")}
              </p>
            </div>
            <button
              type="button"
              onClick={() => setIsPublic(!isPublic)}
              disabled={saving || !playlist.accessType}
              className="disabled:opacity-50"
            >
              <Toggle on={isPublic} />
            </button>
          </div>

          {error && <p className="text-[13px] text-th-error">{error}</p>}
        </div>

        {/* Footer */}
        <div className="flex justify-end px-6 pt-2 pb-6">
          <button
            onClick={handleSave}
            disabled={!title.trim() || saving}
            className="px-6 py-2.5 bg-th-accent text-th-on-accent text-[14px] font-semibold rounded-full hover:bg-th-accent-hover disabled:opacity-40 disabled:cursor-not-allowed transition-colors flex items-center gap-2"
          >
            {saving && <Loader2 size={16} className="animate-spin" />}
            {saving && cover ? t("playlistCover.uploading") : t("common:save")}
          </button>
        </div>
      </div>
    </div>
  );
}

// ─── Main context-menu component ───────────────────────────────

export default function AddToPlaylistMenu({
  trackIds,
  anchorRef,
  placement,
  onClose,
}: AddToPlaylistMenuProps) {
  const { t } = useTranslation(["menus", "common"]);
  const { addTracksToPlaylist } = usePlaylists();
  const { showToast } = useToast();
  const setAddedToFolder = useSetAtom(addedToFolderAtom);
  const [allPlaylists, setAllPlaylists] = useAtom(allPlaylistsAtom);
  const authTokens = useAtomValue(authTokensAtom);

  const [showAll, setShowAll] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const [showCreateModal, setShowCreateModal] = useState(false);
  const [addingTo, setAddingTo] = useState<string | null>(null);
  const [addedTo, setAddedTo] = useState<Set<string>>(new Set());
  const [error, setError] = useState<string | null>(null);

  const searchRef = useRef<HTMLInputElement>(null);

  // Lazy-fetch all playlists on first open
  useEffect(() => {
    if (allPlaylists.length > 0 || !authTokens?.user_id) return;
    let cancelled = false;
    const userId = authTokens.user_id;
    const PAGE = 500;

    getAllPlaylists(userId, 0, PAGE)
      .then(async (first) => {
        if (cancelled) return;
        setAllPlaylists(first.items);

        const total = first.totalNumberOfItems;
        if (total > PAGE) {
          const pages = [];
          for (let offset = PAGE; offset < total; offset += PAGE) {
            pages.push(getAllPlaylists(userId, offset, PAGE));
          }
          const results = await Promise.all(pages);
          if (cancelled) return;
          const rest = results.flatMap((r) => r.items);
          setAllPlaylists((prev) => [...prev, ...rest]);
        }
      })
      .catch(() => {});

    return () => {
      cancelled = true;
    };
  }, [allPlaylists.length, authTokens?.user_id, setAllPlaylists]);

  const { menuRef, style } = useContextMenu({
    anchorRef,
    anchorGap: 6,
    placement,
    suppressClose: showCreateModal,
    onClose,
  });

  // Focus search when showing all
  useEffect(() => {
    if (showAll && searchRef.current) {
      searchRef.current.focus();
    }
  }, [showAll]);

  // Recent playlists
  const recentIds = getRecentPlaylistIds();
  const recentPlaylists = recentIds
    .map((id) => allPlaylists.find((p) => p.uuid === id))
    .filter((p): p is Playlist => !!p);

  // Filtered playlists for "show all" view
  const filteredPlaylists = searchQuery
    ? allPlaylists.filter((p) =>
        p.title.toLowerCase().includes(searchQuery.toLowerCase()),
      )
    : allPlaylists;

  const handleAddToPlaylist = useCallback(
    async (playlist: Playlist) => {
      setError(null);
      setAddingTo(playlist.uuid);
      try {
        const added = await addTracksToPlaylist(
          playlist.uuid,
          trackIds,
          "SKIP",
        );
        pushRecentPlaylistId(playlist.uuid);
        setAddedTo((prev) => new Set([...prev, playlist.uuid]));
        const label =
          playlist.title.length > 25
            ? playlist.title.slice(0, 23) + "…"
            : playlist.title;
        const skipped = skippedIds(trackIds, added);

        if (skipped.length === 0) {
          showToast(
            trackIds.length > 1
              ? t("playlistPicker.addedTracksTo", {
                  count: trackIds.length,
                  playlist: label,
                })
              : t("playlistPicker.addedTo", { playlist: label }),
          );
        } else {
          const addDuplicates = async () => {
            try {
              await addTracksToPlaylist(playlist.uuid, skipped, "ADD");
              showToast(
                trackIds.length > 1
                  ? t("playlistPicker.addedTracksAgain", {
                      count: skipped.length,
                      playlist: label,
                    })
                  : t("playlistPicker.addedAgain", { playlist: label }),
              );
            } catch {
              showToast(
                t("common:addTracksFailed", { count: skipped.length }),
                "error",
              );
            }
          };
          showToast(
            added.length === 0
              ? t("playlistPicker.alreadyIn", { playlist: label })
              : t("playlistPicker.addedSomeTo", {
                  count: added.length,
                  playlist: label,
                  alreadyThere: t("playlistPicker.alreadyThere", {
                    count: skipped.length,
                  }),
                }),
            "info",
            DUPLICATE_TOAST_MS,
            {
              label:
                added.length === 0
                  ? t("playlistPicker.addAnyway")
                  : t("playlistPicker.addThemToo"),
              onClick: addDuplicates,
            },
          );
        }
        setTimeout(onClose, 500);
        // Reset so next open re-fetches all playlists
        setAllPlaylists([]);
      } catch {
        setError(t("common:addTracksFailed", { count: trackIds.length }));
      } finally {
        setAddingTo(null);
      }
    },
    [addTracksToPlaylist, trackIds, onClose, showToast, t],
  );

  // ── Playlist rows ──

  /** Compact row for the recent section (name + plus icon only) */
  const CompactPlaylistRow = ({ playlist }: { playlist: Playlist }) => {
    const isAdding = addingTo === playlist.uuid;
    const isAdded = addedTo.has(playlist.uuid);

    return (
      <button
        className="w-full flex items-center justify-between px-5 py-3 hover:bg-th-hl-faint transition-colors text-left group/row"
        onClick={() => handleAddToPlaylist(playlist)}
        disabled={isAdding || isAdded}
      >
        <span className="text-[14px] text-th-text-secondary truncate pr-3 group-hover/row:text-th-text-primary transition-colors">
          {playlist.title}
        </span>
        <div className="shrink-0 min-w-5 flex items-center justify-center">
          {isAdding ? (
            <Loader2 size={16} className="text-th-text-muted animate-spin" />
          ) : isAdded ? (
            <span className="-mx-2 whitespace-nowrap text-th-accent text-[11px] font-semibold">
              {t("playlistPicker.added")}
            </span>
          ) : (
            <Plus
              size={18}
              className="text-th-text-faint group-hover/row:text-th-text-primary transition-colors"
            />
          )}
        </div>
      </button>
    );
  };

  /** Rich row for the "show all" view (image + title + track count + plus icon) */
  const DetailedPlaylistRow = ({ playlist }: { playlist: Playlist }) => {
    const isAdding = addingTo === playlist.uuid;
    const isAdded = addedTo.has(playlist.uuid);

    return (
      <button
        className="w-full flex items-center gap-3 px-4 py-2.5 hover:bg-th-hl-faint transition-colors text-left group/row"
        onClick={() => handleAddToPlaylist(playlist)}
        disabled={isAdding || isAdded}
      >
        {/* Thumbnail */}
        <div className="w-10 h-10 shrink-0 rounded bg-th-surface-hover overflow-hidden">
          <TidalImage
            src={getTidalImageUrl(playlist.image, 160)}
            alt={playlist.title}
            type="playlist"
            className="w-full h-full"
          />
        </div>

        {/* Title + track count */}
        <div className="flex flex-col min-w-0 flex-1">
          <span className="text-[14px] text-th-text-secondary truncate group-hover/row:text-th-text-primary transition-colors leading-snug">
            {playlist.title}
          </span>
          <span className="text-[12px] text-th-text-faint leading-snug">
            {playlist.numberOfTracks != null || playlist.numberOfVideos != null
              ? playlistCountLabel(
                  playlist.numberOfTracks,
                  playlist.numberOfVideos,
                )
              : t("common:media.playlist")}
          </span>
        </div>

        {/* Action */}
        <div className="shrink-0 min-w-5 flex items-center justify-center">
          {isAdding ? (
            <Loader2 size={16} className="text-th-text-muted animate-spin" />
          ) : isAdded ? (
            <span className="-mx-2 whitespace-nowrap text-th-accent text-[11px] font-semibold">
              {t("playlistPicker.added")}
            </span>
          ) : (
            <Plus
              size={18}
              className="text-th-text-faint group-hover/row:text-th-text-primary transition-colors"
            />
          )}
        </div>
      </button>
    );
  };

  // ── Render ──

  return (
    <MenuPortal>
      {/* Context menu */}
      <div
        ref={menuRef}
        className="z-[9999] w-[320px] max-h-[420px] bg-th-surface rounded-xl border border-th-border-popover shadow-2xl shadow-black/60 overflow-hidden flex flex-col"
        style={style}
        onClick={(e) => e.stopPropagation()}
      >
        {showAll ? (
          /* ── Show-all view ── */
          <>
            {/* Search bar */}
            <div className="px-4 pt-4 pb-2">
              <div className="relative">
                <Search
                  size={14}
                  className="absolute left-3 top-1/2 -translate-y-1/2 text-th-text-faint"
                />
                <input
                  ref={searchRef}
                  type="text"
                  placeholder={t("playlistPicker.find")}
                  value={searchQuery}
                  onChange={(e) => setSearchQuery(e.target.value)}
                  className="w-full bg-th-inset text-th-text-primary text-[13px] pl-9 pr-8 py-2 rounded-md focus:outline-none placeholder-th-text-disabled"
                />
                {searchQuery && (
                  <button
                    className="absolute right-2.5 top-1/2 -translate-y-1/2 text-th-text-faint hover:text-th-text-primary"
                    onClick={() => setSearchQuery("")}
                  >
                    <X size={14} />
                  </button>
                )}
              </div>
            </div>

            {/* Back link */}
            <button
              className="px-5 py-2 text-[12px] text-th-text-primary hover:text-th-accent text-left transition-colors"
              onClick={() => {
                setShowAll(false);
                setSearchQuery("");
              }}
            >
              &larr; {t("common:back")}
            </button>

            {/* Filtered list */}
            <div className="flex-1 overflow-y-auto custom-scrollbar pb-2">
              {filteredPlaylists.length === 0 ? (
                <div className="px-5 py-8 text-center text-[13px] text-th-text-disabled">
                  {searchQuery
                    ? t("playlistPicker.noMatches")
                    : t("common:noPlaylists")}
                </div>
              ) : (
                filteredPlaylists.map((p) => (
                  <DetailedPlaylistRow key={p.uuid} playlist={p} />
                ))
              )}
            </div>
          </>
        ) : (
          /* ── Default view ── */
          <>
            {/* Create new playlist */}
            <button
              className="w-full flex items-center gap-3 px-5 py-4 hover:bg-th-hl-faint transition-colors"
              onClick={() => setShowCreateModal(true)}
            >
              <div className="w-8 h-8 rounded-full bg-th-inset flex items-center justify-center shrink-0">
                <Plus size={18} className="text-th-text-primary" />
              </div>
              <span className="text-[15px] text-th-text-primary font-medium">
                {t("playlistPicker.createNew")}
              </span>
            </button>

            {/* Show all playlists */}
            <button
              className="w-full flex items-center gap-3 px-5 py-3 hover:bg-th-hl-faint transition-colors"
              onClick={() => setShowAll(true)}
            >
              <span className="text-[14px] text-th-text-muted hover:text-th-text-primary transition-colors">
                {t("playlistPicker.showAll")}
              </span>
            </button>

            {/* RECENT section */}
            {recentPlaylists.length > 0 ? (
              <div className="flex flex-col mt-1 min-h-0">
                <div className="px-5 pt-2 pb-1">
                  <span className="text-[11px] font-bold text-th-text-muted uppercase tracking-[0.12em]">
                    {t("playlistPicker.recent")}
                  </span>
                </div>
                <div className="overflow-y-auto custom-scrollbar max-h-[240px] pb-2">
                  {recentPlaylists.map((p) => (
                    <CompactPlaylistRow key={p.uuid} playlist={p} />
                  ))}
                </div>
              </div>
            ) : allPlaylists.length > 0 ? (
              <div className="flex flex-col mt-1 min-h-0">
                <div className="px-5 pt-2 pb-1">
                  <span className="text-[11px] font-bold text-th-text-muted uppercase tracking-[0.12em]">
                    {t("playlistPicker.recent")}
                  </span>
                </div>
                <div className="overflow-y-auto custom-scrollbar max-h-[240px] pb-2">
                  {allPlaylists.slice(0, MAX_RECENT_PLAYLISTS).map((p) => (
                    <CompactPlaylistRow key={p.uuid} playlist={p} />
                  ))}
                </div>
              </div>
            ) : null}
          </>
        )}

        {/* Error bar */}
        {error && (
          <div className="px-5 py-2.5 bg-th-error/10 border-t border-th-error/20">
            <span className="text-[12px] text-th-error">{error}</span>
          </div>
        )}
      </div>

      {/* Create playlist modal (portal-like, rendered above everything) */}
      {showCreateModal && (
        <CreatePlaylistModal
          trackIds={trackIds}
          onClose={() => setShowCreateModal(false)}
          onCreated={(playlist) => {
            setAddedToFolder((prev) => {
              const next = new Map(prev);
              const list = next.get("root") ?? [];
              next.set("root", [
                ...list,
                {
                  kind: "playlist" as const,
                  data: { ...playlist, numberOfTracks: trackIds.length },
                },
              ]);
              return next;
            });
            setShowCreateModal(false);
            // Reset so next open re-fetches all playlists
            setAllPlaylists([]);
            onClose();
          }}
        />
      )}
    </MenuPortal>
  );
}
