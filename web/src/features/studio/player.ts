import { markerTicks } from '@/lib/format';

/**
 * The monitor's <video> is the single playback clock for the studio. Imperative
 * code (markers, covers, timeline clicks) reaches it through this registry
 * instead of threading refs through the tree. Kept free of store imports so
 * every module can depend on it.
 */
let player: HTMLVideoElement | null = null;
let pendingSeek: { seconds: number; resume: boolean } | null = null;

export function setPlayer(element: HTMLVideoElement | null): void {
  player = element;
}

export function getPlayer(): HTMLVideoElement | null {
  return player;
}

/** A seek requested before metadata arrived is applied on `loadedmetadata`. */
export function takePendingSeek(): { seconds: number; resume: boolean } | null {
  const pending = pendingSeek;
  pendingSeek = null;
  return pending;
}

export function setPendingSeek(seek: { seconds: number; resume: boolean } | null): void {
  pendingSeek = seek;
}

/** Integer ticks for the current frame, or null when there is no usable media. */
export function playheadTicks(): bigint | null {
  if (!player || player.seeking || !Number.isFinite(player.duration) || player.duration <= 0 || player.error) {
    return null;
  }
  return markerTicks(player.currentTime.toFixed(9));
}
