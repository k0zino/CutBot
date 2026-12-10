import { TICKS_PER_SECOND } from '@/lib/format';
import { useLive } from '@/store/live';
import { getPlayer, setPendingSeek } from './player';

/** Timeline clicks and markers land here: live sessions drive FilmCraft, exports seek the video. */
export function seekToTicks(ticks: number): void {
  const session = useLive.getState().session;
  if (session) {
    if (Number.isSafeInteger(ticks)) void useLive.getState().drive({ action: 'seek', ticks });
    return;
  }
  const video = getPlayer();
  const seconds = ticks / TICKS_PER_SECOND;
  if (video && Number.isFinite(video.duration)) video.currentTime = Math.min(video.duration, seconds);
  else setPendingSeek({ seconds, resume: false });
}

export const secondsToTicks = (seconds: number): number => Math.round(seconds * TICKS_PER_SECOND);
