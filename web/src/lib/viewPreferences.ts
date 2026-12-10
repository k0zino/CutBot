/** The browser keeps local storage. The desktop keeps a small allowlist across sessions. */
export function viewPreference(name: string): string | null {
  try {
    return localStorage.getItem(name) ?? window.cutbotDesktop?.appearance?.initial[name] ?? null;
  } catch {
    return window.cutbotDesktop?.appearance?.initial[name] ?? null;
  }
}

export function setViewPreference(name: string, value: string): void {
  try {
    localStorage.setItem(name, value);
  } catch { /* Private browser session. */ }
  window.cutbotDesktop?.appearance?.save(name, value);
}
