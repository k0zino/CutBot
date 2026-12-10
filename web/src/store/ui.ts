import { create } from 'zustand';

export interface ToastItem {
  id: number;
  text: string;
}

export interface ConfirmRequest {
  id: number;
  title: string;
  message: string;
  label: string;
  danger: boolean;
  resolve: (accepted: boolean) => void;
}

interface UiState {
  toasts: ToastItem[];
  confirm: ConfirmRequest | null;
  toast: (text: string) => void;
  dismissToast: (id: number) => void;
  confirmAction: (title: string, message: string, label: string, danger?: boolean) => Promise<boolean>;
  settleConfirm: (accepted: boolean) => void;
}

let nextId = 1;

export const useUi = create<UiState>((set, get) => ({
  toasts: [],
  confirm: null,

  toast: text => {
    const id = nextId++;
    set(state => ({ toasts: [...state.toasts, { id, text }] }));
    setTimeout(() => get().dismissToast(id), 4500);
  },

  dismissToast: id => set(state => ({ toasts: state.toasts.filter(item => item.id !== id) })),

  confirmAction: (title, message, label, danger = false) => {
    // One question at a time: a second caller gets an immediate "no" instead of
    // stacking dialogs or silently replacing the pending answer.
    if (get().confirm) return Promise.resolve(false);
    return new Promise<boolean>(resolve => {
      set({ confirm: { id: nextId++, title, message, label, danger, resolve } });
    });
  },

  settleConfirm: accepted => {
    const pending = get().confirm;
    if (!pending) return;
    set({ confirm: null });
    pending.resolve(accepted);
  },
}));

export const toast = (text: string): void => useUi.getState().toast(text);
export const confirmAction = (title: string, message: string, label: string, danger?: boolean): Promise<boolean> =>
  useUi.getState().confirmAction(title, message, label, danger);
