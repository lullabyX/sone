import { useEffect, memo } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useAtom, useAtomValue } from "jotai";
import {
  Cast,
  Laptop,
  Radio,
  Check,
  X,
  RefreshCw,
} from "lucide-react";
import {
  availableDevicesAtom,
  activeDeviceAtom,
  isConnectModalOpenAtom,
  isScanningDevicesAtom,
  localDevice,
  type ConnectDevice,
} from "../atoms/tidalConnect";
import { currentTrackAtom, isPlayingAtom, userPausedAtom } from "../atoms/playback";
import { getInterpolatedPosition } from "../lib/playbackPosition";
import { pausedHandoffPendingAtom, receiverNowPlayingAtom } from "../atoms/tidalConnect";
import { usePlaybackActions } from "../hooks/usePlaybackActions";

export const TidalConnectModal = memo(function TidalConnectModal() {
  const [isOpen, setIsOpen] = useAtom(isConnectModalOpenAtom);
  const [devices, setDevices] = useAtom(availableDevicesAtom);
  const [activeDevice, setActiveDevice] = useAtom(activeDeviceAtom);
  const [isScanning, setIsScanning] = useAtom(isScanningDevicesAtom);
  const currentTrack = useAtomValue(currentTrackAtom);
  const isPlaying = useAtomValue(isPlayingAtom);
  const userPaused = useAtomValue(userPausedAtom);
  const [, setPausedHandoffPending] = useAtom(pausedHandoffPendingAtom);
  const receiverNowPlaying = useAtomValue(receiverNowPlayingAtom);
  const { playTrack } = usePlaybackActions();

  const refreshDevices = async () => {
    setIsScanning(true);
    try {
      await invoke("tidal_connect_start_discovery");
      const fetched = await invoke<ConnectDevice[]>(
        "tidal_connect_get_available_devices"
      );
      setDevices([localDevice, ...fetched]);
    } catch (err) {
      console.error("Failed to discover TIDAL Connect devices:", err);
    } finally {
      setIsScanning(false);
    }
  };

  useEffect(() => {
    if (isOpen) {
      refreshDevices();
      const interval = setInterval(refreshDevices, 3000);
      return () => {
        clearInterval(interval);
        invoke("tidal_connect_stop_discovery").catch(() => {});
      };
    }
  }, [isOpen]);

  if (!isOpen) return null;

  const handleSelect = async (device: ConnectDevice) => {
    // Mid-song handoff (native TIDAL Connect parity): capture the wall
    // position BEFORE selecting so the transfer resumes where Sone was
    // instead of restarting the track. Captured first: selecting stops
    // local audio. A paused cast transfers paused (receiver only: the
    // backend waits for the receiver's first confirmed play before the
    // pause lands - a pause during priming reads as a jam to the cast
    // watchdog); switching back to local while paused keeps the plain
    // replay behavior.
    const pausedReceiverTransfer = !device.isLocal && !!currentTrack && !isPlaying && userPaused;
    const transferring = !!currentTrack && (isPlaying || pausedReceiverTransfer);
    const handoffPositionSecs = transferring ? getInterpolatedPosition() : 0;
    try {
      await invoke("tidal_connect_select_device", {
        deviceId: device.id,
      });
      setActiveDevice(device);
      setIsOpen(false);
      if (transferring && currentTrack) {
        if (pausedReceiverTransfer) {
          // Arming the paused-handoff handshake: the backend waits for the
          // receiver's first confirmed play and emits; the AppInitializer
          // listener then pauses through the normal path. Cleared there and
          // on failure here so a stale flag never pauses a later cast.
          setPausedHandoffPending(true);
        }
        try {
          const result = await playTrack(currentTrack, {
            skipHistoryPush: true,
            startPositionSecs: handoffPositionSecs,
            startPaused: pausedReceiverTransfer,
          });
          // A refused play (filtered/unplayable) never starts the cast, so
          // the confirmed event will never fire and the flag must not
          // linger to pause some later unrelated cast.
          if (pausedReceiverTransfer && !result.ok) setPausedHandoffPending(false);
        } catch (playErr) {
          if (pausedReceiverTransfer) setPausedHandoffPending(false);
          throw playErr;
        }
      }
    } catch (err) {
      console.error("Failed to select device:", err);
    }
  };

  return (
    <div className="fixed inset-0 z-[100] flex items-center justify-center bg-black/60 backdrop-blur-xs select-none">
      <div className="w-[380px] bg-th-elevated border border-th-border-subtle rounded-xl shadow-2xl overflow-hidden p-5 animate-in fade-in zoom-in-95 duration-150">
        {/* Header */}
        <div className="flex items-center justify-between pb-3 border-b border-th-border-subtle">
          <div className="flex items-center gap-2">
            <Cast size={18} className="text-th-accent" />
            <h2 className="text-sm font-semibold text-th-text-primary">
              Connect to a Device
            </h2>
          </div>
          <div className="flex items-center gap-2">
            <button
              onClick={refreshDevices}
              className={`p-1 text-th-text-faint hover:text-th-text-primary rounded-md transition-colors ${
                isScanning ? "animate-spin text-th-accent" : ""
              }`}
              title="Refresh devices"
            >
              <RefreshCw size={14} />
            </button>
            <button
              onClick={() => setIsOpen(false)}
              className="p-1 text-th-text-faint hover:text-th-text-primary rounded-md transition-colors"
              title="Close"
            >
              <X size={16} />
            </button>
          </div>
        </div>

        {/* Device List */}
        <div className="mt-3 space-y-1.5 max-h-[280px] overflow-y-auto pr-1">
          {devices.map((device) => {
            const isSelected = activeDevice.id === device.id;
            return (
              <button
                key={device.id}
                onClick={() => handleSelect(device)}
                className={`w-full text-left p-3 rounded-lg flex items-center justify-between transition-colors border ${
                  isSelected
                    ? "bg-th-surface-hover border-th-accent/50 text-th-text-primary"
                    : "bg-th-surface hover:bg-th-surface-hover border-transparent text-th-text-secondary"
                }`}
              >
                <div className="flex items-center gap-3 min-w-0">
                  <div
                    className={`p-2 rounded-md ${
                      isSelected
                        ? "text-th-accent bg-th-accent/10"
                        : "text-th-text-faint bg-th-elevated"
                    }`}
                  >
                    {device.isLocal ? (
                      <Laptop size={16} />
                    ) : (
                      <Radio size={16} />
                    )}
                  </div>
                  <div className="min-w-0">
                    <div className="text-xs font-medium truncate text-th-text-primary">
                      {device.name}
                    </div>
                    <div className="text-[11px] text-th-text-faint truncate">
                      {device.modelName}
                      {!device.isLocal && ` (${device.host})`}
                    </div>
                  </div>
                </div>

                {isSelected && (
                  <div className="flex items-center gap-1 text-[11px] font-medium text-th-accent">
                    <Check size={14} />
                    <span>Listening</span>
                  </div>
                )}
              </button>
            );
          })}
        </div>

        {/* Receiver-state adoption: the selected receiver was already playing
            its own content when selected. Sone surfaces it from the session's
            WS notifications (any TIDAL Connect receiver), but its own queue
            is the receiver's - start playback from Sone to take over. Hidden
            once a Sone track is loaded because playback then routes through
            the normal cast path. */}
        {receiverNowPlaying && !currentTrack && !activeDevice.isLocal && (
          <div className="mt-3 px-3 py-2 rounded-lg bg-th-surface border border-th-border-subtle text-[11px] text-th-text-faint leading-relaxed">
            <span className="text-th-text-primary font-medium">
              {activeDevice.name}
            </span>{" "}
            is {receiverNowPlaying.status === "play" ? "playing" : "paused on"}{" "}
            {receiverNowPlaying.title
              ? `${receiverNowPlaying.title}${receiverNowPlaying.artist ? ` — ${receiverNowPlaying.artist}` : ""}`
              : "another source"}
            . Start playback from Sone to take over.
          </div>
        )}

        {/* Footer info */}
        <div className="mt-4 pt-3 border-t border-th-border-subtle text-[11px] text-th-text-faint flex items-center justify-between">
          <span>TIDAL Connect Network Protocol</span>
          <span className="font-mono text-[10px]">mdns-sd</span>
        </div>
      </div>
    </div>
  );
});

export default TidalConnectModal;
