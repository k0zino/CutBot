import { setViewPreference, viewPreference } from '@/lib/viewPreferences';
import { create } from 'zustand';
import { EN } from './messages.en';
import { PLAIN } from './copy';

export type Locale = 'zh' | 'en';

const STORAGE_KEY = 'cutbot.locale';

function readLocale(): Locale {
  return viewPreference(STORAGE_KEY) === 'en' ? 'en' : 'zh';
}

interface LocaleState {
  locale: Locale;
  setLocale: (locale: Locale) => void;
}

export const useLocale = create<LocaleState>(set => ({
  locale: readLocale(),
  setLocale: locale => {
    setViewPreference(STORAGE_KEY, locale);
    set({ locale });
  },
}));

/**
 * Translate by source string: the internal wording is the key, the plain
 * wording comes from the glossary (`copy.ts`) and English from the dictionary.
 * Anything missing degrades to the source text, so no raw key can ever leak.
 *
 * Call it while rendering — `App` remounts the tree when the locale changes,
 * which re-evaluates every call.
 */
export function t(source: string): string {
  const plain = PLAIN[source] ?? source;
  if (useLocale.getState().locale === 'zh') return plain;
  return EN[plain] ?? EN[source] ?? plain;
}
