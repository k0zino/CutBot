import { useCallback, useEffect, useState } from 'react';
import { Pause, Play, StepBack, StepForward, Volume2, VolumeX } from '@/components/icons';
import { IconButton } from '@/components/ui/Button';
import { smpte } from '@/lib/format';
import type { FrameRate } from '@/lib/types';
import { t } from '@/lib/i18n';

const EVENTS = ['durationchange', 'emptied', 'loadedmetadata', 'timeupdate', 'play', 'pause', 'ended', 'volumechange'];

/**
 * Always-visible transport for a media element: progress bar, play, frame step,
 * clock and mute. Native `<video controls>` hide until the pointer is over the
 * picture, which is not acceptable in an editor — the playhead must always be
 * on screen.
 */
export function Transport({
  media,
  frameRate = null,
  idPrefix,
}: {
  media: HTMLMediaElement | null;
  frameRate?: FrameRate | null;
  idPrefix: string;
}) {
  const [playing, setPlaying] = useState(false);
  const [current, setCurrent] = useState(0);
  const [duration, setDuration] = useState(0);
  const [muted, setMuted] = useState(false);
  const [usable, setUsable] = useState(false);

  const sync = useCallback(() => {
    if (!media) return;
    setPlaying(!media.paused && !media.ended);
    setCurrent(media.currentTime);
    setMuted(media.muted);
    const ok = Number.isFinite(media.duration) && media.duration > 0 && !media.error;
    setUsable(ok);
    if (ok) setDuration(media.duration);
  }, [media]);

  useEffect(() => {
    if (!media) return;
    sync();
    EVENTS.forEach(name => media.addEventListener(name, sync));
    return () => EVENTS.forEach(name => media.removeEventListener(name, sync));
  }, [media, sync]);

  const toggle = useCallback(() => {
    if (!media || !usable) return;
    if (media.paused || media.ended) media.play().catch(() => {});
    else media.pause();
  }, [media, usable]);

  const step = useCallback(
    (direction: 1 | -1) => {
      if (!media || !usable || !frameRate) return;
      const fps = frameRate.num / frameRate.den;
      media.currentTime = Math.min(media.duration, Math.max(0, media.currentTime + direction / fps));
    },
    [media, usable, frameRate],
  );

  // Keyboard transport while this viewer is the one on screen.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.target !== document.body || document.querySelector('[role="dialog"]')) return;
      if (event.code === 'Space') {
        if (event.repeat) return;
        event.preventDefault();
        toggle();
      } else if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
        event.preventDefault();
        step(event.key === 'ArrowLeft' ? -1 : 1);
      } else if (event.key === 'Home' || event.key === 'End') {
        event.preventDefault();
        if (media && Number.isFinite(media.duration)) media.currentTime = event.key === 'Home' ? 0 : media.duration;
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [toggle, step, media]);

  const progress = duration > 0 ? (current / duration) * 100 : 0;

  return (
    <div className="transport flex flex-none flex-col border-t border-line bg-panel" role="group" aria-label={t('播放控制')}>
      <div className="px-2 pt-1">
        <input
          id={`${idPrefix}Seek`}
          className="seek !w-full !flex-none"
          type="range"
          min={0}
          max={duration || 1}
          step={0.001}
          value={current}
          aria-label={t('进度')}
          aria-valuetext={smpte(current, frameRate)}
          disabled={!usable}
          style={{ '--progress': `${progress}%` } as React.CSSProperties}
          onChange={event => {
            if (media) media.currentTime = Number(event.target.value);
          }}
        />
      </div>
      <div className="no-scrollbar flex h-[var(--control-lg)] items-center gap-1 overflow-x-auto px-2">
        <IconButton
          id={`${idPrefix}Play`}
          label={playing ? t('暂停') : t('播放')}
          hint={`${playing ? t('暂停') : t('播放')}${t('（空格）')}`}
          active
          disabled={!usable}
          onClick={toggle}
        >
          {playing ? <Pause className="size-4" weight="fill" /> : <Play className="size-4" weight="fill" />}
        </IconButton>
        <span className="transport-clock flex flex-none items-baseline gap-1.5 font-mono text-[12.5px] tabular-nums">
          <span id={`${idPrefix}Time`} className="text-playhead">
            {smpte(current, frameRate)}
          </span>
          <span aria-hidden="true" className="text-[10px] text-fg-3">
            /
          </span>
          <span id={`${idPrefix}End`} className="text-fg-3">
            {usable ? smpte(duration, frameRate) : '—'}
          </span>
        </span>
        {frameRate && (
          <>
            <IconButton
              id={`${idPrefix}StepBack`}
              label={t('上一帧')}
              hint={t('上一帧（←）')}
              size="sm"
              disabled={!usable}
              onClick={() => step(-1)}
            >
              <StepBack className="size-3.5" weight="fill" />
            </IconButton>
            <IconButton
              id={`${idPrefix}StepForward`}
              label={t('下一帧')}
              hint={t('下一帧（→）')}
              size="sm"
              disabled={!usable}
              onClick={() => step(1)}
            >
              <StepForward className="size-3.5" weight="fill" />
            </IconButton>
          </>
        )}
        <span className="flex-1" />
        <IconButton
          id={`${idPrefix}Mute`}
          label={muted ? t('取消静音') : t('静音')}
          aria-pressed={muted}
          onClick={() => {
            if (media) media.muted = !media.muted;
          }}
        >
          {muted ? <VolumeX className="size-4" weight="fill" /> : <Volume2 className="size-4" weight="fill" />}
        </IconButton>
      </div>
    </div>
  );
}
