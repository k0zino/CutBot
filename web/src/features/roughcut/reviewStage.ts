import { create } from 'zustand';
import type { DetailRequest } from './CutSummary';

/**
 * The review film belongs to the monitor, not to the conversation. The card in
 * the side panel only asks for a seek or a frame inspection; this registry is
 * how it reaches the <video> the monitor renders. Mirrors `studio/player.ts`.
 */
let player: HTMLVideoElement | null = null;
let pendingSeek: { time: number; playing: boolean } | null = null;

export function setReviewPlayer(element: HTMLVideoElement | null): void {
  player = element;
}

export function getReviewPlayer(): HTMLVideoElement | null {
  return player;
}

export function hasReviewSeek(): boolean {
  return pendingSeek !== null;
}

/** A seek requested before metadata arrived is applied on `loadedmetadata`. */
export function takeReviewSeek(): { time: number; playing: boolean } | null {
  const pending = pendingSeek;
  pendingSeek = null;
  return pending;
}

export function setReviewSeek(seek: { time: number; playing: boolean } | null): void {
  pendingSeek = seek;
}

/** Jump the review film to `seconds` and play from there. */
export function seekReview(seconds: number, playing = true): void {
  const element = player;
  if (!element) return;
  const time = Math.max(0, seconds);
  if (element.readyState < 1) {
    pendingSeek = { time, playing };
    return;
  }
  element.currentTime = Math.min(time, element.duration);
  if (playing) void element.play().catch(() => {});
}

interface ReviewStageState {
  /** Frame inspection requested from the cut summary; rendered in the monitor. */
  detail: DetailRequest | null;
  inspect: (request: DetailRequest | null) => void;
}

export const useReviewStage = create<ReviewStageState>(set => ({
  detail: null,
  inspect: detail => set({ detail }),
}));
