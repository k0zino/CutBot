import { useEffect, useRef, useState } from 'react';
import { Button } from '@/components/ui/Button';
import { Modal } from '@/components/ui/Modal';
import { Field } from '@/components/ui/surfaces';
import { api, ApiError, errorCode, errorMessage, post, projectUrl } from '@/lib/api';
import { elapsed, frameTicks, markerTicks, secondsFromTicks, timecode, TICKS_PER_SECOND } from '@/lib/format';
import type { FrameRate, Project } from '@/lib/types';
import { reloadAfterWrite, useApp } from '@/store/app';
import { useAssistant } from '@/store/assistant';
import { playheadTicks } from './player';
import { t } from '@/lib/i18n';

interface Line {
  id: string;
  start_frame: number;
  end_frame: number;
  text: string;
  speed: number;
}

interface Cue extends Line {
  voice: {
    id: string;
    model: string;
    speaker: number;
    speech_ticks: number;
    clip_ticks: number;
  } | null;
}

interface Speaker {
  id: number;
  name: string;
  language: string;
  gender: string;
}

interface Model {
  id: string;
  name: string;
  installed: boolean;
  managed: boolean;
  download_bytes: number;
  source_url: string;
  license: string;
  speakers: Speaker[];
}

interface Engine {
  runtime: boolean;
  runtime_url: string;
  models: Model[];
}

interface Narration {
  revision: number;
  project_revision: number;
  frame_rate: FrameRate;
  frames: number;
  cues: Cue[];
  confirmed: boolean;
  preview: string | null;
  applied: boolean;
  has_track: boolean;
  source_script: string | null;
  engine: Engine;
}

const draftLine = ({ id, start_frame, end_frame, text, speed }: Line): Line =>
  ({ id, start_frame, end_frame, text, speed });

const languages: Record<string, string> = {
  zh: '普通话', 'zh-en': '普通话，可夹读词典中的英文',
  en: '英语', 'en-us': '美式英语', 'en-gb': '英式英语',
};

function speakerLabel(speaker: Speaker): string {
  return `${t(languages[speaker.language] ?? speaker.language)} · ${t(speaker.gender === 'female' ? '女声' : '男声')} · ${speaker.name}`;
}

