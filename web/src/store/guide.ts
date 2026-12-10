import { setViewPreference, viewPreference } from '@/lib/viewPreferences';
import { create } from 'zustand';

interface GuideState {
  open: boolean;
  /** Bumped on every open so the steps re-evaluate against fresh state. */
  generation: number;
  openGuide: () => void;
  closeGuide: () => void;
}

const SEEN_KEY = 'cutbot.guide.seen';

/** First-run guide: opened once automatically, then from the title bar. */
export const useGuide = create<GuideState>(set => ({
  open: false,
  generation: 0,
  openGuide: () => set(state => ({ open: true, generation: state.generation + 1 })),
  closeGuide: () => set({ open: false }),
}));

export function guideSeen(): boolean {
  return viewPreference(SEEN_KEY) === '1';
}

export function markGuideSeen(): void {
  setViewPreference(SEEN_KEY, '1');
}
