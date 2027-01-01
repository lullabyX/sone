import { useEffect, useState, useSyncExternalStore } from "react";
import {
  isPlaybackLoading,
  subscribePlaybackLoading,
} from "../../lib/playbackPosition";

const BETWEEN_SONGS_MS = 1000;

/** `isOn`, but stays true between two songs, when nothing plays for a moment. */
export function useAcrossSongs(isOn: boolean): boolean {
  const isLoading = useSyncExternalStore(
    subscribePlaybackLoading,
    isPlaybackLoading,
  );
  const [wasJustOn, setWasJustOn] = useState(isOn);
  if (isOn && !wasJustOn) setWasJustOn(true);
  useEffect(() => {
    if (isOn || isLoading) return;
    const timer = setTimeout(() => setWasJustOn(false), BETWEEN_SONGS_MS);
    return () => clearTimeout(timer);
  }, [isOn, isLoading]);
  return isOn || wasJustOn;
}
