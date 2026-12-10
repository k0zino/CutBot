import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { ChangeEvent, FormEvent } from 'react';
import { AudioLines, Check, Copy, Lock, Play, RefreshCw } from '@/components/icons';
import { api, errorMessage, post, projectUrl } from '@/lib/api';
import { cn } from '@/lib/cn';
import type { DialogueState, DialogueTask, FrameSpan, Project } from '@/lib/types';
import { Button } from '@/components/ui/Button';
import { Notice } from '@/components/ui/feedback';
import { Modal } from '@/components/ui/Modal';
import { CheckLabel, Field, Kbd } from '@/components/ui/surfaces';
import { getPlayer } from '@/features/studio/player';
import { useApp } from '@/store/app';
import { useDialogue } from '@/store/dialogue';
import { confirmAction, toast } from '@/store/ui';
import { codexPrompt, envelopePath, length, middleHalf, pairLine, parseFrame, pauseLabel, percent, quietBandPath, range, seconds, time } from './dialogueModel';
import { t } from '@/lib/i18n';

type UndoInfo = NonNullable<DialogueState['undo']>;
type Stage = 'idle' | 'seed' | 'ready';

const QUALITY_SPANS = [
  ['black', '近黑画面'],
  ['quiet', '低音量'],
] as const;

const auditionClass = (pressed: boolean): string =>
  cn(
    'btn inline-flex h-[var(--control-md)] items-center gap-1.5 rounded-md px-2.5 text-xs font-medium whitespace-nowrap',
    pressed ? 'bg-raised text-accent' : 'text-fg-3 hover:text-fg',
  );

const endpoint = (project: Project): string => projectUrl(project, 'dialogue');
const query = (project: Project): string => `?expected_revision=${project.revision}`;

/**
 * 口播改片: read the shared dialogue task, pick one quiet interval, audition the
 * cut and only then let the harness touch the original project. Every lane and
 * the scrubber stay on the original clock; the playhead jumps the removed
 * interval while an after-version plays.
 */
