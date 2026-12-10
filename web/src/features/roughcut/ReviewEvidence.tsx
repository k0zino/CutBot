import { useRef } from 'react';
import { Button } from '@/components/ui/Button';
import { narrationReviewBus } from '@/lib/bus';
import { elapsed, secondsAt } from '@/lib/format';
import type { ReviewFinding, RoughCutRun } from '@/lib/types';
import { t } from '@/lib/i18n';
import { useApp, useLocked } from '@/store/app';
import { useRoughCut } from '@/store/roughcut';
import { getReviewPlayer, seekReview } from './reviewStage';

function FindingList({
  heading,
  text,
  items,
  label,
  onSeek,
}: {
  heading: string;
  text: string;
  items: ReviewFinding[];
  label: (frame: number) => string;
  onSeek: (frame: number) => void;
}) {
  return (
    <details className="cut-summary rounded-lg bg-accent-soft px-3 py-2" open>
      <summary className="cursor-pointer text-[13px] font-medium">
        {t(heading)} · {items.length}
      </summary>
      <p className="mt-1 text-xs text-fg-2">{t(text)}</p>
      <ul className="mt-2 grid gap-2">
        {items.map((finding, index) => (
          <li key={`${finding.frame}-${index}`} className="grid grid-cols-[auto_1fr] items-start gap-2.5 break-words">
            <button
              type="button"
              title={`${t('从第 ')}${finding.frame}${t(' 帧前半秒播放')}`}
              onClick={() => onSeek(finding.frame)}
              className="btn inline-flex h-[var(--control-md)] items-center rounded-md border border-line bg-raised px-2 font-mono text-xs tabular-nums hover:border-line-strong hover:bg-active"
            >
              {label(finding.frame)}
            </button>
            <div className="min-w-0">
              <strong className="block text-[13px] font-medium">{finding.problem}</strong>
              <p className="text-xs text-fg-2">{finding.suggestion}</p>
            </div>
          </li>
        ))}
      </ul>
    </details>
  );
}

/** Review evidence: the exported film plus local, delivery and model findings. */
export function ReviewEvidence({ run, local = false }: { run: RoughCutRun; local?: boolean }) {
  const review = run.review;
  const selectedFrame = useRef<number | undefined>(undefined);
  const locked = useLocked();
  const at = (frame: number) => secondsAt(frame, run.frame_rate);

  if (!review) {
    return (
      <section id="reviewEvidence" hidden className="grid gap-2">
        <div id="reviewFindings" className="grid gap-2" />
      </section>
    );
  }

  const comparison = local ? undefined : review.comparison;
  const narrated = comparison?.kind === 'narration';
  // The film itself plays in the monitor; a finding only asks it to jump there.
  const seek = (frame: number) => {
    selectedFrame.current = frame;
    seekReview(elapsed(frame, run.frame_rate) - 0.5);
  };

  const deliveryItems: ReviewFinding[] = [];
  if (review.delivery_check && review.original.delivery) {
    const check = review.delivery_check;
    const original = review.original.delivery;
    if (original.duration_ms) {
      deliveryItems.push({
        frame: 0,
        problem: `${t('精确片长 ')}${at(review.frames)}`,
        suggestion: `${t('成片已解码 ')}${review.frames}${t(' 帧')}`,
      });
    }
    if (original.end_title) {
      deliveryItems.push({
        frame: review.frames - check.end_title_frames,
        problem: `${t('片尾「')}${original.end_title.text}」`,
        suggestion: `${t('工程中连续显示 ')}${at(check.end_title_frames)}${t(' 至片尾，请检查可读性')}`,
      });
    }
    original.keep_voice.forEach((line, index) =>
      deliveryItems.push({
        frame: check.voice_starts[index],
        problem: `${t('原话「')}${line.quote}」`,
        suggestion: t('原声区间完整，点击试听成片中的起止和混音'),
      }),
    );
  }

  return (
    <section id="reviewEvidence" className="grid gap-2">
      {(!local || narrated || review.has_narration) && (
        <div className="flex flex-wrap items-center gap-2">
          {!local && (narrated || review.has_narration) && (
            <Button size="sm" variant="quiet" disabled={locked} onClick={() => {
              useRoughCut.getState().close();
              const time = getReviewPlayer()?.currentTime ?? 0;
              const frame = selectedFrame.current ?? Math.floor(time * run.frame_rate.num / run.frame_rate.den);
              narrationReviewBus.emit({ projectId: review.parent.project_id, frame });
            }}>{t('调整旁白')}</Button>
          )}
          {!local && (
            <Button size="sm" variant="quiet" disabled={locked}
              onClick={() => useRoughCut.getState().openLocal()}>{t('局部修改')}</Button>
          )}
          {comparison?.kind === 'edit' && comparison.parent.project_id !== review.parent.project_id && (
            <Button size="sm" variant="quiet" disabled={locked} onClick={() => {
              const app = useApp.getState();
              void app.work(async () => {
                try {
                  await app.loadWorkspace(comparison.parent.project_id);
                  useRoughCut.getState().close();
                } catch {
                  app.notice('roughCutStatus', t('原工程已不可用。'), true);
                }
              });
            }}>{t('打开原工程')}</Button>
          )}
        </div>
      )}
      <div id="reviewFindings" className="grid gap-2">
        <FindingList
          heading="本机检查"
          text={narrated
            ? t('已沿用不变画面的检查结果，并重新解码当前混音。点击时间可对照配音前后。')
            : `${t('音量、近黑画面和裁切都是风险提示。')}${review.dialogue ? t('断句按本机听写估算。') : t('未听写，无法核对台词。')}${t('点击时间试听原版。')}`}
          items={review.local}
          label={at}
          onSeek={seek}
        />
        {review.delivery_check && (
          <FindingList
            heading="原版交付条件"
            text="已回读原生时间线并核对 MP4 时长，点击时间复看实际成片。"
            items={deliveryItems}
            label={at}
            onSeek={seek}
          />
        )}
        {run.report && run.planner?.kind !== 'manual' && (
          <FindingList heading="AI 审片意见" text={run.report.summary} items={run.report.findings} label={at} onSeek={seek} />
        )}
      </div>
    </section>
  );
}
