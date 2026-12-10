/** Minimal class joiner: falsy values drop out, no Tailwind merge needed here. */
export function cn(...parts: (string | false | null | undefined)[]): string {
  return parts.filter(Boolean).join(' ');
}
