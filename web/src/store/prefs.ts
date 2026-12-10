import { create } from 'zustand';

const AUTO_REVIEW_KEY = 'cutbot.prefs.autoReview';

function readAutoReview(): boolean {
  try {
    return localStorage.getItem(AUTO_REVIEW_KEY) === '1';
  } catch {
    return false;
  }
}

interface PrefsState {
  /**
   * After a rough cut is exported, start one review automatically. Off by
   * default: a review may call a model once, so it must be a deliberate choice.
   */
  autoReview: boolean;
  setAutoReview: (value: boolean) => void;
}

export const usePrefs = create<PrefsState>(set => ({
  autoReview: readAutoReview(),
  setAutoReview: value => {
    try {
      localStorage.setItem(AUTO_REVIEW_KEY, value ? '1' : '0');
    } catch {
      /* Private mode: the choice lasts for this session only. */
    }
    set({ autoReview: value });
  },
}));
