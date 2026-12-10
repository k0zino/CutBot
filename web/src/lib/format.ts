import type { FrameRate } from './types';
import { t } from './i18n';

/** The harness clock: 254 016 000 000 ticks per second, exactly. */
export const TICKS = 254016000000n;
export const TICKS_PER_SECOND = 254016000000;
/** One millisecond in ticks, used by the subtitle sidecar. */
export const MS = 254016000;

export const dateFormat = new Intl.DateTimeFormat('zh-CN', {
  month: '2-digit',
  day: '2-digit',
  hour: '2-digit',
  minute: '2-digit',
});

export function timecode(seconds: number): string {
  const total = Number.isFinite(seconds) ? Math.max(0, Math.round(seconds * 1000)) : 0;
  const whole = Math.floor(total / 1000);
  return `${String(Math.floor(whole / 60)).padStart(2, '0')}:${String(whole % 60).padStart(2, '0')}.${String(total % 1000).padStart(3, '0')}`;
}

/** Exact decimal seconds from integer ticks, without floating point. */
export function decimalSeconds(ticks: bigint, places: number): string {
  const scale = 10n ** BigInt(places);
  const fraction = ((ticks % TICKS) * scale) / TICKS;
  const text = fraction.toString().padStart(places, '0').replace(/0+$/, '');
  return `${ticks / TICKS}${text ? `.${text}` : ''}`;
}

export const secondsFromTicks = (ticks: number | string): string => decimalSeconds(BigInt(ticks), 3);

/** Whole-second clock `mm:ss`, for viewers with no known frame rate. */
export function clock(seconds: number): string {
  const total = Number.isFinite(seconds) ? Math.max(0, Math.floor(seconds)) : 0;
  return `${String(Math.floor(total / 60)).padStart(2, '0')}:${String(total % 60).padStart(2, '0')}`;
}

/**
 * Editing timecode `HH:MM:SS:FF`. Native editors count frames, so the frame
 * field uses the nominal integer rate (29.97 shows 30 frames per second).
 * Falls back to whole seconds `mm:ss` when the sequence rate is unknown: a
 * transport clock does not need milliseconds.
 */
export function smpte(seconds: number, rate?: FrameRate | null): string {
  if (!rate || !Number.isFinite(rate.num) || !Number.isFinite(rate.den) || rate.num <= 0 || rate.den <= 0) {
    return clock(seconds);
  }
  const nominal = Math.max(1, Math.round(rate.num / rate.den));
  const total = Math.max(0, Math.floor((seconds * rate.num) / rate.den + 1e-6));
  const pad = (value: number) => String(value).padStart(2, '0');
  const frames = total % nominal;
  const secs = Math.floor(total / nominal) % 60;
  const mins = Math.floor(total / (nominal * 60)) % 60;
  const hours = Math.floor(total / (nominal * 3600));
  return `${pad(hours)}:${pad(mins)}:${pad(secs)}:${pad(frames)}`;
}

/** Ticks in one frame of a rational rate, or null when the rate is unusable. */
export function frameTicks(rate?: FrameRate | null): number | null {
  if (!rate || !Number.isSafeInteger(rate.num) || !Number.isSafeInteger(rate.den) || rate.num <= 0 || rate.den <= 0) {
    return null;
  }
  const dividend = TICKS * BigInt(rate.den);
  return dividend % BigInt(rate.num) === 0n ? Number(dividend / BigInt(rate.num)) : null;
}

/** Playback uses browser seconds; convert the decimal entered for an edit to integer ticks. */
export function markerTicks(value: string): bigint | null {
  const part = /^(\d+)(?:[.,](\d{1,9}))?$/.exec(value.trim());
  if (!part) return null;
  const fraction = part[2] || '';
  const scale = 10n ** BigInt(fraction.length);
  return BigInt(part[1]) * TICKS + (BigInt(fraction || '0') * TICKS + scale / 2n) / scale;
}

/** Rounded-up mm:ss, used on media thumbnails. */
export function clockDuration(ticks?: number | string): string {
  if (!ticks) return '';
  const seconds = Math.ceil(Number(ticks) / TICKS_PER_SECOND);
  return [Math.floor(seconds / 60), seconds % 60].map(v => String(v).padStart(2, '0')).join(':');
}

export const elapsed = (frame: number, rate: FrameRate): number => (frame * rate.den) / rate.num;

export const secondsAt = (frame: number, rate: FrameRate): string =>
  `${Math.round(elapsed(frame, rate) * 1000) / 1000}${t(' 秒')}`;

export const rateLabel = (rate: FrameRate): string =>
  `${rate.den === 1 ? rate.num : `${rate.num}/${rate.den}`} fps`;

export function encodingLabel(encoding: any): string {
  if (encoding?.limit) return `${t('上限 ')}${encoding.limit.mib} MiB`;
  return (
    ({ publish: t('发布 · CRF 18'), compact: t('小文件 · CRF 24'), master: t('高画质 · CRF 14') } as Record<string, string>)[encoding] ??
    t('旧版编码')
  );
}

export const gcd = (a: number, b: number): number => (b ? gcd(b, a % b) : a);

export const sizeLabel = (size: { width?: number; height?: number }): string => `${size.width} × ${size.height}`;

/* --- subtitle sidecar helpers ------------------------------------------ */

export const subtitleSeconds = (ticks: number): string => (Math.floor(ticks / MS) / 1000).toFixed(3);

export function subtitleClock(ticks: number): string {
  const ms = Math.floor(Math.abs(ticks) / MS);
  return `${ticks < 0 ? '−' : ''}${String(Math.floor(ms / 60000)).padStart(2, '0')}:${((ms % 60000) / 1000).toFixed(3).padStart(6, '0')}`;
}

/** "12.5" → ticks, or -1 when the text is not a plain decimal with ≤3 places. */
export function parseSubtitleTime(value: string): number {
  const match = /^(\d{1,3})(?:\.(\d{1,3}))?$/.exec(value.trim());
  return match ? (+match[1] * 1000 + +(match[2] || '').padEnd(3, '0')) * MS : -1;
}
