import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ArrowLeft, Download, Image as ImageIcon, Maximize2, Pause, Play, StepBack, StepForward, Volume2, VolumeX } from '@/components/icons';
import { Button, IconButton } from '@/components/ui/Button';
import { Notice } from '@/components/ui/feedback';
import { Panel, PanelHeader } from '@/components/ui/surfaces';
import { Tooltip } from '@/components/ui/Tooltip';
import { nativeSelectionBus, playheadBus } from '@/lib/bus';
import { projectUrl } from '@/lib/api';
import { clock, frameTicks, smpte, TICKS, TICKS_PER_SECOND } from '@/lib/format';
import type { FilmCraftView } from '@/lib/types';
import { useApp, useLocked } from '@/store/app';
import { useDesk } from '@/store/desk';
import { useCovers } from '@/store/covers';
import { useLive } from '@/store/live';
import { useRoughCut } from '@/store/roughcut';
import { ReviewStage } from '@/features/roughcut/ReviewStage';
import { toast } from '@/store/ui';
import { thumbUrl } from './binItems';
import { Transport } from './Transport';
import { getPlayer, playheadTicks, setPlayer } from './player';
import { t } from '@/lib/i18n';

export function Monitor({ exportRevision }: { exportRevision: number }) {
  const project = useApp(state => state.data?.project);
  const preview = useApp(state => state.preview);
  const ready = project?.status === 'ready';
  return preview || !ready ? <SourceViewer /> : <TimelineViewer exportRevision={exportRevision} />;
}

/* --- exported film / live Program mirror -------------------------------- */

