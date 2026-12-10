import { MS, subtitleClock } from '@/lib/format';
import type { SubtitleCatalog, SubtitleCue, SubtitleRaw, SubtitleReview, SubtitleSpeaker } from '@/lib/types';
import { t } from '@/lib/i18n';

export const subtitlePath = (id: string): string => `/api/subtitles/${id}`;

/** The one sentence that tells the operator whether a local transcription can run. */
export function engineSentence(engine: SubtitleCatalog['engine']): string {
  if (engine.state === 'configured') return `Whisper · ${engine.model}${t(' · 本机运行，未自动调用')}`;
  if (engine.state === 'cli_missing') return t('未找到 whisper-cli；可设置 CUTBOT_WHISPER_CLI。已有字幕仍可审阅。');
  return t('未配置本机模型文件；请设置 CUTBOT_WHISPER_MODEL，重启 CutBot。');
}

export const reviewMeta = (review: SubtitleReview): string =>
  `${subtitleClock(review.duration_ticks)} · ${review.language} · ${review.model} · R${review.revision}${t(' · 未写入剪辑工程')}`;

export const rawListText = (review: SubtitleReview): string =>
  review.raw
    .map(row => `${subtitleClock(row.source_start_ms * MS)} – ${subtitleClock(row.source_end_ms * MS)}\n${row.text}`)
    .join('\n\n') || t('引擎没有返回听写；可试听并手动补写。');

/** Why a cue still needs a human ear, in the words the operator reads. */
export function flags(cue: SubtitleCue, raw?: SubtitleRaw): string[] {
  const duration = (cue.end_ticks - cue.start_ticks) / (1000 * MS);
  const text = cue.text.replace(/\s/g, '');
  const reasons = [
    raw?.low_confidence ? t('低置信') : '',
    /\d/.test(text) ? t('含数字') : '',
    duration < 0.5 || duration > 7 ? t('时长') : '',
    text.length / duration > 17 || cue.text.split('\n').length > 2 ? t('阅读速度或行数') : '',
  ];
  return reasons.filter(Boolean);
}

export interface CueRow {
  index: number;
  cue: SubtitleCue;
  reasons: string[];
  needsReview: boolean;
}

/**
 * Rows for the cue list, plus the pending count that is always counted over the
 * whole review even while the "只看待复核" filter hides rows.
 */
export function cueRows(review: SubtitleReview, filtered: boolean): { rows: CueRow[]; pending: number } {
  let pending = 0;
  const rows: CueRow[] = [];
  for (const [index, cue] of review.cues.entries()) {
    const reasons = flags(cue, cue.raw_index == null ? undefined : review.raw[cue.raw_index]);
    const needsReview = reasons.length > 0 && !cue.reviewed;
    if (needsReview) pending++;
    if (filtered && !needsReview) continue;
    rows.push({ index, cue, reasons, needsReview });
  }
  return { rows, pending };
}

/** Colours offered for a speaker; any `#rrggbb` is accepted by the harness. */
export const SPEAKER_COLORS = ['#4c7dff', '#8b5cf6', '#2fbf71', '#e0a93f', '#f0597a', '#22b8cf', '#f97316', '#a3a3a3'];

export const speakerOf = (review: SubtitleReview, cue: SubtitleCue): SubtitleSpeaker | undefined =>
  cue.speaker == null ? undefined : review.speakers.find(speaker => speaker.id === cue.speaker);

export const nextSpeakerId = (speakers: SubtitleSpeaker[]): number =>
  speakers.reduce((max, speaker) => Math.max(max, speaker.id), 0) + 1;

/** A person nobody has named yet still reads as a person, not as a number. */
export const speakerLabel = (speaker: SubtitleSpeaker): string => speaker.name.trim() || `#${speaker.id}`;
