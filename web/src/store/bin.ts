import { create } from 'zustand';

/** Bin filters live here so the footage finder can push a search into the bin. */
interface BinState {
  query: string;
  kind: string;
  setQuery: (query: string) => void;
  setKind: (kind: string) => void;
}

export const useBin = create<BinState>(set => ({
  query: '',
  kind: '',
  setQuery: query => set({ query }),
  setKind: kind => set({ kind }),
}));
