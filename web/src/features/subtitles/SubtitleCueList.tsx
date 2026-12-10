import { Play } from '@/components/icons';
import { Badge } from '@/components/ui/surfaces';
import { cn } from '@/lib/cn';
import { subtitleClock } from '@/lib/format';
import type { SubtitleReview, SubtitleSpeaker } from '@/lib/types';
import type { CueRow } from './subtitleModel';
import { t } from '@/lib/i18n';

type Gap = SubtitleReview['gaps'][number];

interface CueListProps {
  rows: CueRow[];
  speakers: SubtitleSpeaker[];
  /** The "只看待复核" filter is on, which changes the empty text. */
  filtered: boolean;
  activeIndex: number | null;
  disabled: boolean;
  onSelect: (index: number) => void;
}

const ROW = 'row-interactive flex w-full flex-wrap items-start gap-x-2.5 gap-y-1 rounded-md px-2 py-1.5 text-start text-xs';
const TIME = 'font-mono text-[11px] tabular-nums text-fg-3';

/** Time-ordered cue rows: timecode, text, and the review state underneath. */
export function SubtitleCueList({ rows, speakers, filtered, activeIndex, disabled, onSelect }: CueListProps) {
  return (
    <div id="subtitleCueList" className="grid max-h-[min(48dvh,402px)] min-h-[96px] content-start gap-0.5 overflow-auto p-1.5">
      {rows.length ? (
        rows.map(row => {
          const active = activeIndex === row.index;
          return (
            <button
              key={row.index}
              type="button"
              disabled={disabled}
              aria-current={active ? 'true' : undefined}
              onClick={() => onSelect(row.index)}
              className={cn(
                ROW,
                'hover:bg-hover disabled:text-fg-disabled',
                active && 'bg-active hover:bg-active',
              )}
            >
              <code className={TIME}>{subtitleClock(row.cue.start_ticks)}</code>
              <span className="min-w-[60%] flex-1 break-words text-fg">{row.cue.text.replace(/\n/g, ' ')}</span>
              {(() => {
                const speaker = row.cue.speaker == null ? undefined : speakers.find(item => item.id === row.cue.speaker);
                if (!speaker) return null;
                return (
                  <span className="flex flex-none items-center gap-1 text-[11px] text-fg-2">
                    <span className="size-2 rounded-full" style={{ background: speaker.color }} aria-hidden="true" />
                    {speaker.name.trim() || `#${speaker.id}`}
                  </span>
                );
              })()}
              {row.needsReview ? (
                <>
                  <Badge tone="warn">{t('待复核')}</Badge>
                  <small className="basis-full text-[11px] text-warn">{row.reasons.join(' · ')}</small>
                </>
              ) : row.cue.reviewed ? (
                <small className="basis-full text-[11px] text-fg-3">{t('已听审')}</small>
              ) : null}
            </button>
          );
        })
      ) : (
        <p className="px-2 py-6 text-center text-xs text-fg-3">
          {filtered ? t('没有标记为待复核的字幕段。') : t('没有识别出字幕。可以试听音轨并补写。')}
        </p>
      )}
    </div>
  );
}

interface GapListProps {
  gaps: Gap[];
  disabled: boolean;
  onAudition: (gap: Gap) => void;
}

/** Loud ranges the raw transcript never covered; each row auditions and prefills a cue. */
export function SubtitleGapList({ gaps, disabled, onAudition }: GapListProps) {
  return (
    <div id="subtitleGapList" className="grid max-h-[135px] content-start gap-0.5 overflow-auto py-1.5">
      {gaps.map(gap => (
        <button
          key={`${gap.start_ticks}-${gap.end_ticks}`}
          type="button"
          disabled={disabled}
          title={t('试听这里，也可补写一条字幕')}
          onClick={() => onAudition(gap)}
          className={cn(ROW, 'items-center hover:bg-hover disabled:text-fg-disabled')}
        >
          <Play className="size-3 flex-none text-fg-3" aria-hidden="true" />
          <code className={cn(TIME, 'text-fg-2')}>{`${subtitleClock(gap.start_ticks)} – ${subtitleClock(gap.end_ticks)}`}</code>
        </button>
      ))}
    </div>
  );
}
