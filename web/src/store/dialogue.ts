import { create } from 'zustand';

interface DialogueState {
  open: boolean;
  /** Bumped on every open so the dialog can re-read the task from scratch. */
  generation: number;
  openDialog: () => void;
  close: () => void;
}

export const useDialogue = create<DialogueState>(set => ({
  open: false,
  generation: 0,
  openDialog: () => set(state => ({ open: true, generation: state.generation + 1 })),
  close: () => set({ open: false }),
}));