export function NarrationDialog({ project, exportRevision, initialFrame, onClose }: {
  project: Project;
  exportRevision: number;
  initialFrame?: number;
  onClose: () => void;
}) {
  const url = projectUrl(project, 'narration');
  const [view, setView] = useState<Narration | null>(null);
  const [lines, setLines] = useState<Line[]>([]);
  const [selected, select] = useState<string | null>(null);
  const [dirty, setDirty] = useState(false);
  const [busy, setBusy] = useState<string | null>(t('正在读取当前剪辑…'));
  const [error, setError] = useState('');
  const [setupError, setSetupError] = useState(false);
  const [voiceChoice, setVoiceChoice] = useState<{ model: string; speaker?: number } | null>(null);
  const [usesMix, setUsesMix] = useState(false);
  const [heard, setHeard] = useState(false);
  const [closed, setClosed] = useState(false);
  const video = useRef<HTMLVideoElement>(null);
  const solo = useRef<HTMLAudioElement>(null);
  const pendingSeek = useRef<{ duration: number; time: number } | null>(null);
  const firstPosition = useRef(useApp.getState().preview ? null : playheadTicks());

  function load(next: Narration, preserveDraft = false) {
    setView(next);
    if (!preserveDraft) {
      setLines(next.cues.map(draftLine));
      select(id => next.cues.find(cue => cue.id === id)?.id ?? next.cues[0]?.id ?? null);
      setDirty(false);
    }
    setUsesMix(!!next.preview);
    setHeard(false);
  }

  useEffect(() => {
    let mounted = true;
    void api<Narration>(url).then(next => {
      if (!mounted) return;
      const ticks = firstPosition.current;
      if (initialFrame !== undefined || ticks !== null) {
        const time = initialFrame !== undefined ? elapsed(initialFrame, next.frame_rate) : Number(ticks) / TICKS_PER_SECOND;
        pendingSeek.current = { duration: elapsed(next.frames, next.frame_rate), time };
      }
      load(next);
      let current = next.cues[0];
      if (initialFrame !== undefined) {
        const cue = next.cues.find(line => line.start_frame <= initialFrame && initialFrame < line.end_frame);
        if (cue) {
          current = cue;
          select(cue.id);
        }
      }
      setVoiceChoice(current?.voice ?? null);
    }).catch(reason => {
      if (mounted) setError(errorMessage(reason));
    }).finally(() => {
      if (mounted) setBusy(null);
    });
    return () => { mounted = false; };
  }, [url, initialFrame]);

  const cue = lines.find(line => line.id === selected);
  const result = !dirty ? view?.cues.find(line => line.id === selected)?.voice : undefined;
  const model = view?.engine.models.find(item => item.id === voiceChoice?.model)
    ?? view?.engine.models[0];
  const speaker = model?.speakers.find(item => item.id === voiceChoice?.speaker) ?? model?.speakers[0];
  const resultModel = result && view?.engine.models.find(item => item.id === result.model);
  const resultSpeaker = resultModel && resultModel.speakers.find(item => item.id === result.speaker);
  const tickPerFrame = view ? frameTicks(view.frame_rate) ?? 0 : 0;
  const overflow = result && cue ? result.speech_ticks - (cue.end_frame - cue.start_frame) * tickPerFrame : 0;
  const confirmed = view?.confirmed && !dirty && project.revision === view.project_revision;
  const mix = confirmed ? view.preview : null;
  const shownMovie = mix && usesMix ? `${url}/mix/${mix}` : projectUrl(project, `artifact/preview_video?v=${exportRevision}`);
  const canMix = confirmed && view.cues.every(line => line.voice && line.voice.clip_ticks <= (line.end_frame - line.start_frame) * tickPerFrame);
  const offered = useAssistant(state => state.script).trim() || view?.source_script;

  async function run(label: string, task: () => Promise<void>) {
    if (busy) return;
    setBusy(label);
    setError('');
    setSetupError(false);
    video.current?.pause();
    solo.current?.pause();
    try {
      await task();
    } catch (reason) {
      if (errorCode(reason) === 'revision_conflict') {
        await useApp.getState().loadWorkspace(project.id).catch(() => {});
        await api<Narration>(url).then(next => load(next, true)).catch(() => {});
      }
      setError(errorMessage(reason));
      setSetupError(reason instanceof ApiError && reason.code === 'local_tts' && reason.status === 503);
    } finally {
      setBusy(null);
    }
  }

  function change(label: string, operation: Record<string, unknown>) {
    if (!view) return;
    void run(label, async () => {
      const next = await post<Narration>(url, {
        expected_revision: view.project_revision,
        document_revision: view.revision,
        ...operation,
      });
      load(next);
      if (operation.action === 'apply') {
        const summary = next.has_track ? t('AI 旁白与成片已提交') : t('已移除 AI 旁白并更新成片');
        await reloadAfterWrite(project.id, 'studioStatus', `${summary} · R${next.project_revision}`);
      }
    });
  }

  function useFrame() {
    if (!video.current || !tickPerFrame || !view) return 0;
    const ticks = markerTicks(video.current.currentTime.toFixed(9));
    return ticks === null ? 0 : Math.min(view.frames, Number((ticks + BigInt(Math.floor(tickPerFrame / 2))) / BigInt(tickPerFrame)));
  }

  function markDirty() {
    setDirty(true);
    setUsesMix(false);
    setHeard(false);
  }

  function edit(next: Partial<Line>) {
    setLines(current => current.map(line => line.id === selected ? { ...line, ...next } : line));
    markDirty();
  }

  function add() {
    if (!view || lines.length >= 24) return;
    const max = view.frames;
    const position = useFrame();
    const ordered = [...lines].sort((a, b) => a.start_frame - b.start_frame);
    const gaps: { start: number; end: number }[] = [];
    let last = 0;
    for (const line of ordered) {
      if (line.start_frame > last) gaps.push({ start: last, end: line.start_frame });
      last = Math.max(last, line.end_frame);
    }
    if (last < max) gaps.push({ start: last, end: max });
    const gap = gaps.find(item => item.start <= position && position < item.end)
      ?? gaps.find(item => item.start > position) ?? gaps[0];
    if (!gap) {
      setError(t('当前时间线没有空余区间，请先缩短现有段落。'));
      return;
    }
    const start = position >= gap.end ? gap.start : Math.max(gap.start, position);
    const end = Math.min(gap.end, start + Math.ceil(3 * view.frame_rate.num / view.frame_rate.den));
    const line: Line = { id: crypto.randomUUID(), start_frame: start, end_frame: end, text: '', speed: 100 };
    setLines(current => [...current, line].sort((a, b) => a.start_frame - b.start_frame));
    select(line.id);
    setError('');
    markDirty();
  }

  function importScript(text: string) {
    if (!view) return;
    const words = [...text.trim()];
    const parts: string[] = [];
    let offset = 0;
    while (offset < words.length) {
      let end = Math.min(words.length, offset + 600);
      if (end < words.length) {
        const boundary = words.slice(offset + 399, end).findLastIndex(char => /[。！？.!?\n]/u.test(char));
        if (boundary >= 0) end = offset + 400 + boundary;
      }
      parts.push(words.slice(offset, end).join('').trim());
      offset = end;
    }
    const usable = parts.filter(Boolean);
    if (!usable.length || usable.length > Math.min(view.frames, 24)) {
      setError(t('文稿无法放进当前时间线。请先缩短文稿或手动分段。'));
      return;
    }
    let start = 0;
    let characters = 0;
    const imported = usable.map((part, index) => {
      characters += [...part].length;
      const remaining = usable.length - index - 1;
      const proposed = Math.floor(view.frames * characters / words.length);
      const end = remaining ? Math.max(start + 1, Math.min(view.frames - remaining, proposed)) : view.frames;
      const line: Line = { id: crypto.randomUUID(), start_frame: start, end_frame: end, text: part, speed: 100 };
      start = end;
      return line;
    });
    setLines(imported);
    select(imported[0].id);
    setError('');
    markDirty();
  }

  function seek(frame: number) {
    if (view && video.current) video.current.currentTime = elapsed(frame, view.frame_rate);
  }

  const close = () => {
    if (!dirty || window.confirm(t('这次文稿改动还未保存，确认关闭？'))) onClose();
  };

  return (
    <Modal
      id="narrationDialog" open onOpenChange={close} locked={!!busy} size="xl"
      title={t('为当前剪辑配音')}
      description={t('对着画面写旁白 → 确认画面与文稿 → 本机生成 → 试听混音并加入')}
    >
      {error && <p role="alert" className="mb-2 text-xs text-danger">{error}</p>}
      {busy && <p role="status" className="mb-2 text-xs text-accent">{busy}</p>}
      {!view ? null : (
        <div className="grid gap-3">
          <div className="grid items-start gap-3 md:grid-cols-2">
            <section className="grid gap-2" aria-label={t('旁白画面')}>
              <div className="flex items-center justify-between gap-2">
                <strong className="text-xs">{mix && usesMix ? t('旁白混音试听') : `${t('当前成片 R')}${exportRevision}`}</strong>
                {mix && (
                  <Button size="sm" variant="quiet" onClick={() => {
                    if (video.current) pendingSeek.current = { duration: video.current.duration, time: video.current.currentTime };
                    setUsesMix(!usesMix);
                  }}>
                    {usesMix ? t('听原版') : t('听混音')}
                  </Button>
                )}
              </div>
              <video
                ref={video} aria-label={mix && usesMix ? t('配音混音') : t('当前画面')} src={shownMovie}
                className="aspect-video w-full rounded-md bg-black object-contain" controls preload="metadata"
                onPlay={() => solo.current?.pause()}
                onLoadedMetadata={() => {
                  const target = pendingSeek.current;
                  pendingSeek.current = null;
                  if (target && video.current) video.current.currentTime = Math.min(target.duration, target.time);
                }}
              />
              <p className="text-xs text-fg-3">{t('先剪出故事再写旁白；想保留游戏对白、反应或打击音的地方可以留空。')}</p>
              <label className="flex items-center gap-2 text-xs">
                <input type="checkbox" checked={closed} disabled={!!busy} onChange={event => setClosed(event.target.checked)} />
                {t('已保存并关闭 FilmCraft 原件')}
              </label>
              <Button
                size="sm" variant="quiet" className="justify-self-start" disabled={!!busy || !closed}
                onClick={() => void run(t('正在重新导出保存的 FilmCraft 画面…'), async () => {
                  const refreshed = await post<Project>(`${url}/refresh`, {
                    expected_revision: view.project_revision, confirm_native_closed: true,
                  });
                  await reloadAfterWrite(project.id, 'studioStatus', `${t('已更新画面 · R')}${refreshed.revision}`);
                  load(await api<Narration>(url), dirty);
                })}
              >
                {t('更新画面')}
              </Button>
            </section>

            <section className="grid gap-2" aria-label={t('旁白文稿')}>
              <div className="flex flex-wrap gap-2">
                <Button size="sm" disabled={!!busy || lines.length >= 24} onClick={add}>{t('添加旁白段落')}</Button>
                {offered && !lines.length &&
                  <Button size="sm" disabled={!!busy} onClick={() => importScript(offered)} title={t('带入后按画面调整每段的起止位置')}>{t('带入口播稿')}</Button>}
              </div>
              <div aria-label={t('旁白段落')} className="flex max-h-24 flex-wrap gap-1 overflow-auto">
                {lines.map((line, index) => {
                  const voice = !dirty && view.cues.find(item => item.id === line.id)?.voice;
                  const label = voice
                    ? voice.clip_ticks > (line.end_frame - line.start_frame) * tickPerFrame ? t(' · 超出') : t(' · 已配音')
                    : confirmed ? t(' · 待生成') : '';
                  return (
                    <Button
                      size="sm" variant={line.id === selected ? 'primary' : 'quiet'} key={line.id}
                      aria-pressed={selected === line.id} disabled={!!busy} onClick={() => {
                        select(line.id);
                        if (voice) setVoiceChoice(voice);
                      }}
                    >
                      {index + 1} · {timecode(elapsed(line.start_frame, view.frame_rate))}{label}
                    </Button>
                  );
                })}
              </div>
              {cue && (
                <div className="grid gap-2">
                  <div className="grid grid-cols-2 gap-2">
                    {(['start_frame', 'end_frame'] as const).map((field, index) => (
                      <div key={field} className="grid gap-1">
                        <Field label={index ? t('结束帧（不含）') : t('开始帧')} htmlFor={`narration-${field}`}>
                          <input
                            id={`narration-${field}`} type="number" min={0} max={view.frames}
                            disabled={!!busy} value={cue[field]}
                            onChange={event => edit({ [field]: Number(event.target.value) })}
                          />
                        </Field>
                        <Button size="sm" variant="quiet" disabled={!!busy} onClick={() => edit({ [field]: useFrame() })}>
                          {index ? t('用播放位置设结束') : t('用播放位置设开始')}
                        </Button>
                      </div>
                    ))}
                  </div>
                  <Field label={t('这一段要说什么')} htmlFor="narrationText">
                    <textarea
                      id="narrationText" rows={4} maxLength={800} disabled={!!busy} value={cue.text}
                      onChange={event => edit({ text: event.target.value })}
                    />
                  </Field>
                  <div className="flex flex-wrap items-end gap-1.5">
                    <Field label={t('语速（%）')} htmlFor="narrationSpeed">
                      <input
                        id="narrationSpeed" type="number" min={75} max={150} value={cue.speed} disabled={!!busy}
                        onChange={event => edit({ speed: Number(event.target.value) })}
                      />
                    </Field>
                    <Button size="sm" variant="quiet" onClick={() => seek(cue.start_frame)}>{t('定位段首')}</Button>
                    <Button size="sm" variant="quiet" disabled={!!busy} onClick={() => {
                      const next = lines.filter(line => line.id !== selected);
                      setLines(next);
                      select(next[0]?.id ?? null);
                      markDirty();
                    }}>{t('移除这段')}</Button>
                  </div>
                  {model && speaker && (
                    <div className="grid grid-cols-[minmax(0,1fr)_minmax(0,1.45fr)] gap-2">
                      <Field label={t('配音模型')} htmlFor="narrationModel">
                        <select id="narrationModel" value={model.id} disabled={!!busy} onChange={event => {
                          setVoiceChoice({ model: event.target.value });
                          setSetupError(false);
                        }}>
                          {view.engine.models.map(item => (
                            <option key={item.id} value={item.id}>
                              {item.name}{!item.installed ? ` · ${t('待下载')}` : ''}
                            </option>
                          ))}
                        </select>
                      </Field>
                      <Field label={t('音色')} htmlFor="narrationSpeaker">
                        <select id="narrationSpeaker" value={speaker.id} disabled={!!busy}
                          onChange={event => setVoiceChoice({ model: model.id, speaker: Number(event.target.value) })}>
                          {model.speakers.map(item => <option value={item.id} key={item.id}>{speakerLabel(item)}</option>)}
                        </select>
                      </Field>
                    </div>
                  )}
                  {result && (
                    <div className="grid gap-1">
                      {resultModel && resultSpeaker && (
                        <p className="text-xs text-fg-3">{t('已生成：')}{resultModel.name} · {speakerLabel(resultSpeaker)}</p>
                      )}
                      <audio
                        ref={solo} aria-label={t('试听本段旁白')} className="w-full" controls preload="none"
                        src={`${url}/voice/${result.id}`} onPlay={() => video.current?.pause()}
                      />
                      <div className="flex flex-wrap items-center gap-2 text-xs">
                        <p className={overflow > 0 ? 'text-danger' : 'text-fg-3'}>
                          实际配音 {secondsFromTicks(result.speech_ticks)} 秒
                          {overflow > 0 && `${t(' · 超出约 ')}${secondsFromTicks(overflow)}${t(' 秒；调整区间、文稿或语速后再确认')}`}
                        </p>
                        <a className="text-accent underline" href={`${url}/voice/${result.id}`} download="旁白.wav">{t('下载本段 WAV')}</a>
                      </div>
                    </div>
                  )}
                  {confirmed && model && speaker && (
                    <Button
                      size="sm" className="justify-self-start"
                      disabled={!!busy || !view.engine.runtime || !model.installed}
                      onClick={() => change(t('正在本机合成这一段…'), {
                        action: 'generate', cue: cue.id, model: model.id, speaker: speaker.id,
                      })}
                    >
                      {result ? t('重新生成本段配音') : t('生成本段 AI 配音')}
                    </Button>
                  )}
                </div>
              )}
            </section>
          </div>

          <section className="grid gap-2 border-t border-line pt-2" aria-label={t('确认与混音')}>
            <div className="flex flex-wrap items-center gap-2">
              <Button size="sm" disabled={!!busy || !dirty} onClick={() => change(t('正在保存文稿…'), { action: 'save', lines })}>
                {t('保存文稿')}
              </Button>
              <Button
                size="sm" variant="primary" disabled={!!busy || !!confirmed || (!lines.length && !view.has_track)}
                onClick={() => change(t('正在核对画面和文稿…'), { action: 'confirm', lines })}
              >
                {t('确认此版画面和文稿')}
              </Button>
              <Button size="sm" disabled={!!busy || !canMix} onClick={() => change(t('正在生成含原声和配乐的混音…'), { action: 'preview' })}>
                {t('生成混音试听')}
              </Button>
              {view.applied && (
                <span className="text-xs text-accent">{view.has_track ? t('当前混音已加入时间线') : t('已提交移除旁白')}</span>
              )}
              {confirmed && <span className="text-xs text-fg-3">已确认 R{view.project_revision}</span>}
            </div>
            {!confirmed && view.cues.length > 0 && !view.applied && (
              <p className="text-xs text-fg-3">{t('重新确认后，画面和台词都没变的段落会保留已有配音。')}</p>
            )}
            {mix && (
              <div className="flex flex-wrap items-center gap-2">
                <label className="flex items-center gap-2 text-xs">
                  <input type="checkbox" checked={heard} disabled={!!busy} onChange={event => setHeard(event.target.checked)} />
                  {t('已试听这版混音')}
                </label>
                <Button
                  size="sm" variant="primary" disabled={!!busy || !heard || !closed}
                  onClick={() => change(t('正在提交已经试听的时间线和 MP4…'), {
                    action: 'apply', mix, confirm_native_closed: closed, confirm_audition: heard,
                  })}
                >
                  {lines.length ? t('加入独立旁白轨') : t('提交移除旁白')}
                </Button>
              </div>
            )}
          </section>

          <section className="grid gap-2 rounded-md border border-line p-2 text-xs" aria-label={t('本机配音模型')}>
            <h3 className="font-medium">{t('本机配音模型')}</h3>
            {!view.engine.runtime && (
              <p className="text-fg-3">
                <a className="text-accent underline" href={view.engine.runtime_url} target="_blank" rel="noreferrer">{t('下载 sherpa-onnx 推理程序')}</a>
                {' · '}{t('解包后将程序加入 PATH，或设置 CUTBOT_TTS_CLI，再重启 CutBot。')}
              </p>
            )}
            <ul className="grid gap-1.5">
              {view.engine.models.map(item => (
                <li key={item.id} className="flex flex-wrap items-center gap-x-2 gap-y-1">
                  <span className="font-medium">{item.name}</span>
                  <span className="text-fg-3">
                    {Array.from(new Set(item.speakers.map(voice => voice.language)))
                      .map(language => t(languages[language] ?? language)).join(' / ')}
                    {' · '}{item.installed ? t('已安装') : t('待下载')}
                  </span>
                  <a className="text-accent underline" href={item.source_url} target="_blank" rel="noreferrer">
                    {t('模型来源')} ({item.license})
                  </a>
                  {item.managed && (!item.installed || (setupError && item.id === model?.id)) && (
                    <Button
                      size="sm" disabled={!!busy} aria-label={`${t('下载并校验模型')} ${item.name}`}
                      onClick={() => void run(t('正在下载并校验模型文件…'), async () => {
                        const engine = await post<Engine>('/api/narration/model', { confirm_download: true, model: item.id });
                        setView({ ...view, engine });
                      })}
                    >
                      {t('下载并校验模型')} ({(item.download_bytes / 1048576).toFixed(1)} MiB)
                    </Button>
                  )}
                  {!item.installed && !item.managed && (
                    <span className="text-fg-3">{t('请检查 CUTBOT_TTS_MODEL_DIR 指向的模型文件。')}</span>
                  )}
                </li>
              ))}
            </ul>
          </section>
        </div>
      )}
    </Modal>
  );
}
