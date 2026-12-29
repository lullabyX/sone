import { atom } from "jotai";
import { atomWithStorage } from "jotai/utils";

export interface CastDevice {
  id: string;
  name: string;
  model: string | null;
  host: string;
  port: number;
}

export const castDevicesAtom = atom<CastDevice[]>([]);
/** null = this computer */
export const castTargetAtom = atom<CastDevice | null>(null);
export const castReceiverAtom = atom<"sone" | "default" | null>(null);

interface CastVolumeControl {
  /** The step the device's own volume buttons take. */
  step: number | null;
  /** The device's volume can't be changed. */
  fixed: boolean;
}
export const NO_CAST_VOLUME_CONTROL: CastVolumeControl = {
  step: null,
  fixed: false,
};
export const castVolumeControlAtom = atom<CastVolumeControl>(
  NO_CAST_VOLUME_CONTROL,
);
/** Persisted so quitting while casting never leaves the device's level as SONE's. */
export const localVolumeBeforeCastAtom = atomWithStorage<number | null>(
  "sone.localVolumeBeforeCast.v1",
  null,
  undefined,
  { getOnInit: true },
);
