import { useEffect, useRef, useState } from 'react';
import { Button } from '@/components/ui/Button';
import { Transport } from '@/features/studio/Transport';
import { t } from '@/lib/i18n';
import type { RoughCutRun } from '@/lib/types';
import { useRoughCut } from '@/store/roughcut';
import { DetailViewer } from './DetailViewer';
import { hasReviewSeek, setReviewPlayer, setReviewSeek, takeReviewSeek, useReviewStage } from './reviewStage';

/**
 * Review playback and frame inspection live in the monitor: watching the film
 * is not a conversation, so it does not belong in the side panel. The panel's
 * findings and cut summary reach this stage through `reviewStage.ts`.
 */
export function ReviewStage({ run }: { run: RoughCutRun }) {
  const review = run.review;
  const local = useRoughCut(state => state.local);
  const detail = useReviewStage(state => state.detail);
  const video = useRef<HTMLVideoElement>(null);
  const [media, setMedia] = useState<HTMLVideoElement | null>(null);
  const [before, setBefore] = useState(false);
  const [unavailable, setUnavailable] = useState(false);

  const preview = local && run.status === 'pending_confirmation' ? run.planner?.key : undefined;
  const comparison = local ? undefined : review?.comparison;
  const narrated = comparison?.kind === 'narration';
  const version = preview ? (before ? 'current' : preview) : comparison && before ? 'before' : 'current';
  const src = `/api/rough-cuts/${run.run_id}/review-media/${version}`;

  useEffect(() => {
    setReviewPlayer(media);
    return () => setReviewPlayer(null);
  }, [media]);

  useEffect(() => {
    video.current?.pause();
  }, [run.run_id, review?.parent.revision]);

  useEffect(() => {
    setBefore(false);
    setUnavailable(false);
  }, [preview]);

  // A plan that has not been cut yet has no film to watch: only frame inspection.
  if (!review) {
    return (
      <div className="review-stage flex min-h-0 flex-col gap-2 overflow-auto p-2">
        <DetailViewer run={run} request={detail} />
      </div>
    );
  }

  function switchVersion(previous: boolean) {
    const element = video.current;
    if (!element || before === previous) return;
    // Keep the playhead and the play state across the version switch.
    if (!hasReviewSeek()) setReviewSeek({ time: element.currentTime, playing: !element.paused });
    element.pause();
    setUnavailable(false);
    setBefore(previous);
  }

  return (
    <div className="review-stage flex min-h-0 flex-1 flex-col">
      <div className="flex min-h-0 flex-1 flex-col gap-2 overflow-auto p-2">
      {(comparison || preview) && (
        <div className="flex flex-wrap items-center gap-2">
          <Button id="reviewBefore" size="sm" variant={before ? 'default' : 'quiet'} aria-pressed={before}
            onClick={() => switchVersion(true)}>{t(narrated ? '上一版混音' : '修改前')}</Button>
          <Button id="reviewCurrent" size="sm" variant={before ? 'quiet' : 'default'} aria-pressed={!before}
            onClick={() => switchVersion(false)}>{t(preview ? '修改预览' : narrated ? '当前混音' : '当前成片')}</Button>
        </div>
      )}
      <video
        id="reviewMovie"
        ref={element => {
          video.current = element;
          setMedia(element);
        }}
        src={src}
        playsInline
        preload="metadata"
        onLoadedMetadata={event => {
          const target = takeReviewSeek();
          if (!target) return;
          const element = event.currentTarget;
          element.currentTime = Math.min(target.time, element.duration);
          if (target.playing) void element.play().catch(() => {});
        }}
        onError={() => setUnavailable(true)}
        aria-label={t(version === preview ? '修改预览' : '待审查的原版成片')}
        className="max-h-[42vh] w-full rounded-md bg-black"
      />
      {unavailable && <p role="status" className="text-xs text-danger">{t('该版本的成片已变化或不可读取。')}</p>}
      <DetailViewer run={run} request={detail} />
      </div>
      <Transport media={media} frameRate={run.frame_rate} idPrefix="review" />
    </div>
  );
}