function TimelineViewer({ exportRevision }: { exportRevision: number }) {
  const project = useApp(state => state.data?.project);
  const page = useApp(state => state.page);
  const liveFilmcraft = useApp(state => state.data?.live_filmcraft);
  const session = useLive(state => state.session);
  const locked = useLocked();

  const deskView = useDesk(state => state.view) as FilmCraftView | null;
  const rate = session?.sequence?.settings?.frame_rate ?? deskView?.sequence?.settings?.frame_rate ?? null;

  const video = useRef<HTMLVideoElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const [playing, setPlaying] = useState(false);
  const [current, setCurrent] = useState(0);
  const [duration, setDuration] = useState(0);
  const [hasMedia, setHasMedia] = useState(false);
  const [muted, setMuted] = useState(false);
  const [facts, setFacts] = useState('');
  const [scrub, setScrub] = useState<number | null>(null);

  const src = project ? projectUrl(project, `artifact/preview_video?v=${exportRevision}`) : null;
  // While a cut is under review the monitor shows that film instead of the export;
  // a plan that is not cut yet only adds the frame inspector under the transport.
  const stageRun = useRoughCut(state => (state.open ? state.run : null));
  const reviewRun = stageRun?.review ? stageRun : null;
  const planRun = stageRun && !stageRun.review ? stageRun : null;

  // Keep the playhead where it was when a new export replaces the old file.
  const pending = useRef<{ seconds: number; resume: boolean } | null>(null);
  const lastSrc = useRef<string | null>(null);
  const lastProject = useRef<string | null>(null);
  if (src !== lastSrc.current) {
    const element = video.current;
    const sameProject = lastSrc.current !== null && lastProject.current === project?.id;
    pending.current =
      element && sameProject ? { seconds: element.currentTime, resume: !element.paused && !element.ended } : null;
    lastSrc.current = src;
    lastProject.current = project?.id ?? null;
  }

  const sync = useCallback(() => {
    const element = video.current;
    if (!element) return;
    setPlaying(!element.paused && !element.ended);
    setCurrent(element.currentTime);
    setMuted(element.muted);
    const usable = Number.isFinite(element.duration) && element.duration > 0 && !element.error;
    setHasMedia(usable);
    if (usable) {
      setDuration(element.duration);
      if (element.videoWidth) setFacts(`${element.videoWidth} × ${element.videoHeight}`);
    }
    playheadBus.emit(element.currentTime * TICKS_PER_SECOND);
  }, []);

  useEffect(() => {
    const element = video.current;
    if (!element) return;
    setPlayer(element);
    const events = ['durationchange', 'emptied', 'timeupdate', 'play', 'pause', 'ended', 'volumechange'];
    events.forEach(name => element.addEventListener(name, sync));
    return () => {
      events.forEach(name => element.removeEventListener(name, sync));
      setPlayer(null);
    };
  }, [sync]);

  useEffect(() => {
    useLive.getState().registerCanvas(canvas.current);
    return () => useLive.getState().registerCanvas(null);
  }, []);

  // Live sessions drive the timeline playhead and the native selection highlight.
  useEffect(() => {
    if (!session) return;
    const ticks = scrub ?? session.status.playhead_ticks;
    playheadBus.emit(ticks);
    nativeSelectionBus.emit(session.status.selected_clips ?? []);
  }, [session, scrub]);

  const togglePlayback = useCallback(() => {
    if (session) {
      void useLive.getState().drive({ action: session.status.playing ? 'pause' : 'play' });
      return;
    }
    const element = video.current;
    if (!element || !hasMedia) return;
    if (element.paused || element.ended) {
      element.play().catch((error: Error) => {
        if (error.name !== 'AbortError') {
          useApp.getState().notice('studioStatus', t('无法在此窗口播放 MP4，可以下载到本机播放器查看。'), true);
        }
      });
    } else {
      element.pause();
    }
  }, [session, hasMedia]);

  /** One frame back or forward, on the exported film or on the live Program. */
  const stepFrame = useCallback(
    (direction: 1 | -1) => {
      if (session) {
        const step = frameTicks(rate);
        if (!step) return;
        const ticks = Math.max(0, session.status.playhead_ticks + direction * step);
        void useLive.getState().drive({ action: 'seek', ticks }, session.status.active_sequence);
        return;
      }
      const element = video.current;
      if (!element || !hasMedia) return;
      const fps = rate ? rate.num / rate.den : 30;
      element.currentTime = Math.min(element.duration, Math.max(0, element.currentTime + direction / fps));
    },
    [session, rate, hasMedia],
  );

  // Keyboard transport: Space plays, arrows step a frame, Home/End jump.
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.target !== document.body || page !== 'studio' || document.querySelector('[role="dialog"]')) return;
      if (event.code === 'Space') {
        if (event.repeat) return;
        event.preventDefault();
        togglePlayback();
        return;
      }
      if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
        event.preventDefault();
        stepFrame(event.key === 'ArrowLeft' ? -1 : 1);
        return;
      }
      if (event.key === 'Home' || event.key === 'End') {
        event.preventDefault();
        const element = video.current;
        if (session) {
          const end = session.sequence?.duration ?? 0;
          void useLive.getState().drive(
            { action: 'seek', ticks: event.key === 'Home' ? 0 : Math.max(0, end - (frameTicks(rate) ?? 1)) },
            session.status.active_sequence,
          );
        } else if (element && Number.isFinite(element.duration)) {
          element.currentTime = event.key === 'Home' ? 0 : element.duration;
        }
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [page, togglePlayback, stepFrame, session, rate]);

  const liveDuration = session?.sequence?.duration;
  const liveEnd = typeof liveDuration === 'number' && Number.isSafeInteger(liveDuration) && liveDuration > 0;
  const liveTicks = scrub ?? session?.status.playhead_ticks ?? 0;
  const liveStep = useMemo(() => {
    const rate = session?.sequence?.settings?.frame_rate;
    if (!rate || !Number.isSafeInteger(rate.num) || rate.num <= 0 || !Number.isSafeInteger(rate.den) || rate.den <= 0) {
      return '1';
    }
    const dividend = TICKS * BigInt(rate.den);
    return dividend % BigInt(rate.num) === 0n ? String(dividend / BigInt(rate.num)) : '1';
  }, [session?.sequence]);

  const progress = session
    ? liveEnd
      ? (liveTicks / (liveDuration as number)) * 100
      : 0
    : duration > 0
      ? (current / duration) * 100
      : 0;

  function commitScrub() {
    if (scrub === null || !session) return;
    setScrub(null);
    void useLive.getState().drive({ action: 'seek', ticks: scrub }, session.status.active_sequence);
  }

  return (
    <Panel id="timelineViewer" className="viewer border-l border-line">
      <PanelHeader className="monitor-header gap-2 overflow-hidden">
        <h2 id="exportLabel" hidden={!!liveFilmcraft} className="min-w-0 truncate text-xs font-medium text-fg-2">
          {t('成片预览')}
        </h2>
        {liveFilmcraft && (
          <div id="monitorSources" className="monitor-sources flex items-center gap-0.5" role="group" aria-label={t('监视器来源')}>
            <button
              id="exportSource"
              type="button"
              aria-pressed={!session}
              onClick={() => useLive.getState().stop()}
              className="tab h-[var(--control-md)] rounded-md px-2 text-xs text-fg-3 hover:text-fg aria-pressed:bg-active aria-pressed:text-fg"
            >
              {t('导出 MP4')}
            </button>
            <button
              id="liveSource"
              type="button"
              aria-pressed={!!session}
              data-lock
              disabled={locked || !!session}
              title={t('让 FilmCraft 打开预览副本，镜像它的 Program 面板')}
              onClick={() => void useLive.getState().start()}
              className="tab h-[var(--control-md)] rounded-md px-2 text-xs text-fg-3 hover:text-fg aria-pressed:bg-active aria-pressed:text-fg disabled:text-fg-disabled"
            >
              {t('FilmCraft 会话')}
            </button>
          </div>
        )}
        <div className="monitor-info ml-auto flex shrink-0 items-center gap-2 text-[11px] whitespace-nowrap text-fg-3">
          <span id="mediaRevision" className="font-mono">
            {session ? `${t('副本自 R')}${session.status.base_revision}` : `${t('导出 R')}${exportRevision}`}
          </span>
          <span id="mediaFacts" className={session?.status.dirty ? 'text-playhead' : undefined}>
            {session ? (session.status.dirty ? t('有未保存修改') : '') : facts}
          </span>
        </div>
      </PanelHeader>

      {reviewRun && <ReviewStage run={reviewRun} />}

      <div
        className={reviewRun ? 'hidden' : 'monitor grid min-h-0 flex-1 place-items-center overflow-hidden bg-black'}
      >
        <video
          id="previewVideo"
          ref={video}
          src={src ?? undefined}
          playsInline
          preload="metadata"
          aria-label={t('预览导出成片')}
          hidden={!!session}
          onClick={togglePlayback}
          onLoadedMetadata={() => {
            const element = video.current;
            if (!element) return;
            const restore = pending.current;
            pending.current = null;
            if (restore) {
              element.currentTime = Math.min(element.duration, restore.seconds);
              if (restore.resume && page === 'studio' && !session) element.play().catch(() => {});
            } else {
              element.currentTime = 0;
            }
            sync();
          }}
          onError={() => {
            sync();
            if (!session) {
              useApp
                .getState()
                .notice('studioStatus', t('无法读取此工程的预览视频。可以尝试下载，或在原生编辑器中打开。'), true);
            }
          }}
        />
        <canvas id="programFrame" ref={canvas} role="img" aria-label={t('FilmCraft 原生 Program 面板取帧')} hidden={!session} />
      </div>

      <div
        className={reviewRun ? 'hidden' : 'transport flex flex-none flex-col border-t border-line bg-panel'}
        role="group"
        aria-label={t('播放控制')}
      >
        <div className="px-2 pt-1">
        <input
          id="seekVideo"
          className="seek !w-full !flex-none"
          type="range"
          min={0}
          max={session ? (liveEnd ? (liveDuration as number) : 1) : duration || 1}
          step={session ? liveStep : 0.001}
          value={session ? liveTicks : current}
          aria-label={session ? t('FilmCraft 播放位置') : t('进度')}
          aria-valuetext={smpte(session ? liveTicks / TICKS_PER_SECOND : current, rate)}
          disabled={session ? !liveEnd || session.moving : !hasMedia}
          style={{ '--progress': `${progress}%` } as React.CSSProperties}
          onChange={event => {
            const value = Number(event.target.value);
            if (session) {
              setScrub(value);
              useLive.getState().setScrub(value);
            } else if (video.current) {
              video.current.currentTime = value;
            }
          }}
          onPointerUp={commitScrub}
          onKeyUp={commitScrub}
          onBlur={commitScrub}
        />
        </div>
        <div className="no-scrollbar flex h-[var(--control-lg)] items-center gap-1 overflow-x-auto px-2">
        <IconButton
          id="playVideo"
          label={playing || session?.status.playing ? t('暂停') : t('播放')}
          hint={`${playing || session?.status.playing ? t('暂停') : t('播放')}${t('（空格）')}`}
          active
          disabled={session ? session.moving : !hasMedia}
          onClick={togglePlayback}
        >
          {playing || session?.status.playing ? <Pause className="size-4" weight="fill" /> : <Play className="size-4" weight="fill" />}
        </IconButton>
        <span className="transport-clock flex flex-none items-baseline gap-1.5 font-mono text-[12.5px] tabular-nums">
          <span id="currentTime" className="text-playhead">
            {smpte(session ? liveTicks / TICKS_PER_SECOND : current, rate)}
          </span>
          <span aria-hidden="true" className="text-[10px] text-fg-3">
            /
          </span>
          <span id="endTime" className="text-fg-3">
            {session ? (liveEnd ? smpte((liveDuration as number) / TICKS_PER_SECOND, rate) : '—') : smpte(duration, rate)}
          </span>
        </span>
        <IconButton
          id="stepBack"
          label={t('上一帧')}
          hint={t('上一帧（←）')}
          size="sm"
          disabled={session ? session.moving || !liveEnd : !hasMedia}
          onClick={() => stepFrame(-1)}
        >
          <StepBack className="size-3.5" weight="fill" />
        </IconButton>
        <IconButton
          id="stepForward"
          label={t('下一帧')}
          hint={t('下一帧（→）')}
          size="sm"
          disabled={session ? session.moving || !liveEnd : !hasMedia}
          onClick={() => stepFrame(1)}
        >
          <StepForward className="size-3.5" weight="fill" />
        </IconButton>
        <span className="flex-1" />
        <IconButton
          id="muteVideo"
          label={muted ? t('取消静音') : t('静音')}
          aria-pressed={muted}
          hidden={!!session}
          onClick={() => {
            if (video.current) video.current.muted = !video.current.muted;
          }}
        >
          {muted ? <VolumeX className="size-4" weight="fill" /> : <Volume2 className="size-4" weight="fill" />}
        </IconButton>
        <IconButton
          id="fullVideo"
          label={t('全屏')}
          disabled={session ? !session.hasFrame || !document.fullscreenEnabled : !hasMedia || !document.fullscreenEnabled}
          onClick={() => {
            const target = session ? canvas.current : video.current;
            target?.requestFullscreen().catch(() => toast('无法进入全屏'));
          }}
        >
          <Maximize2 className="size-4" />
        </IconButton>
        <Tooltip label={t('保存 MP4')}>
          <a
            id="downloadVideo"
            href={src ?? undefined}
            download="final.mp4"
            aria-label={t('保存 MP4')}
            hidden={!!session}
            className="flex size-[var(--control-lg)] flex-none items-center justify-center rounded-md text-fg-2 hover:bg-hover hover:text-fg"
          >
            <Download className="size-4" />
          </a>
        </Tooltip>
        <Tooltip label={t('制作或查看封面')}>
          <IconButton
            id="showCovers"
            label={t('制作或查看封面')}
            data-lock
            aria-haspopup="dialog"
            aria-controls="coverDialog"
            disabled={locked || !project}
            onClick={() => {
              if (!project) return;
              getPlayer()?.pause();
              const ticks = playheadTicks();
              const end = BigInt(project.duration_ticks);
              useCovers.getState().open({
                projectId: project.id,
                projectName: project.name,
                revision: project.revision,
                exportRevision,
                ticks: ticks === null ? null : Number(ticks < end ? ticks : end),
              });
            }}
          >
            <ImageIcon className="size-4" />
          </IconButton>
        </Tooltip>
        </div>
      </div>

      {planRun && (
        <div className="max-h-[42%] flex-none overflow-auto border-t border-line">
          <ReviewStage run={planRun} />
        </div>
      )}

      <p id="liveHint" hidden={!session} className="border-t border-line px-3 py-1 text-[11px] text-fg-3">
        {session &&
          `${t('Program 定时取帧 · 无音频 · 只保存副本')}${
            project && project.revision > session.status.base_revision ? `${t(' · 原件已到 R')}${project.revision}` : ''
          }`}
      </p>
      <Notice slot="monitorNotice" tone="bare" className="border-t border-line px-3 py-1.5" />
    </Panel>
  );
}

