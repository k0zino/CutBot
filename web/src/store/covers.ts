import { create } from 'zustand';
import type { CoverTarget } from '@/lib/types';

interface CoversState {
  /** Set when the studio asks for a cover; the dialog reads it on open. */
  target: CoverTarget | null;
  open: (target: CoverTarget) => void;
  close: () => void;
}

export const useCovers = create<CoversState>(set => ({
  target: null,
  open: target => set({ target }),
  close: () => set({ target: null }),
}));
