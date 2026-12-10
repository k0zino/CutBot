import type { DialoguePair, DialogueTask, FrameSpan } from '@/lib/types';
import { t } from '@/lib/i18n';

/**
 * Every coordinate in this dialog is an integer frame on the sequence clock.
 * Seconds exist only for browser playback and for the labels the operator reads.
 */

export const range = (span: FrameSpan): string => `[${span.start_frame}, ${span.end_frame})`;

export const length = (span: FrameSpan): number => span.end_frame - span.start_frame;

export const seconds = (task: DialogueTask, frame: number): number =>
  (frame * task.frame_rate.den) / task.frame_rate.num;

export const time = (task: DialogueTask, frame: number): string => `${seconds(task, frame).toFixed(2)}${t(' 秒')}`;

/** Every lane uses the original clock, including the scrubber during an audition. */
export const percent = (task: DialogueTask, frame: number): string => `${(100 * frame) / task.frames}%`;

/** An empty or malformed number field is not a frame. */
export const parseFrame = (text: string): number => (text.trim() === '' ? Number.NaN : Number(text));

export const pauseLabel = (task: DialogueTask, span: FrameSpan): string =>
  `${time(task, span.start_frame)} – ${time(task, span.end_frame)} · ${range(span)}`;

export const pairLine = (label: string, pairs: DialoguePair[]): string =>
  `${label} · ${pairs.map(pair => `V#${pair.video} / A#${pair.audio} ${range(pair.span)}`).join('，')}`;

export const codexPrompt = (task: DialogueTask): string =>
  task.share
    ? `${t('请用 $cutbot-dialogue，通过 CutBot MCP 的 get_dialogue_task 定位对白和停顿，按我的要求用 propose_dialogue_cut 生成待审版本。\\nproject_id=')}${task.project_id}\nexpected_revision=${task.revision}\ntask_id=${task.id}${t('\\n我的要求是 ')}`
    : '';

/** Quiet intervals behind the envelope, in the 1000 × 48 user space of the map. */
export function quietBandPath(task: DialogueTask): string {
  if (!task.frames) return '';
  return task.pauses
    .map(span => {
      const x = (1000 * span.start_frame) / task.frames;
      return `M${x} 0h${(1000 * length(span)) / task.frames}v48H${x}Z`;
    })
    .join(' ');
}

/** One vertical tick per bucket; the envelope stays a `path` so the script can read it. */
export function envelopePath(task: DialogueTask): string {
  const data = task.waveform ?? [];
  // Keep a non-empty `d` even before an analysis exists so the element never looks broken.
  if (!data.length) return 'M0 24H1000';
  const peak = Math.max(1, ...data);
  return data
    .map((amp, index) => {
      const h = Math.max(0.6, Math.sqrt(amp / peak) * 21);
      return `M${(1000 * (index + 0.5)) / data.length} ${24 - h}v${h * 2}`;
    })
    .join(' ');
}

/** The middle half of a pause, never shorter than one frame. */
export function middleHalf(span: FrameSpan): FrameSpan {
  const remove = Math.max(1, Math.floor(length(span) / 2));
  const start = span.start_frame + Math.floor((length(span) - remove) / 2);
  return { start_frame: start, end_frame: start + remove };
}