/* --- single media item -------------------------------------------------- */

function SourceViewer() {
  const project = useApp(state => state.data?.project);
  const preview = useApp(state => state.preview);
  const ready = project?.status === 'ready';
  const plan = useRoughCut(state => state.open && !state.review ? state.run : null);
  const [facts, setFacts] = useState('');
  const [proxy, setProxy] = useState(false);
  const [media, setMedia] = useState<HTMLMediaElement | null>(null);

  useEffect(() => {
    setProxy(false);
    if (!preview) {
      setFacts('');
      return;
    }
    const parts = [
      { video: t('视频'), image: t('图片'), audio: t('音频') }[preview.kind],
      preview.width && preview.height ? `${preview.width} × ${preview.height}` : null,
      preview.duration_ticks ? clock(Number(preview.duration_ticks) / TICKS_PER_SECOND) : null,
      preview.size ? `${(Number(preview.size) / 1048576).toFixed(2)} MiB` : null,
    ].filter(Boolean);
    setFacts(parts.join('  ·  '));
  }, [preview]);

  if (!project) return null;
  const artifact = projectUrl(project, `artifact/${preview?.role}?v=${project.revision}`);
  const proxyUrl = projectUrl(project, `proxy/${preview?.role}?v=${project.revision}`);
  const thumb = preview ? thumbUrl(project, preview.role) : '';

  return (
    <Panel id="sourceViewer" className="viewer border-l border-line">
      <PanelHeader className="gap-2">
        <h2 id="sourceTitle" title={preview?.name ?? ''} className="min-w-0 truncate text-[13px] font-semibold">
          {preview?.name || t('素材预览')}
        </h2>
        {ready && preview && (
          <Button
            id="returnTimeline"
            variant="default"
            size="sm"
            className="ml-auto"
            icon={<ArrowLeft className="size-3.5" aria-hidden="true" />}
            onClick={() => useApp.getState().setPreview(null)}
          >
            {t('返回成片')}
          </Button>
        )}
      </PanelHeader>
      <div id="sourceMonitor" className="monitor relative grid min-h-0 flex-1 place-items-center overflow-hidden bg-stage">
        {!preview ? (
          <span className="source-placeholder text-xs text-fg-3">{t('点选素材预览')}</span>
        ) : preview.kind === 'image' ? (
          <img src={artifact} alt={preview.name} className="max-h-full max-w-full object-contain" />
        ) : preview.kind === 'audio' ? (
          <>
            <img src={thumb} alt={t('音频波形')} className="max-h-[68%] max-w-[90%] object-contain" />
            <audio ref={setMedia} src={artifact} preload="metadata" className="hidden" />
          </>
        ) : (
          <video
            key={preview.role}
            ref={setMedia}
            src={proxy ? proxyUrl : artifact}
            poster={thumb}
            preload="metadata"
            onError={() => {
              if (!proxy) {
                setProxy(true);
                setFacts(t('正在本机转换预览格式…'));
              } else {
                setFacts(t('无法预览，请检查素材文件或编码。'));
              }
            }}
            onLoadedMetadata={event => {
              if (!event.currentTarget.videoWidth) {
                event.currentTarget.dispatchEvent(new Event('error'));
              } else if (proxy) {
                setFacts(current => `${current}${t('  ·  播放副本')}`);
              }
            }}
          />
        )}
      </div>
      {media && <Transport media={media} idPrefix="source" />}
      {plan && <div className="max-h-[42%] flex-none overflow-auto border-t border-line"><ReviewStage run={plan} /></div>}
      <p id="sourceFacts" hidden={!preview} className="px-3 py-2 text-center text-xs text-fg-3">
        {facts}
      </p>
    </Panel>
  );
}