export function DialogueDialog() {
  const open = useDialogue(state => state.open);
  const generation = useDialogue(state => state.generation);
  const close = useDialogue(state => state.close);

  const [projectLabel, setProjectLabel] = useState('');
  const [srtHref, setSrtHref] = useState('');
  const [stage, setStage] = useState<Stage>('idle');
  const [task, setTask] = useState<DialogueTask | null>(null);
  const [undo, setUndo] = useState<UndoInfo | null>(null);
  const [whisperReady, setWhisperReady] = useState(false);
  const [sources, setSources] = useState<{ role: string; name: string }[]>([]);
  const [source, setSource] = useState('');
  const [noisy, setNoisy] = useState(false);
  const [transcribe, setTranscribe] = useState(false);
  const [importCaptions, setImportCaptions] = useState(false);
  const [share, setShare] = useState(false);
  const [start, setStart] = useState('');
  const [end, setEnd] = useState('');
  const [pause, setPause] = useState('');
  const [checked, setChecked] = useState(false);
  const [prompt, setPrompt] = useState('');
  const [busy, setBusy] = useState(false);
  const [after, setAfter] = useState(false);
  const [activeCue, setActiveCue] = useState(-1);
  const [line, setLine] = useState('');

  const playerRef = useRef<HTMLVideoElement | null>(null);
  const seekRef = useRef<HTMLInputElement | null>(null);
  const headRef = useRef<HTMLSpanElement | null>(null);
  const positionRef = useRef<HTMLSpanElement | null>(null);
  const controlsRef = useRef<HTMLFieldSetElement | null>(null);
  const startRef = useRef<HTMLInputElement | null>(null);
  const endRef = useRef<HTMLInputElement | null>(null);
  const promptRef = useRef<HTMLTextAreaElement | null>(null);

  // Imperative playback reads these; rendering reads the state mirrors above.
  const taskRef = useRef<DialogueTask | null>(null);
  const projectRef = useRef<Project | null>(null);
  const afterRef = useRef(false);
  const activeCueRef = useRef(-1);
  const tickRef = useRef(0);
  const startedRef = useRef(-1);

  /* --- harness requests -------------------------------------------------- */

  const send = useCallback(<T,>(action: string, params: Record<string, unknown>): Promise<T> => {
    const project = projectRef.current;
    if (!project) return Promise.reject(new Error(t('找不到当前工程。')));
    return post<T>(endpoint(project), { action, expected_revision: project.revision, ...params });
  }, []);

  const run = useCallback(async (message: string, action: () => Promise<void>): Promise<void> => {
    await useApp.getState().work(async () => {
      playerRef.current?.pause();
      setBusy(true);
      useApp.getState().notice('dialogueStatus', message);
      try {
        await action();
        useApp.getState().notice('dialogueStatus');
      } catch (error) {
        useApp.getState().notice('dialogueStatus', errorMessage(error), true);
        document.getElementById('dialogueStatus')?.scrollIntoView({ block: 'nearest' });
      } finally {
        setBusy(false);
      }
    }, 'dialogueReview');
  }, []);

  /* --- player ----------------------------------------------------------- */

  const stop = useCallback(() => {
    cancelAnimationFrame(tickRef.current);
    tickRef.current = 0;
    const player = playerRef.current;
    if (player) {
      player.pause();
      player.removeAttribute('src');
      player.load();
    }
    setLine('');
  }, []);

  const position = useCallback(() => {
    const current = taskRef.current;
    const player = playerRef.current;
    if (!current || !player) return;
    const preview = afterRef.current ? (current.preview ?? null) : null;
    if (afterRef.current && !preview) return;
    const count = preview ? preview.after_frames : current.frames;
    const frame = Math.min(count - 1, Math.floor(player.currentTime / seconds(current, 1) + 0.00001));
    const label = `${preview ? t('改后') : t('原版')}${t(' · 第 ')}${frame}${t(' 帧')}`;
    if (positionRef.current && positionRef.current.textContent !== label) positionRef.current.textContent = label;
    const cues = preview ? preview.after_cues : current.cues;
    const active = cues.findIndex(({ span }) => frame >= span.start_frame && frame < span.end_frame);
    if (active !== activeCueRef.current) {
      activeCueRef.current = active;
      setActiveCue(active);
      setLine(cues[active]?.text ?? '');
    }
    // The scrubber keeps the original clock even while the after-version plays.
    const source = preview && frame >= preview.cut.start_frame ? frame + length(preview.cut) : frame;
    const seek = seekRef.current;
    if (seek) seek.value = String(source);
    if (headRef.current) headRef.current.style.left = percent(current, source);
  }, []);

  const listen = useCallback(
    (edited: boolean, frame: number, play = true) => {
      const player = playerRef.current;
      const current = taskRef.current;
      const project = projectRef.current;
      if (!player || !current || !project) return;
      player.pause();
      afterRef.current = edited;
      setAfter(edited);
      const src =
        edited && current.preview
          ? `${endpoint(project)}/movie/${current.preview.id}${query(project)}`
          : projectUrl(project, `artifact/preview_video?v=${project.revision}`);
      // Seek just inside the frame. Browsers quantize timestamps to microseconds.
      const to = seconds(current, Math.max(0, frame) + (frame > 0 ? 0.01 : 0));
      if (player.getAttribute('src') !== src) player.src = src;
      player.currentTime = to;
      position();
      if (play) player.play().catch(() => {});
    },
    [position],
  );

  const atCut = useCallback(
    (edited: boolean, play = true, startText?: string) => {
      const current = taskRef.current;
      if (!current) return;
      const frame = current.preview?.cut.start_frame ?? Number(startText ?? startRef.current?.value ?? '');
      listen(edited, Math.max(0, frame - Math.ceil(1 / seconds(current, 1))), play);
    },
    [listen],
  );

  const onPlay = useCallback(() => {
    cancelAnimationFrame(tickRef.current);
    const next = () => {
      position();
      const player = playerRef.current;
      if (player && !player.paused && useDialogue.getState().open) tickRef.current = requestAnimationFrame(next);
      else tickRef.current = 0;
    };
    next();
  }, [position]);

  const onPlayerError = useCallback(() => {
    if (playerRef.current?.getAttribute('src')) {
      useApp.getState().notice('dialogueStatus', t('无法播放，请刷新任务或检查浏览器的 H.264 支持。'), true);
    }
  }, []);

  const onSeekInput = useCallback(() => {
    const current = taskRef.current;
    const seek = seekRef.current;
    if (!current || !seek) return;
    const frame = seek.valueAsNumber;
    const cut = current.preview?.cut;
    if (!afterRef.current || !cut || frame < cut.start_frame) listen(afterRef.current, frame, false);
    else if (frame >= cut.end_frame) listen(true, frame - length(cut), false);
    else listen(false, frame, false);
  }, [listen]);

  /* --- task lifecycle --------------------------------------------------- */

  const renderTask = useCallback(
    (result: DialogueTask | null, lastCut?: FrameSpan | null) => {
      stop();
      taskRef.current = result;
      setTask(result);
      activeCueRef.current = -1;
      setActiveCue(-1);
      setStage('ready');
      setChecked(false);
      if (!result) return;
      const startText = lastCut ? String(lastCut.start_frame) : '';
      const endText = lastCut ? String(lastCut.end_frame) : '';
      setStart(startText);
      setEnd(endText);
      if (!result.preview) {
        setPause('');
        setPrompt(codexPrompt(result));
      }
      atCut(false, false, startText);
    },
    [atCut, stop],
  );

  const refresh = useCallback(async () => {
    const project = useApp.getState().data?.project ?? null;
    if (!project) throw new Error(t('找不到当前工程。'));
    projectRef.current = project;
    setProjectLabel(`${project.name} · R${project.revision}`);
    setSrtHref(`${endpoint(project)}/captions${query(project)}`);
    if (project.status === 'draft') {
      const videos = project.artifacts.filter(
        artifact =>
          artifact.role.startsWith('asset_') &&
          artifact.metadata?.kind === 'video' &&
          /\.(mov|mp4)$/i.test(String(artifact.metadata?.name ?? '')),
      );
      setSources(videos.map(artifact => ({ role: artifact.role, name: String(artifact.metadata?.name ?? '') })));
      setSource(videos[0]?.role ?? '');
      setStage('seed');
      return;
    }
    const data = await api<DialogueState>(endpoint(project) + query(project), { cache: 'no-store' });
    setUndo(data.undo ?? null);
    setWhisperReady(!!data.whisper);
    setNoisy(false);
    setTranscribe(false);
    setImportCaptions(false);
    setShare(false);
    renderTask(data.task ?? null);
  }, [renderTask]);

  const reset = useCallback(() => {
    stop();
    taskRef.current = null;
    setTask(null);
    setUndo(null);
    setStage('idle');
    afterRef.current = false;
    setAfter(false);
    activeCueRef.current = -1;
    setActiveCue(-1);
    setChecked(false);
  }, [stop]);

  useEffect(() => {
    if (!open) {
      reset();
      return;
    }
    if (startedRef.current === generation) return;
    startedRef.current = generation;
    getPlayer()?.pause();
    reset();
    void run(t('正在读取任务…'), refresh);
  }, [open, generation, refresh, reset, run]);

  useEffect(() => () => cancelAnimationFrame(tickRef.current), []);

  /* --- actions ---------------------------------------------------------- */

  const onUpload = () => {
    close();
    document.getElementById('importMedia')?.click();
  };

  const onCreate = () => {
    void run(t('正在建立时间线并核验原声…'), async () => {
      const project = projectRef.current;
      if (!project) throw new Error(t('找不到当前工程。'));
      await send('seed', { role: source });
      await useApp.getState().loadWorkspace(project.id, { reloadNative: true });
      await refresh();
      toast('时间线已建立，可以开始分析停顿');
    });
  };

  const onRefresh = () => {
    void run(t('正在读取任务…'), async () => {
      const id = projectRef.current?.id;
      if (id) await useApp.getState().loadWorkspace(id);
      await refresh();
    });
  };

  const onWhisperChange = (event: ChangeEvent<HTMLInputElement>) => {
    setTranscribe(event.target.checked);
    setImportCaptions(false);
  };

  const onPrepare = () => {
    void run(t('正在分析 A1 原声…'), async () => {
      renderTask(await send<DialogueTask>('prepare', { noisy, transcribe, import_captions: importCaptions, share }));
    });
  };

  const onCopy = async () => {
    try {
      await navigator.clipboard.writeText(promptRef.current?.value ?? '');
      toast('任务说明已复制');
    } catch {
      promptRef.current?.select();
      useApp.getState().notice('dialogueStatus', t('请复制选中的任务说明。'));
    }
  };

  const onFramesSubmit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const current = taskRef.current;
    if (!current) return;
    const taskId = current.id;
    void run(t('正在生成并核验试听版，原件保持不变…'), async () => {
      renderTask(
        await send<DialogueTask>('propose', {
          task_id: taskId,
          start_frame: startRef.current?.valueAsNumber ?? Number.NaN,
          end_frame: endRef.current?.valueAsNumber ?? Number.NaN,
        }),
      );
    });
  };

  const onDiscard = async () => {
    const current = taskRef.current;
    if (!current) return;
    if (!(await confirmAction(t('放弃口播任务？'), t('清除本次对白分析和试听版。原工程保持不变。'), t('放弃任务')))) return;
    void run(t('正在放弃任务…'), async () => {
      await send('discard', { task_id: current.id, preview_id: current.preview?.id ?? null });
      await refresh();
    });
  };

  const onRevise = () => {
    const current = taskRef.current;
    const preview = current?.preview;
    if (!current || !preview) return;
    const cut = preview.cut;
    const taskId = current.id;
    const previewId = preview.id;
    void run(t('正在撤回试听版…'), async () => {
      renderTask(await send<DialogueTask>('revise', { task_id: taskId, preview_id: previewId }), cut);
    });
  };

  const publish = (action: 'apply' | 'undo', id: string) => {
    void run(t('正在核对工程版本和素材…'), async () => {
      stop();
      const result = await send<{ revision: number }>(action, {
        preview_id: id,
        confirmed: true,
        confirm_native_closed: true,
        ...(action === 'apply' ? { accept_warnings: true } : {}),
      });
      toast(`${t('原生工程与成片已更新至 R')}${result.revision}`);
      const projectId = projectRef.current?.id;
      if (projectId) await useApp.getState().loadWorkspace(projectId, { reloadNative: true });
      await refresh();
    });
  };

  const onApply = () => {
    const preview = taskRef.current?.preview;
    if (checked && preview) publish('apply', preview.id);
  };

  const onUndo = async () => {
    if (!undo) return;
    const accepted = await confirmAction(
      t('撤销口播修改'),
      `${t('将恢复 R')}${undo.revision}${t(' 修改前的工程和成片，生成新版本并清除当前分析。请先保存并关闭原件。')}`,
      t('已关闭原件，撤销'),
    );
    if (accepted) publish('undo', undo.preview_id);
  };

  const onPauseChange = (event: ChangeEvent<HTMLSelectElement>) => {
    const value = event.target.value;
    setPause(value);
    const current = taskRef.current;
    const span = value === '' ? undefined : current?.pauses[Number(value)];
    if (!current || !span) return;
    const middle = middleHalf(span);
    const startText = String(middle.start_frame);
    setStart(startText);
    setEnd(String(middle.end_frame));
    atCut(false, true, startText);
  };

  const onStartChange = (event: ChangeEvent<HTMLInputElement>) => {
    setStart(event.target.value);
    setPause('');
  };

  const onEndChange = (event: ChangeEvent<HTMLInputElement>) => {
    setEnd(event.target.value);
    setPause('');
  };

  /* --- keyboard --------------------------------------------------------- */

  const handleKey = useCallback(
    (event: KeyboardEvent) => {
      const current = taskRef.current;
      const controls = controlsRef.current;
      if (!current || !controls || controls.disabled) return;
      if (event.altKey || event.ctrlKey || event.metaKey || event.isComposing) return;
      const target = event.target;
      if (target instanceof Element && target.matches('input:not([type=range]),select,textarea')) return;
      const key = event.key.toLowerCase();
      if (key === '1' || (key === '2' && current.preview)) {
        atCut(key === '2');
      } else if (!current.preview && (key === 'i' || key === 'o')) {
        const frame = seekRef.current?.value ?? '';
        if (key === 'i') setStart(frame);
        else setEnd(frame);
        setPause('');
      } else return;
      event.preventDefault();
    },
    [atCut],
  );

  useEffect(() => {
    if (!open) return;
    const listener = (event: KeyboardEvent) => {
      const root = document.getElementById('dialogueReview');
      if (!root || !(event.target instanceof Node) || !root.contains(event.target)) return;
      handleKey(event);
    };
    document.addEventListener('keydown', listener);
    return () => document.removeEventListener('keydown', listener);
  }, [open, handleKey]);

  /* --- derived view ----------------------------------------------------- */

  const preview = task?.preview ?? null;
  const cut: FrameSpan = preview?.cut ?? { start_frame: parseFrame(start), end_frame: parseFrame(end) };
  const cutLength = length(cut);
  const cutValid =
    !!task &&
    Number.isInteger(cut.start_frame) &&
    Number.isInteger(cut.end_frame) &&
    cut.start_frame >= 0 &&
    cut.end_frame <= task.frames &&
    cutLength > 0;
  const deltaText = !task
    ? ''
    : !cutValid
      ? t('请选择区间')
      : `${range(cut)}${t(' · 删 ')}${cutLength}${t(' 帧 / ')}${time(task, cutLength)} → ${task.frames - cutLength}${t(' 帧')}${
          cutLength > task.max_remove ? t(' · 超出可删帧数') : ''
        }`;

  const quietD = useMemo(() => (task ? quietBandPath(task) : ''), [task]);
  const envelopeD = useMemo(() => (task ? envelopePath(task) : ''), [task]);
  const lanes = useMemo(() => Object.entries(task?.protected_lanes ?? {}), [task]);

  const showSeed = stage === 'seed';
  const showSetup = stage === 'ready' && !task;
  const showTask = stage === 'ready' && !!task;
  const showResult = !!preview;
  const showFrames = !!task && !preview;
  const showUndo = stage === 'ready' && !!undo && !preview;
  const showSrt = stage === 'ready' && (!!task?.native_captions || !!undo?.captions);
  const showDiscard = stage === 'ready' && !!task;

  const fps = task?.frame_rate;
  const clockText = task && fps
    ? `${task.frames}${t(' 帧 · ')}${fps.num}${fps.den === 1 ? '' : `/${fps.den}`}${t(' fps · 最多可删 ')}${task.max_remove}${t(' 帧')}${task.noisy ? t(' · 底噪模式') : ''}`
    : '';
  const protectedText = task
    ? task.protected.length
      ? `${t('保持 ')}${task.protected.join('、')}${t(' 和标记不动')}`
      : t('保持其他轨道和标记不动')
    : '';
  const captionNote = task?.import_captions ? t('将新增字幕轨') : task?.native_captions ? t('原生字幕跟随') : t('不写字幕');
  const scopeText = `${t('V1 和 A1 一起剪，后段前移。')}${captionNote}${t('。MP4 不烧录字幕。')}`;
  const cueTitle = task?.native_captions ? t('原生字幕') : task?.whisper_model ? t('本机听写 · 请核对') : t('对白定位');
  const stageText = preview
    ? preview.actor === 'ai'
      ? t('外部提案 · 待确认')
      : t('手动选段 · 待确认')
    : t('选择要删去的区间');

  const bandLeft = task && cutValid ? percent(task, cut.start_frame) : '0%';
  const bandWidth = task && cutValid ? percent(task, cutLength) : '0%';

  return (
    <Modal
      id="dialogueReview"
      open={open}
      onOpenChange={next => {
        if (!next) close();
      }}
      locked={busy}
      size="xl"
      icon={<AudioLines className="size-4" />}
      title={<span id="dialogueTitle">{t('口播改片')}</span>}
      description={
        <span id="dialogueProject" className="font-mono break-words">
          {projectLabel}
        </span>
      }
    >
      <div id="dialogueBody" className="flex min-w-0 flex-col gap-3">
        <Notice slot="dialogueStatus" className="sticky top-0 z-10" />

        <fieldset
          id="dialogueControls"
          ref={controlsRef}
          disabled={busy}
          className="m-0 flex min-w-0 flex-col gap-3 border-0 p-0"
        >
          <section id="dialogueSeed" hidden={!showSeed} className="grid min-w-0 gap-3">
            <h3 className="text-[15px] font-semibold text-fg">{t('从一条原片开始')}</h3>
            <p className="text-xs leading-relaxed text-fg-3">
              {t('选一条带原声的 MP4 或 MOV，最长 90 秒，最高 1080p。按原画幅和固定帧率建立完整时间线，无需云模型。下一步再选停顿。')}
            </p>
            <Field label={t('口播原片')}>
              <select id="dialogueSource" value={source} onChange={event => setSource(event.target.value)}>
                {sources.length ? (
                  sources.map(item => (
                    <option key={item.role} value={item.role}>
                      {item.name}
                    </option>
                  ))
                ) : (
                  <option value="">{t('导入视频后重新打开口播改片')}</option>
                )}
              </select>
            </Field>
            <div className="flex flex-wrap items-center gap-2">
              <Button id="dialogueUpload" variant="default" onClick={onUpload}>
                {t('导入视频')}
              </Button>
              <Button id="dialogueCreate" variant="primary" disabled={!sources.length} onClick={onCreate}>
                {t('建立时间线')}
              </Button>
            </div>
          </section>

          <section id="dialogueSetup" hidden={!showSetup} className="grid min-w-0 gap-3">
            <h3 className="text-[15px] font-semibold text-fg">{t('找到想缩短的停顿')}</h3>
            <p className="text-xs leading-relaxed text-fg-3">
              {t('适用于 90 秒内、V1 画面和 A1 原声连续关联的工程。请先保存并关闭原件，同步最新成片。分析只读取工程副本。')}
            </p>
            <CheckLabel
              id="dialogueNoisy"
              className="w-full rounded-md bg-raised px-3 py-2"
              checked={noisy}
              onChange={event => setNoisy(event.target.checked)}
            >
              {t('录音有底噪，放宽低音量阈值（−48 → −36 dBFS）')}
            </CheckLabel>
            <CheckLabel
              id="dialogueWhisper"
              className="w-full rounded-md bg-raised px-3 py-2"
              checked={transcribe}
              disabled={!whisperReady}
              onChange={onWhisperChange}
            >
              {t('没有原生字幕时，用本机 Whisper 听写 A1')}
            </CheckLabel>
            <p id="dialogueNoWhisper" hidden={whisperReady} className="text-xs leading-relaxed text-fg-3">
              {t('未配置 Whisper。仍可用已有字幕和低音量区间定位。')}
            </p>
            <label
              id="dialogueImportOption"
              hidden={!transcribe}
              className="inline-flex min-w-0 w-full items-center gap-2 rounded-md bg-raised px-3 py-2 text-[13px] text-fg-2"
            >
              <input
                id="dialogueImport"
                type="checkbox"
                checked={importCaptions}
                onChange={event => setImportCaptions(event.target.checked)}
              />
              <span className="min-w-0">{t('确认改片时，将听写写入新字幕轨')}</span>
            </label>
            <CheckLabel
              id="dialogueShare"
              className="w-full rounded-md bg-raised px-3 py-2"
              checked={share}
              onChange={event => setShare(event.target.checked)}
            >
              {t('允许 Codex 读取本次对白、帧号和片段信息并提案')}
            </CheckLabel>
            <div className="flex flex-wrap items-center gap-2">
              <Button id="dialoguePrepare" variant="primary" onClick={onPrepare}>
                {t('分析口播')}
              </Button>
            </div>
          </section>

          <section id="dialogueTask" hidden={!showTask} className="grid min-w-0 gap-3">
            <div className="flex flex-wrap items-center gap-2">
              <strong id="dialogueStage" className="text-[13px] text-fg">
                {stageText}
              </strong>
              <span id="dialogueClock" className="font-mono text-xs text-fg-3">
                {clockText}
              </span>
              <span className="ml-auto inline-flex items-center gap-1.5 text-xs text-ok">
                <Lock className="size-3.5" aria-hidden="true" />
                <span id="dialogueProtected">{protectedText}</span>
              </span>
            </div>

            <div className="grid min-w-0 grid-cols-1 gap-3.5 md:grid-cols-[minmax(0,1.25fr)_minmax(0,1fr)]">
              <div className="min-w-0">
                <video
                  id="dialoguePlayer"
                  ref={playerRef}
                  controls
                  preload="metadata"
                  playsInline
                  aria-label={t('切点试听')}
                  className="aspect-video w-full rounded-lg bg-black"
                  onPlay={onPlay}
                  onTimeUpdate={position}
                  onSeeked={position}
                  onError={onPlayerError}
                />
                <p
                  id="dialogueLine"
                  hidden={!task?.cues.length}
                  className="min-h-[1.55em] pt-0.5 text-center text-[13px] break-words"
                >
                  {line}
                </p>
                <div className="mt-1.5 flex flex-wrap items-center justify-between gap-2">
                  <div
                    className="inline-flex items-center gap-0.5 rounded-lg border border-line bg-inset p-0.5"
                    role="group"
                    aria-label={t('切点前后试听')}
                  >
                    <button
                      id="dialogueBefore"
                      type="button"
                      aria-keyshortcuts="1"
                      aria-pressed={!after}
                      className={auditionClass(!after)}
                      onClick={() => atCut(false)}
                    >
                      <Kbd>1</Kbd>
                      <Play className="size-3" aria-hidden="true" />
                      {t('听原版')}
                    </button>
                    <button
                      id="dialogueAfter"
                      type="button"
                      aria-keyshortcuts="2"
                      aria-pressed={after}
                      hidden={!preview}
                      className={auditionClass(after)}
                      onClick={() => atCut(true)}
                    >
                      <Kbd>2</Kbd>
                      <Play className="size-3" aria-hidden="true" />
                      {t('听改后')}
                    </button>
                  </div>
                  <span id="dialoguePosition" ref={positionRef} className="font-mono text-xs text-playhead" />
                </div>
              </div>

              <div className="flex min-w-0 flex-col rounded-lg border border-line bg-panel p-3">
                <h3 id="dialogueCueTitle" className="mb-2 text-[13px] font-semibold text-fg">
                  {cueTitle}
                </h3>
                <div id="dialogueCues" className="max-h-[210px] min-h-0 flex-1 overflow-y-auto">
                  {task && !task.cues.length && (
                    <p className="text-xs leading-relaxed text-fg-3">
                      {t('没有对白文字。按低音量区间试听，或手动输入帧号。')}
                    </p>
                  )}
                  {task?.cues.map((cue, index) => {
                    const updated = preview?.after_cues[index];
                    const moved = !!updated && range(updated.span) !== range(cue.span);
                    return (
                      <button
                        key={`${cue.span.start_frame}-${cue.span.end_frame}-${index}`}
                        type="button"
                        aria-current={activeCue === index ? 'true' : undefined}
                        className={cn(
                          'grid w-full grid-cols-[2em_minmax(0,1fr)] gap-x-1 gap-y-0.5 rounded-md p-2 text-left break-words',
                          'hover:bg-hover',
                          activeCue === index && 'bg-accent-soft shadow-[inset_2px_0_var(--color-accent)]',
                        )}
                        onClick={() => listen(afterRef.current, (afterRef.current && updated ? updated : cue).span.start_frame)}
                      >
                        <span className="row-span-2 font-mono text-xs text-fg-3">
                          {String(index + 1).padStart(2, '0')}
                        </span>
                        <small className="font-mono text-[11px] text-fg-3">
                          {range(cue.span)}
                          {moved && updated && <b className="font-medium text-accent"> → {range(updated.span)}</b>}
                        </small>
                        <span className="text-[13px] text-fg">{cue.text}</span>
                      </button>
                    );
                  })}
                </div>
                <p id="dialogueScope" className="mt-2 border-t border-line pt-2 text-xs leading-relaxed text-fg-3">
                  {scopeText}
                </p>
              </div>
            </div>

            <div id="dialogueMap" className="min-w-0 rounded-lg border border-line bg-inset p-2.5">
              <div className="mb-2 flex flex-wrap items-center gap-x-3.5 gap-y-1 text-[11px] text-fg-3">
                <span>{t('原版时间轴')}</span>
                <span className="inline-flex items-center gap-1.5 before:size-2 before:rounded-sm before:bg-motion before:content-['']">
                  {t('低音量')}
                </span>
                <span className="inline-flex items-center gap-1.5 before:size-2 before:rounded-sm before:bg-warn before:content-['']">
                  {t('删除范围')}
                </span>
                <output
                  id="dialogueDelta"
                  aria-live="polite"
                  className="ml-auto min-w-0 font-mono text-xs break-words text-warn"
                >
                  {deltaText}
                </output>
              </div>
              <div className="grid grid-cols-[44px_minmax(0,1fr)] items-center">
                <span className="font-mono text-[11px] text-fg-2">A1</span>
                <div className="relative h-[46px] overflow-hidden rounded bg-line-strong focus-within:outline-2 focus-within:outline-accent">
                  <svg
                    id="dialogueWave"
                    viewBox="0 0 1000 48"
                    preserveAspectRatio="none"
                    aria-hidden="true"
                    className="block h-full w-full"
                  >
                    <path className="quiet-band" d={quietD} style={{ fill: 'var(--color-motion)' }} />
                    <path
                      className="envelope"
                      d={envelopeD}
                      style={{ fill: 'none', stroke: 'var(--color-video-edge)', strokeWidth: 1.3 }}
                    />
                  </svg>
                  <span
                    id="dialogueBand"
                    hidden={!cutValid}
                    className="pointer-events-none absolute inset-y-0 border-x-2 border-warn"
                    style={{
                      left: bandLeft,
                      width: bandWidth,
                      backgroundImage:
                        'repeating-linear-gradient(135deg, color-mix(in oklab, var(--color-warn) 28%, transparent) 0 6px, color-mix(in oklab, var(--color-warn) 42%, transparent) 6px 8px)',
                    }}
                  />
                  <span
                    id="dialogueHead"
                    ref={headRef}
                    className="pointer-events-none absolute inset-y-0 w-0.5 bg-playhead"
                  >
                    <i
                      aria-hidden="true"
                      className="absolute top-0 -left-1 h-0 w-0 border-x-[5px] border-t-[7px] border-x-transparent border-t-playhead"
                    />
                  </span>
                  <input
                    type="range"
                    id="dialogueSeek"
                    ref={seekRef}
                    min={0}
                    max={task ? task.frames - 1 : 0}
                    step={1}
                    defaultValue={0}
                    aria-label={t('按原版帧号定位')}
                    title={t('拖动或用左右键按帧定位')}
                    className="absolute inset-0 m-0 h-full w-full cursor-crosshair opacity-0"
                    onInput={onSeekInput}
                  />
                </div>
              </div>
              <div id="dialogueLanes">
                {task &&
                  lanes.map(([name, spans]) => (
                    <div
                      key={name}
                      title={`${name}${t(' 保持原位')}`}
                      className="mt-1 grid grid-cols-[44px_minmax(0,1fr)] items-center"
                    >
                      <span className="inline-flex items-center gap-1 font-mono text-[11px] text-fg-2">
                        {name}
                        <Lock className="size-3 text-ok" aria-hidden="true" />
                      </span>
                      <div className="relative h-3.5 overflow-hidden rounded bg-line-strong">
                        {spans.map(span => (
                          <span
                            key={`${span.start_frame}-${span.end_frame}`}
                            title={`${name} ${range(span)}${t(' 保持原位')}`}
                            className="absolute inset-y-0 rounded-sm border border-audio-edge bg-audio"
                            style={{ left: percent(task, span.start_frame), width: percent(task, length(span)) }}
                          />
                        ))}
                      </div>
                    </div>
                  ))}
              </div>
            </div>

            <form id="dialogueFrames" hidden={!showFrames} className="grid min-w-0 gap-3" onSubmit={onFramesSubmit}>
              <div className="grid grid-cols-1 items-end gap-2.5 sm:grid-cols-[minmax(0,1fr)_116px_116px_auto]">
                <Field label={t('低音量区间')}>
                  <select id="dialoguePause" value={pause} onChange={onPauseChange}>
                    <option value="">{task?.pauses.length ? t('选择区间或手动输入') : t('未找到，请手动输入')}</option>
                    {task?.pauses.map((span, index) => (
                      <option key={`${span.start_frame}-${span.end_frame}`} value={String(index)}>
                        {pauseLabel(task, span)}
                      </option>
                    ))}
                  </select>
                </Field>
                <Field label={t('起始帧（含）')}>
                  <input
                    id="dialogueStart"
                    ref={startRef}
                    type="number"
                    step={1}
                    min={0}
                    max={task ? task.frames - 1 : undefined}
                    required
                    value={start}
                    onChange={onStartChange}
                  />
                </Field>
                <Field label={t('结束帧（不含）')}>
                  <input
                    id="dialogueEnd"
                    ref={endRef}
                    type="number"
                    step={1}
                    min={1}
                    max={task ? task.frames : undefined}
                    required
                    value={end}
                    onChange={onEndChange}
                  />
                </Field>
                <Button
                  type="submit"
                  variant="primary"
                  className="self-end"
                  disabled={!cutValid || cutLength > (task?.max_remove ?? 0)}
                >
                  {t('生成试听版')}
                </Button>
              </div>
              <p className="text-xs leading-relaxed text-fg-3">
                {t('选一个区间，默认删去中间一半。可拖动波形定位，按 I 设起点、O 设终点。低音量也可能是轻声说话。')}
              </p>
              <details id="dialogueAgent" hidden={!task?.share} className="min-w-0">
                <summary className="cursor-pointer text-xs text-accent">{t('交给 Codex 选切点')}</summary>
                <p className="my-2 text-xs leading-relaxed text-fg-3">
                  {t('连接 CutBot MCP 后，把任务说明和你的要求一起发给 Codex。收到提案后点「刷新」。')}
                </p>
                <textarea id="dialoguePrompt" ref={promptRef} aria-label={t('Codex 任务说明')} readOnly rows={3} value={prompt} />
                <Button
                  id="dialogueCopy"
                  variant="default"
                  size="sm"
                  className="mt-2"
                  icon={<Copy className="size-3.5" aria-hidden="true" />}
                  onClick={onCopy}
                >
                  {t('复制任务说明')}
                </Button>
              </details>
            </form>

            <div id="dialogueResult" hidden={!showResult} className="grid min-w-0 gap-2.5">
              <details className="min-w-0">
                <summary className="cursor-pointer text-xs text-accent">{t('音画片段前后对照')}</summary>
                <div id="dialoguePairs" className="max-h-40 overflow-auto break-words">
                  {preview && task && (
                    <>
                      <p className="mb-1 text-xs leading-relaxed text-fg-3">{pairLine(t('原版'), task.pairs)}</p>
                      <p className="mb-1 text-xs leading-relaxed text-fg-3">{pairLine(t('改后'), preview.after_pairs)}</p>
                    </>
                  )}
                </div>
              </details>
              <div id="dialogueQuality" className="max-h-40 overflow-auto break-words">
                {preview && (
                  <>
                    <p className="mb-1 inline-flex items-center gap-1.5 text-xs text-ok">
                      <Check className="size-3.5" aria-hidden="true" />
                      {`${t('原生工程核验通过 · 完整解码 ')}${preview.quality.decoded_frames}${t(' 帧')}`}
                    </p>
                    {preview.warnings.map((warning, index) => (
                      <p key={`${index}-${warning}`} className="mb-1 text-xs text-warn">
                        {warning}
                      </p>
                    ))}
                    {QUALITY_SPANS.flatMap(([type, rawLabel]) =>
                      preview.quality[type].map(span => (
                        <Button
                          key={`${type}-${span.start_frame}-${span.end_frame}`}
                          variant="default"
                          size="sm"
                          className="mr-1.5 mb-1 h-6"
                          onClick={() => listen(true, span.start_frame)}
                        >
                          {`${t(rawLabel)} ${range(span)}`}
                        </Button>
                      )),
                    )}
                  </>
                )}
              </div>
              <div className="flex flex-wrap items-center gap-2 border-t border-line pt-3">
                <CheckLabel
                  id="dialogueChecked"
                  className="mr-auto"
                  checked={checked}
                  onChange={event => setChecked(event.target.checked)}
                >
                  {t('已试听、核对提示，原生工程已保存并关闭')}
                </CheckLabel>
                <Button id="dialogueRevise" variant="default" onClick={onRevise}>
                  {t('重选切点')}
                </Button>
                <Button id="dialogueApply" variant="primary" disabled={!checked} onClick={onApply}>
                  {t('应用此试听版')}
                </Button>
              </div>
            </div>
          </section>

          <div className="flex flex-wrap items-center gap-2 border-t border-line pt-2.5">
            <Button
              id="dialogueRefresh"
              variant="quiet"
              size="sm"
              icon={<RefreshCw className="size-3.5" aria-hidden="true" />}
              onClick={onRefresh}
            >
              {t('刷新')}
            </Button>
            <Button id="dialogueDiscard" variant="quiet" size="sm" hidden={!showDiscard} onClick={onDiscard}>
              {t('放弃任务')}
            </Button>
            <Button id="dialogueUndo" variant="default" size="sm" hidden={!showUndo} onClick={onUndo}>
              {undo ? `${t('撤销 R')}${undo.revision}${t(' 的口播修改')}` : ''}
            </Button>
            <a
              id="dialogueSrt"
              download="dialogue.srt"
              hidden={!showSrt}
              href={srtHref || undefined}
              className="btn ml-auto inline-flex h-[var(--control-md)] flex-none items-center justify-center gap-1.5 rounded-md border border-line bg-raised px-2 text-xs font-medium whitespace-nowrap text-fg hover:border-line-strong hover:bg-active"
            >
              {t('保存工程字幕')}
            </a>
          </div>
        </fieldset>
      </div>
    </Modal>
  );
}
