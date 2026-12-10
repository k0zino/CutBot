import { setViewPreference, viewPreference } from '@/lib/viewPreferences';
import { create } from 'zustand';

export type Theme = 'dark' | 'light';
export const ACCENTS = [
  { id: 'copper', label: '赤陶' },
  { id: 'blue', label: '蓝' },
  { id: 'violet', label: '紫' },
  { id: 'green', label: '绿' },
  { id: 'amber', label: '琥珀' },
  { id: 'rose', label: '玫红' },
] as const;
export type Accent = typeof ACCENTS[number]['id'];

const THEME_KEY = 'cutbot.theme';
const ACCENT_KEY = 'cutbot.accent';

function read<T extends string>(key: string, fallback: T, allowed: readonly T[]): T {
  const value = viewPreference(key) as T | null;
  return value && allowed.includes(value) ? value : fallback;
}

function apply(theme: Theme, accent: Accent): void {
  const root = document.documentElement;
  root.dataset.theme = theme;
  root.dataset.accent = accent;
}

interface ThemeState {
  theme: Theme;
  accent: Accent;
  setTheme: (theme: Theme) => void;
  setAccent: (accent: Accent) => void;
}

export const useTheme = create<ThemeState>((set, get) => ({
  theme: read<Theme>(THEME_KEY, 'dark', ['dark', 'light']),
  accent: read<Accent>(ACCENT_KEY, 'copper', ACCENTS.map(item => item.id)),
  setTheme: theme => {
    setViewPreference(THEME_KEY, theme);
    apply(theme, get().accent);
    set({ theme });
  },
  setAccent: accent => {
    setViewPreference(ACCENT_KEY, accent);
    apply(get().theme, accent);
    set({ accent });
  },
}));

/** Call before the first render so the stored theme is on screen immediately. */
export function applyStoredTheme(): void {
  apply(useTheme.getState().theme, useTheme.getState().accent);
}
