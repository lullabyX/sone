export function applyPlayMetadata(data, playerManager) {
  const metadata = data?.customData?.metadata;
  if (metadata) {
    const info = playerManager.getMediaInformation();
    if (info) {
      info.metadata = metadata;
      playerManager.setMediaInformation(info);
    }
  }
  return data;
}

const cast = globalThis.window?.cast;
if (cast) {
  const context = cast.framework.CastReceiverContext.getInstance();
  const playerManager = context.getPlayerManager();
  playerManager.setMessageInterceptor(
    cast.framework.messages.MessageType.PLAY,
    (data) => applyPlayMetadata(data, playerManager),
  );
  context.start();
}
