import { useEffect } from 'react';
import { PAGES, useApp, type Page } from '@/store/app';

export function readPage(): Page {
  const requested = location.hash.slice(1);
  return (PAGES as readonly string[]).includes(requested) ? (requested as Page) : 'projects';
}

export function goTo(page: Page): void {
  if (location.hash.slice(1) !== page) location.hash = page;
  useApp.getState().setPage(page);
}

/** Keeps the store in sync with the address bar; the shell renders from the store. */
export function useHashRoute(): Page {
  const page = useApp(state => state.page);
  useEffect(() => {
    const sync = () => useApp.getState().setPage(readPage());
    sync();
    window.addEventListener('hashchange', sync);
    return () => window.removeEventListener('hashchange', sync);
  }, []);
  return page;
}
