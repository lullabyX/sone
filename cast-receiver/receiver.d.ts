interface PlayerManagerLike {
  getMediaInformation(): { metadata?: unknown } | null;
  setMediaInformation(info: { metadata?: unknown }): void;
}

export function applyPlayMetadata<T>(
  data: T,
  playerManager: PlayerManagerLike,
): T;
