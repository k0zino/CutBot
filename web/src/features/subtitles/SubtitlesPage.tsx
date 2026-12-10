import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent } from 'react';
import { Download, Play, Plus, RefreshCw, Subtitles as SubtitlesIcon, Trash2, Upload } from '@/components/icons';
import { PageHeader } from '@/components/PageHeader';
import { Button, IconButton } from '@/components/ui/Button';
import { Notice } from '@/components/ui/feedback';
import { Badge, CheckLabel, Field, Panel, PanelHeader } from '@/components/ui/surfaces';
import { api, errorCode, errorMessage, jsonRequest } from '@/lib/api';
import { cn } from '@/lib/cn';
import { MS, parseSubtitleTime, subtitleSeconds } from '@/lib/format';
import type {
  SubtitleCatalog,
  SubtitleCue,
  SubtitleExported,
  SubtitlePart,
  SubtitleReview,
  SubtitleSpeaker,
} from '@/lib/types';
import { useApp } from '@/store/app';
import { confirmAction } from '@/store/ui';
import { SubtitleCueList, SubtitleGapList } from './SubtitleCueList';
import {
  cueRows,
  engineSentence,
  nextSpeakerId,
  rawListText,
  reviewMeta,
  SPEAKER_COLORS,
  speakerLabel,
  subtitlePath,
} from './subtitleModel';
import { t } from '@/lib/i18n';

interface Editing {
  /** Index into `review.cues`, or -1 while a new cue is being written. */
  index: number;
  raw: number | null;
  /** Prefilled bounds rather than an existing cue. */
  adding: boolean;
  existing: boolean;
}

interface Draft {
  start: string;
  end: string;
  text: string;
  checked: boolean;
  speaker: number | null;
}

const EMPTY_DRAFT: Draft = { start: '', end: '', text: '', checked: false, speaker: null };

const LANGUAGES = [
  { value: 'auto', label: '自动识别' },
  { value: 'zh', label: '中文' },
  { value: 'en', label: '英语' },
  { value: 'ja', label: '日语' },
  { value: 'ko', label: '韩语' },
  { value: 'es', label: '西班牙语' },
  { value: 'fr', label: '法语' },
  { value: 'de', label: '德语' },
];

const MAX_SOURCE_BYTES = 64 * 1024 * 1024;

export function SubtitlesPage() {
  const notice = useApp(state => state.notice);
  const [catalog, setCatalog] = useState<SubtitleCatalog | null>(null);
  const [review, setReview] = useState<SubtitleReview | null>(null);
  const [editing, setEditing] = useState<Editing | null>(null);
  const [draft, setDraft] = useState<Draft>(EMPTY_DRAFT);
  const [dirty, setDirty] = useState(false);
  const [busy, setBusy] = useState(false);
  const [flagsOnly, setFlagsOnly] = useState(false);
  const [gapsOpen, setGapsOpen] = useState(false);
  const [source, setSource] = useState<File | null>(null);
  const [dragging, setDragging] = useState(false);
  const [language, setLanguage] = useState('auto');
  const [partCount, setPartCount] = useState(3);
  const [exportSource, setExportSource] = useState<File | null>(null);
  const [exported, setExported] = useState<SubtitleExported[]>([]);

  const audioRef = useRef<HTMLAudioElement>(null);
  const fileRef = useRef<HTMLInputElement>(null);
  const textRef = useRef<HTMLTextAreaElement>(null);
  const stopAtRef = useRef<number | null>(null);
  const busyRef = useRef(false);
  const reviewRef = useRef<SubtitleReview | null>(null);
  const lastSelectionRef = useRef<string | null>(null);
  const startedRef = useRef(false);

  const diarizationHint = catalog?.diarization?.state === 'configured'
    ? `${t('本机说话人分离模型')} · ${catalog.diarization.model ?? ''}`
    : t('未配置本机说话人分离模型：「自动认人」先按停顿和音色粗分，装好模型后再跑会更准。');

  const say = useCallback(
    (message = '', error = false) => notice('subtitleStatus', message, error),
    [notice],
  );

  const stop = useCallback(() => {
    stopAtRef.current = null;
    audioRef.current?.pause();
  }, []);

  /** Point the editor at a cue (or at prefilled bounds) and clear the dirty flag. */
  const selectCue = useCallback((index: number, bounds?: { start_ticks: number; end_ticks: number }) => {
    const current = reviewRef.current;
    const cue = current ? current.cues[index] : undefined;
    const active = cue ?? bounds;
    setDirty(false);
    if (!active) {
      setEditing(null);
      setDraft(EMPTY_DRAFT);
      return;
    }
    setEditing({
      index,
      raw: cue?.raw_index ?? null,
      adding: !!bounds,
      existing: !!cue,
    });
    setDraft({
      start: subtitleSeconds(active.start_ticks),
      end: subtitleSeconds(active.end_ticks),
      text: cue?.text ?? '',
      checked: cue?.reviewed ?? false,
      speaker: cue?.speaker ?? null,
    });
  }, []);

  const applyReview = useCallback(
    (next: SubtitleReview | null, selected = 0) => {
      if (reviewRef.current?.id !== next?.id) {
        stop();
        const audio = audioRef.current;
        if (audio) {
          if (next) audio.src = `${subtitlePath(next.id)}/audio`;
          else {
            audio.removeAttribute('src');
            audio.load();
          }
        }
        setFlagsOnly(false);
        setGapsOpen(false);
      }
      reviewRef.current = next;
      setReview(next);
      if (!next) {
        setEditing(null);
        setDraft(EMPTY_DRAFT);
        setDirty(false);
        return;
      }
      lastSelectionRef.current = next.id;
      const summary = { id: next.id, name: next.name, revision: next.revision };
      setCatalog(current => {
        if (!current) return current;
        const at = current.reviews.findIndex(item => item.id === next.id);
        const reviews =
          at < 0
            ? [summary, ...current.reviews]
            : current.reviews.map((item, index) => (index === at ? summary : item));
        return { ...current, reviews };
      });
      selectCue(next.cues.length ? Math.min(selected, next.cues.length - 1) : -1);
    },
    [selectCue, stop],
  );

  const reload = useCallback(async () => {
    const next = await api<SubtitleCatalog>('/api/subtitles');
    setCatalog(next);
    const wanted = reviewRef.current?.id || lastSelectionRef.current;
    const id = next.reviews.find(item => item.id === wanted)?.id ?? next.reviews[0]?.id;
    applyReview(id ? await api<SubtitleReview>(subtitlePath(id)) : null);
  }, [applyReview]);

  /** One write at a time; every failure lands in the status line. */
  const work = useCallback(
    async (task: () => Promise<void>, message = '') => {
      if (busyRef.current) return;
      busyRef.current = true;
      setBusy(true);
      say(message);
      try {
        await task();
      } catch (error) {
        say(
          errorCode(error) === 'subtitle_conflict'
            ? `${errorMessage(error)}${t(' 可用右上的刷新按钮读取新版。')}`
            : errorMessage(error),
          true,
        );
      } finally {
        busyRef.current = false;
        setBusy(false);
      }
    },
    [say],
  );

  const listen = useCallback(
    async (start: number, end: number) => {
      const current = reviewRef.current;
      const audio = audioRef.current;
      if (!current || !audio) return;
      if (start < 0 || end <= start || end > current.duration_ticks) {
        say(t('请输入音轨内的有效开始和结束时间，最多三位小数。'), true);
        return;
      }
      audio.currentTime = start / (MS * 1000);
      stopAtRef.current = end / (MS * 1000);
      try {
        await audio.play();
      } catch (error) {
        if ((error as { name?: string } | null)?.name !== 'AbortError') {
          say(t('无法播放听审音轨，请尝试音频控件。'), true);
        }
      }
    },
    [say],
  );

  const discard = useCallback(
    () =>
      !dirty ||
      confirmAction(t('放弃这段未保存的修改？'), t('已保存的字幕和原始听写不会改变。'), t('放弃修改')),
    [dirty],
  );

  // Audition cut-off, and the pause that leaves the page has to stop playback.
  useEffect(() => {
    const audio = audioRef.current;
    if (!audio) return;
    const onTimeUpdate = () => {
      const stopAt = stopAtRef.current;
      if (stopAt != null && audio.currentTime >= stopAt) {
        const end = stopAt;
        stopAtRef.current = null;
        audio.pause();
        audio.currentTime = end;
      }
    };
    const onPause = () => {
      if (audio.paused) stopAtRef.current = null;
    };
    audio.addEventListener('timeupdate', onTimeUpdate);
    audio.addEventListener('pause', onPause);
    return () => {
      audio.removeEventListener('timeupdate', onTimeUpdate);
      audio.removeEventListener('pause', onPause);
      stopAtRef.current = null;
      audio.pause();
    };
  }, []);

  // Catalog on mount; `work` already refuses to run twice.
  useEffect(() => {
    if (startedRef.current) return;
    startedRef.current = true;
    void work(reload);
  }, [reload, work]);

  async function save(cues: SubtitleCue[], focus: number | undefined, speakers?: SubtitleSpeaker[], parts?: SubtitlePart[]) {
    const current = reviewRef.current;
    if (!current) return;
    await work(async () => {
      const saved = await jsonRequest<SubtitleReview>(subtitlePath(current.id), 'PUT', {
        expected_revision: current.revision,
        cues,
        speakers: speakers ?? current.speakers,
        parts: parts ?? current.parts,
      });
      const match = saved.cues.findIndex(cue => cue.start_ticks === focus);
      applyReview(saved, Math.max(0, match));
      say(t('已保存。原始听写未改动。'));
    });
  }

  async function chooseCue(index: number) {
    if (editing?.index === index || !(await discard())) return;
    selectCue(index);
    stop();
    const audio = audioRef.current;
    const cue = reviewRef.current?.cues[index];
    if (audio && cue) audio.currentTime = cue.start_ticks / (1000 * MS);
  }

  async function auditionGap(gap: SubtitleReview['gaps'][number]) {
    if (!(await discard())) return;
    selectCue(-1, {
      start_ticks: gap.start_ticks,
      end_ticks: Math.min(gap.end_ticks, gap.start_ticks + 3000 * MS),
    });
    void listen(gap.start_ticks, Math.min(gap.end_ticks, gap.start_ticks + 8000 * MS));
  }

  async function addCue() {
    const current = reviewRef.current;
    const audio = audioRef.current;
    if (!current || !audio) return;
    if (!(await discard())) return;
    stop();
    const limit = Math.floor(current.duration_ticks / MS) * MS;
    const start = Math.min(Math.floor(audio.currentTime * 1000) * MS, limit - MS);
    selectCue(-1, { start_ticks: start, end_ticks: Math.min(limit, start + 1500 * MS) });
    textRef.current?.focus();
  }

  async function submitCue(event: FormEvent) {
    event.preventDefault();
    const current = reviewRef.current;
    if (!dirty || !editing || busyRef.current || !current) return;
    const cue: SubtitleCue = {
      start_ticks: parseSubtitleTime(draft.start),
      end_ticks: parseSubtitleTime(draft.end),
      text: draft.text,
      raw_index: editing.raw,
      reviewed: draft.checked,
      speaker: draft.speaker,
    };
    if (
      cue.start_ticks < 0 ||
      cue.end_ticks <= cue.start_ticks ||
      cue.end_ticks > current.duration_ticks ||
      !cue.text.trim()
    ) {
      say(t('请填写正文并检查起止时间（秒，最多三位小数）。'), true);
      return;
    }
    const cues = current.cues.slice();
    if (editing.index < 0) cues.push(cue);
    else cues[editing.index] = cue;
    await save(cues, cue.start_ticks);
  }

  /** Speakers live in the review, so one write renames or recolours every line. */
  async function saveSpeakers(speakers: SubtitleSpeaker[], cues?: SubtitleCue[]) {
    const current = reviewRef.current;
    if (!current) return;
    await save(cues ?? current.cues, undefined, speakers);
  }

  async function addSpeaker() {
    const current = reviewRef.current;
    if (!current) return;
    const id = nextSpeakerId(current.speakers);
    await saveSpeakers([
      ...current.speakers,
      { id, name: `${t('说话人')} ${current.speakers.length + 1}`, color: SPEAKER_COLORS[current.speakers.length % SPEAKER_COLORS.length] },
    ]);
  }

  async function renameSpeaker(speaker: SubtitleSpeaker, name: string) {
    const current = reviewRef.current;
    if (!current || name.trim() === speaker.name.trim()) return;
    await saveSpeakers(current.speakers.map(item => (item.id === speaker.id ? { ...item, name: name.trim() } : item)));
  }

  async function recolorSpeaker(speaker: SubtitleSpeaker, color: string) {
    const current = reviewRef.current;
    if (!current || color === speaker.color) return;
    await saveSpeakers(current.speakers.map(item => (item.id === speaker.id ? { ...item, color } : item)));
  }

  /** One write for the parts: rename, move a boundary, add or drop a part. */
  async function saveParts(parts: SubtitlePart[]) {
    const current = reviewRef.current;
    if (!current) return;
    await save(current.cues, undefined, current.speakers, parts);
  }

  async function autoParts(count: number) {
    const current = reviewRef.current;
    if (!current) return;
    await work(async () => {
      const saved = await jsonRequest<SubtitleReview>(`${subtitlePath(current.id)}/auto-parts`, 'POST', { count });
      applyReview(saved, 0);
      say(t('已按最长的停顿分段。可以改名、调时间，或者删掉不想要的段。'));
    });
  }

  function addPart() {
    const current = reviewRef.current;
    if (!current) return;
    const last = current.parts.at(-1);
    const start = last ? last.end_ticks : 0;
    const end = Math.min(current.duration_ticks, start + (current.duration_ticks - start) / 2 || current.duration_ticks);
    if (end <= start) return;
    void saveParts([...current.parts, { id: (last?.id ?? 0) + 1, title: `${t('第')} ${current.parts.length + 1} P`, start_ticks: start, end_ticks: end }]);
  }

  function updatePart(part: SubtitlePart, change: Partial<SubtitlePart>) {
    const current = reviewRef.current;
    if (!current) return;
    void saveParts(current.parts.map(item => (item.id === part.id ? { ...item, ...change } : item)));
  }

  function removePart(part: SubtitlePart) {
    const current = reviewRef.current;
    if (!current) return;
    void saveParts(current.parts.filter(item => item.id !== part.id));
  }

  /** Cut every part out of the uploaded source and write its subtitles beside it. */
  async function exportParts() {
    const current = reviewRef.current;
    if (!current || !exportSource) return;
    await work(async () => {
      const files = await api<SubtitleExported[]>(
        `${subtitlePath(current.id)}/export?expected_revision=${current.revision}`,
        { method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body: exportSource },
      );
      setExported(files);
      say(t('已导出：每段一个视频，字幕在旁边。'));
    });
  }

  /** Ask the harness who speaks: a local model when configured, a rough guess otherwise. */
  async function diarize() {
    const current = reviewRef.current;
    if (!current) return;
    await work(async () => {
      const saved = await api<SubtitleReview>(`${subtitlePath(current.id)}/diarize`, { method: 'POST' });
      applyReview(saved, 0);
      say(
        saved.speakers.length
          ? t('已自动认人。这只是初稿，请核对后再导出。')
          : t('没有识别出不同的人；可以手动添加说话人。'),
      );
    });
  }

  async function removeSpeaker(speaker: SubtitleSpeaker) {
    const current = reviewRef.current;
    if (!current) return;
    await saveSpeakers(
      current.speakers.filter(item => item.id !== speaker.id),
      current.cues.map(cue => (cue.speaker === speaker.id ? { ...cue, speaker: null } : cue)),
    );
  }

  async function removeCue() {
    const current = reviewRef.current;
    if (!current || !editing) return;
    if (!(await confirmAction(t('移除此字幕段？'), t('此段不会出现在 SRT 中，仍保留原始听写。'), t('移除'), true))) return;
    const cues = current.cues.filter((_, index) => index !== editing.index);
    await save(cues, cues[editing.index]?.start_ticks ?? cues.at(-1)?.start_ticks);
  }

  async function deleteReview() {
    const current = reviewRef.current;
    if (!current) return;
    if (
      !(await confirmAction(
        t('删除这份字幕审阅？'),
        t('删除本机听审音轨、原始听写及修改。不会删除导入的源文件或已下载的 SRT。'),
        t('删除'),
        true,
      ))
    ) {
      return;
    }
    await work(async () => {
      await jsonRequest<unknown>(subtitlePath(current.id), 'DELETE', {
        expected_revision: current.revision,
      });
      applyReview(null);
      await reload();
      say(t('已删除本机审阅。'));
    });
  }

  async function reloadClick() {
    if (await discard()) void work(reload);
  }

  async function changeReview(id: string) {
    const current = reviewRef.current;
    if (!current || id === current.id || !(await discard())) return;
    await work(async () => applyReview(await api<SubtitleReview>(subtitlePath(id))));
  }

  async function submitTranscribe(event: FormEvent) {
    event.preventDefault();
    if (!source || busyRef.current || !(await discard())) return;
    if (!source.size || source.size > MAX_SOURCE_BYTES) {
      say(t('请选择非空且不超过 64 MiB 的文件。'), true);
      return;
    }
    const query = new URLSearchParams({ name: source.name, language });
    await work(async () => {
      const next = await api<SubtitleReview>(`/api/subtitles?${query}`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/octet-stream' },
        body: source,
      });
      if (fileRef.current) fileRef.current.value = '';
      setSource(null);
      applyReview(next);
      say(next.cues.length ? t('听写已完成。请在下载前核对字幕。') : t('没有识别到可用字幕。可试听音轨、手动补写。'));
    }, t('正在提取音轨并在本机转写…'));
  }

  const ready = catalog?.engine.state === 'configured';
  const { rows, pending } = useMemo(
    () => (review ? cueRows(review, flagsOnly) : { rows: [], pending: 0 }),
    [review, flagsOnly],
  );
  const canDownload = !busy && !dirty && !!review?.cues.length;
  const originalRaw = review && editing && editing.raw != null ? review.raw[editing.raw] : undefined;

  return (
    <section
      id="subtitlesPage"
      aria-labelledby="subtitlesTitle"
      className="page-shell subtitles-shell"
    >
      <PageHeader
        title={<span id="subtitlesTitle">{t('字幕审阅')}</span>}
        description={t('只取第一条音轨，不超过 5 分钟、64 MiB。听审音轨和字幕留在本机，不修改源文件或剪辑工程。')}
        actions={
          <Button id="reloadSubtitles" title={t('重新读取本机字幕')}
            icon={<RefreshCw size={15} />} disabled={busy} onClick={() => void reloadClick()}>
            {t('重新检查')}
          </Button>
        }
      />

      <form
        id="transcribeForm"
        aria-describedby="subtitleEngine"
        className={cn('subtitle-transcribe surface grid gap-4 p-4', !review && 'subtitle-onboarding')}
        onSubmit={submitTranscribe}
      >
        <div className="transcribe-heading flex items-center gap-3">
          <span className="flex size-10 flex-none items-center justify-center rounded-lg bg-accent-soft text-accent" aria-hidden="true">
            <SubtitlesIcon className="size-5" />
          </span>
          <div className="min-w-0">
            <h2 className="text-[14px] font-semibold text-fg">
              {catalog && !ready ? t('本机转写尚未就绪') : t('本地音频或视频')}
            </h2>
            <p id="subtitleEngine" className="mt-0.5 text-xs text-fg-3">
              {catalog ? engineSentence(catalog.engine) : t('正在读取本机转写配置…')}
            </p>
          </div>
        </div>
        <div className="subtitle-inputs" hidden={!ready}>
          <input id="subtitleFile" ref={fileRef} type="file" hidden disabled={busy || !ready}
            accept="audio/*,video/*,.wav,.mp3,.flac,.m4a,.ogg,.mp4,.mov,.mkv,.webm"
            onChange={event => setSource(event.target.files?.[0] ?? null)} />
          <button type="button" className="import-drop" disabled={busy || !ready} data-drag={dragging}
            onClick={() => fileRef.current?.click()}
            onDragOver={event => { event.preventDefault(); setDragging(true); }}
            onDragLeave={() => setDragging(false)}
            onDrop={event => {
              event.preventDefault();
              setDragging(false);
              if (ready && !busy && event.dataTransfer.files.length) setSource(event.dataTransfer.files[0]);
            }}>
            <Upload size={17} />
            <span className="truncate">{source?.name || t('点击选择或拖入音频、视频')}</span>
          </button>
          <Field label={t('原声语言')}>
            <select
              id="subtitleLanguage"
              value={language}
              disabled={busy || !ready}
              onChange={event => setLanguage(event.target.value)}
            >
              {LANGUAGES.map(option => (
                <option key={option.value} value={option.value}>
                  {t(option.label)}
                </option>
              ))}
            </select>
          </Field>
          <Button
            id="transcribe"
            type="submit"
            variant="primary"
            size="lg"
            disabled={busy || !ready || !source}
          >
            {t('开始本机转写')}
          </Button>
        </div>
      </form>

      <Notice slot="subtitleStatus" />

      <section id="subtitleReview" aria-label={t('听审与修正')} hidden={!review} className="grid min-w-0 gap-3">
        <div className="flex flex-wrap items-end gap-2">
          <Field label={t('本机记录')} className="min-w-[220px] flex-1 md:max-w-[360px]">
            <select
              id="subtitleSelect"
              aria-label={t('选择字幕审阅记录')}
              value={review?.id ?? ''}
              disabled={busy}
              onChange={event => void changeReview(event.target.value)}
            >
              {(catalog?.reviews ?? []).map(info => (
                <option key={info.id} value={info.id}>
                  {`${info.name} · R${info.revision}`}
                </option>
              ))}
            </select>
          </Field>
          <IconButton
            id="deleteSubtitleReview"
            label={t('删除这份字幕审阅')}
            disabled={busy}
            onClick={() => void deleteReview()}
          >
            <Trash2 className="size-4" aria-hidden="true" />
          </IconButton>
          <a
            id="downloadSubtitles"
            download
            href={canDownload && review ? `${subtitlePath(review.id)}/srt?expected_revision=${review.revision}` : undefined}
            aria-disabled={!canDownload}
            title={dirty ? t('请先保存这一段。') : ''}
            className={cn(
              'btn inline-flex h-[var(--control-lg)] flex-none items-center justify-center gap-1.5 rounded-md border border-line px-3 text-[13px] font-medium whitespace-nowrap select-none',
              canDownload
                ? 'bg-raised text-fg hover:border-line-strong hover:bg-active'
                : 'pointer-events-none bg-raised text-fg-disabled',
            )}
          >
            <Download className="size-3.5" aria-hidden="true" />
            {t('下载 SRT')}
          </a>
        </div>

        <div className="flex flex-wrap items-center gap-3">
          <audio
            id="subtitleAudio"
            ref={audioRef}
            controls
            preload="metadata"
            aria-label={t('听审音轨')}
            className="w-full max-w-[410px]"
          />
          <p id="subtitleMeta" className="text-[11px] text-fg-3">
            {review ? reviewMeta(review) : ''}
          </p>
        </div>

        <section id="subtitleSpeakers" className="grid gap-2 surface p-3">
          <div className="flex items-center gap-2">
            <h3 className="text-[11px] font-medium text-fg-3">{t('说话人')}</h3>
            <span className="text-[11px] text-fg-3">
              {review?.speakers.length ? `${review.speakers.length}${t(' 人')}` : ''}
            </span>
            <Button
              id="diarizeSubtitles"
              variant="default"
              size="sm"
              className="ml-auto"
              disabled={busy || !review}
              onClick={() => void diarize()}
            >
              {t('自动认人')}
            </Button>
            <Button
              id="addSubtitleSpeaker"
              variant="quiet"
              size="sm"
              disabled={busy || !review}
              icon={<Plus className="size-3.5" aria-hidden="true" />}
              onClick={() => void addSpeaker()}
            >
              {t('添加说话人')}
            </Button>
          </div>
          {review?.speakers.length ? (
            <div className="grid gap-1.5">
              {review.speakers.map(speaker => (
                <div key={speaker.id} className="flex flex-wrap items-center gap-2 rounded-md border border-line px-2 py-1.5">
                  <span className="size-3 flex-none rounded-full" style={{ background: speaker.color }} aria-hidden="true" />
                  <input
                    className="!h-[var(--control-sm)] min-w-[8ch] flex-1"
                    defaultValue={speaker.name}
                    aria-label={t('说话人名字')}
                    disabled={busy}
                    onBlur={event => void renameSpeaker(speaker, event.target.value)}
                    onKeyDown={event => {
                      if (event.key === 'Enter') event.currentTarget.blur();
                    }}
                  />
                  <span className="text-[11px] text-fg-3">
                    {`${review.cues.filter(cue => cue.speaker === speaker.id).length}${t(' 句')}`}
                  </span>
                  <div className="flex items-center gap-1" role="radiogroup" aria-label={t('说话人颜色')}>
                    {SPEAKER_COLORS.map(color => (
                      <button
                        key={color}
                        type="button"
                        role="radio"
                        aria-checked={speaker.color === color}
                        aria-label={color}
                        disabled={busy}
                        onClick={() => void recolorSpeaker(speaker, color)}
                        className={cn(
                          'size-3.5 rounded-full border',
                          speaker.color === color ? 'border-fg' : 'border-transparent',
                        )}
                        style={{ background: color }}
                      />
                    ))}
                  </div>
                  {review && (
                    <a
                      className="text-[11px] text-accent hover:underline"
                      href={`${subtitlePath(review.id)}/srt?expected_revision=${review.revision}&speaker=${speaker.id}`}
                      download
                    >
                      {t('下载字幕')}
                    </a>
                  )}
                  <IconButton
                    label={t('删除说话人')}
                    size="sm"
                    disabled={busy}
                    onClick={() => void removeSpeaker(speaker)}
                  >
                    <Trash2 className="size-3.5" aria-hidden="true" />
                  </IconButton>
                </div>
              ))}
            </div>
          ) : (
            <p className="text-xs text-fg-3">{t('还没有说话人。加一个，再把字幕归给他；改名和换色会对这个人的所有字幕生效。')}</p>
          )}
          <p className="text-[11px] text-fg-3">{diarizationHint}</p>
        </section>

        <section id="subtitleParts" className="grid gap-2 surface p-3">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="text-[11px] font-medium text-fg-3">{t('分段')}</h3>
            <span className="text-[11px] text-fg-3">
              {review?.parts.length ? `${review.parts.length}${t(' 段')}` : ''}
            </span>
            <label className="ml-auto flex items-center gap-1 text-[11px] text-fg-3">
              {t('分成')}
              <input
                id="partCount"
                type="number"
                min={1}
                max={32}
                value={partCount}
                disabled={busy || !review}
                onChange={event => setPartCount(Math.max(1, Math.min(32, Number(event.target.value) || 1)))}
                className="!h-[var(--control-sm)] w-14"
              />
              {t('段')}
            </label>
            <Button id="autoParts" variant="default" size="sm" disabled={busy || !review} onClick={() => void autoParts(partCount)}>
              {t('自动分段')}
            </Button>
            <Button id="addPart" variant="quiet" size="sm" disabled={busy || !review} onClick={addPart}>
              {t('加一段')}
            </Button>
          </div>
          {review?.parts.length ? (
            <div className="grid gap-1.5">
              {review.parts.map(part => (
                <div key={part.id} className="flex flex-wrap items-center gap-2 rounded-md border border-line px-2 py-1.5">
                  <span className="text-[11px] text-fg-3">#{part.id}</span>
                  <input
                    className="!h-[var(--control-sm)] min-w-[8ch] flex-1"
                    defaultValue={part.title}
                    aria-label={t('分段标题')}
                    disabled={busy}
                    onBlur={event => updatePart(part, { title: event.target.value })}
                    onKeyDown={event => {
                      if (event.key === 'Enter') event.currentTarget.blur();
                    }}
                  />
                  <input
                    className="!h-[var(--control-sm)] w-20"
                    defaultValue={subtitleSeconds(part.start_ticks)}
                    aria-label={t('开始（秒）')}
                    disabled={busy}
                    onBlur={event => {
                      const value = parseSubtitleTime(event.target.value);
                      if (Number.isFinite(value)) updatePart(part, { start_ticks: value });
                    }}
                  />
                  <input
                    className="!h-[var(--control-sm)] w-20"
                    defaultValue={subtitleSeconds(part.end_ticks)}
                    aria-label={t('结束（秒）')}
                    disabled={busy}
                    onBlur={event => {
                      const value = parseSubtitleTime(event.target.value);
                      if (Number.isFinite(value)) updatePart(part, { end_ticks: value });
                    }}
                  />
                  <span className="text-[11px] text-fg-3">
                    {`${review.cues.filter(cue => cue.start_ticks >= part.start_ticks && cue.start_ticks < part.end_ticks).length}${t(' 句')}`}
                  </span>
                  <IconButton label={t('删除这一段')} size="sm" disabled={busy} onClick={() => removePart(part)}>
                    <Trash2 className="size-3.5" aria-hidden="true" />
                  </IconButton>
                </div>
              ))}
            </div>
          ) : (
            <p className="text-xs text-fg-3">{t('还没有分段。点「自动分段」按最长的停顿切开，或者手动加一段。')}</p>
          )}
        </section>

        <section id="subtitleExport" className="grid gap-2 surface p-3">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="text-[11px] font-medium text-fg-3">{t('导出')}</h3>
            <span className="text-[11px] text-fg-3">{t('每段一个视频，旁边带 SRT（名字）和 ASS（颜色）。')}</span>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <input
              id="exportSource"
              type="file"
              accept="video/*"
              disabled={busy || !review}
              onChange={event => setExportSource(event.target.files?.[0] ?? null)}
              className="text-xs"
            />
            <Button
              id="exportParts"
              variant="primary"
              size="sm"
              disabled={busy || !review || !exportSource}
              onClick={() => void exportParts()}
            >
              {t('导出各段')}
            </Button>
          </div>
          {exported.length > 0 && review && (
            <ul className="grid gap-1">
              {exported.map(item => (
                <li key={item.id} className="flex flex-wrap items-center gap-3 text-xs">
                  <strong className="text-fg">{item.title}</strong>
                  <a className="text-accent hover:underline" href={`${subtitlePath(review.id)}/exports/${item.video}`} download>
                    {t('下载视频')}
                  </a>
                  <a className="text-accent hover:underline" href={`${subtitlePath(review.id)}/exports/${item.srt}`} download>
                    {t('下载 SRT')}
                  </a>
                  <a className="text-accent hover:underline" href={`${subtitlePath(review.id)}/exports/${item.ass}`} download>
                    {t('下载 ASS')}
                  </a>
                </li>
              ))}
            </ul>
          )}
        </section>

        <div className="grid min-w-0 overflow-hidden surface md:grid-cols-[minmax(0,.85fr)_minmax(0,1fr)]">
          <Panel className="min-w-0 border-b border-line md:border-r md:border-b-0">
            <PanelHeader
              title={
                <span id="subtitleCount">
                  {review ? `${review.cues.length}${t(' 段 · ')}${pending}${t(' 待复核')}` : t('字幕段')}
                </span>
              }
              actions={
                <>
                  {pending > 0 && <Badge tone="warn">待复核 {pending}</Badge>}
                  <CheckLabel className="text-xs">
                    <input
                      id="subtitleFlagsOnly"
                      type="checkbox"
                      checked={flagsOnly}
                      disabled={busy}
                      onChange={event => setFlagsOnly(event.target.checked)}
                    />
                    {t('只看待复核')}
                  </CheckLabel>
                </>
              }
            />
            <SubtitleCueList
              speakers={review?.speakers ?? []}
              rows={rows}
              filtered={flagsOnly}
              activeIndex={editing?.index ?? null}
              disabled={busy}
              onSelect={index => void chooseCue(index)}
            />
            <details
              id="subtitleGaps"
              hidden={!review?.gaps.length}
              open={gapsOpen}
              onToggle={event => setGapsOpen(event.currentTarget.open)}
              className="border-t border-line px-3 py-2"
            >
              <summary id="subtitleGapCount" className="cursor-pointer text-xs text-fg-2 select-none">
                {`${t('未覆盖的声音 · ')}${review?.gaps.length ?? 0}${t(' 处')}`}
              </summary>
              <p className="mt-1.5 text-[11px] leading-relaxed text-fg-3">
                {t('原始转写未覆盖这些较响的区间，可能只是背景声。')}
              </p>
              <SubtitleGapList
                gaps={review?.gaps ?? []}
                disabled={busy}
                onAudition={gap => void auditionGap(gap)}
              />
            </details>
          </Panel>

          <Panel className="min-w-0">
            <PanelHeader
              title={<span id="subtitleEditorTitle">{editing?.adding ? t('补写字幕') : t('修正字幕')}</span>}
              actions={
                <Button
                  id="addSubtitleCue"
                  variant="default"
                  size="sm"
                  icon={<Plus className="size-3.5" aria-hidden="true" />}
                  disabled={busy}
                  onClick={() => void addCue()}
                >
                  {t('补一句')}
                </Button>
              }
            />
            <form
              id="subtitleCueForm"
              hidden={!editing}
              className="grid gap-3 p-3"
              onSubmit={submitCue}
              onInput={() => setDirty(true)}
            >
              <div className="grid grid-cols-2 gap-3">
                <Field label={t('开始（秒）')}>
                  <input
                    id="subtitleStart"
                    inputMode="decimal"
                    required
                    disabled={busy}
                    value={draft.start}
                    onChange={event => {
                      setDraft(current => ({ ...current, start: event.target.value }));
                      setDirty(true);
                    }}
                  />
                </Field>
                <Field label={t('结束（秒）')}>
                  <input
                    id="subtitleEnd"
                    inputMode="decimal"
                    required
                    disabled={busy}
                    value={draft.end}
                    onChange={event => {
                      setDraft(current => ({ ...current, end: event.target.value }));
                      setDirty(true);
                    }}
                  />
                </Field>
              </div>
              <Field label={t('字幕正文')}>
                <textarea
                  id="subtitleText"
                  ref={textRef}
                  rows={3}
                  maxLength={1000}
                  required
                  disabled={busy}
                  value={draft.text}
                  onChange={event => {
                    setDraft(current => ({ ...current, text: event.target.value }));
                    setDirty(true);
                  }}
                />
              </Field>
              <div
                id="subtitleOriginal"
                hidden={!originalRaw}
                className="border-l-2 border-line px-2.5 py-2 text-xs text-fg-2"
              >
                <h3 className="mb-1 text-[11px] font-medium text-fg-3">{t('原始听写')}</h3>
                <p id="subtitleRawText" className="whitespace-pre-wrap break-words">
                  {originalRaw?.text ?? ''}
                </p>
              </div>
              <Field label={t('说话人')} htmlFor="subtitleSpeaker">
                <select
                  id="subtitleSpeaker"
                  disabled={busy}
                  value={draft.speaker ?? ''}
                  onChange={event => {
                    setDraft(current => ({ ...current, speaker: event.target.value ? Number(event.target.value) : null }));
                    setDirty(true);
                  }}
                >
                  <option value="">{t('（未指定）')}</option>
                  {(review?.speakers ?? []).map(speaker => (
                    <option key={speaker.id} value={speaker.id}>
                      {speakerLabel(speaker)}
                    </option>
                  ))}
                </select>
              </Field>
              <CheckLabel>
                <input
                  id="subtitleChecked"
                  type="checkbox"
                  checked={draft.checked}
                  disabled={busy}
                  onChange={event => {
                    setDraft(current => ({ ...current, checked: event.target.checked }));
                    setDirty(true);
                  }}
                />
                {t('已经听审')}
              </CheckLabel>
              <div className="flex flex-wrap items-center gap-2">
                <Button
                  id="removeSubtitleCue"
                  variant="quiet"
                  size="sm"
                  hidden={!editing?.existing}
                  title={t('只移除字幕段；仍保留听写原文')}
                  disabled={busy}
                  onClick={() => void removeCue()}
                >
                  {t('移除此段')}
                </Button>
                <div className="ml-auto flex flex-none items-center gap-2">
                  <Button
                    id="listenSubtitleCue"
                    variant="default"
                    icon={<Play className="size-3.5" aria-hidden="true" />}
                    disabled={busy}
                    onClick={() => void listen(parseSubtitleTime(draft.start), parseSubtitleTime(draft.end))}
                  >
                    {t('试听此段')}
                  </Button>
                  <Button id="saveSubtitleCue" type="submit" variant="primary" disabled={busy || !dirty}>
                    {t('保存本段')}
                  </Button>
                </div>
              </div>
            </form>
            <p id="subtitleEditorEmpty" hidden={!!editing} className="px-3 py-8 text-center text-xs text-fg-3">
              {t('从左侧选一段，也可以在播放位置补写。')}
            </p>
          </Panel>
        </div>

        <details className="surface">
          <summary className="cursor-pointer px-3 py-2 text-xs text-fg-2 select-none">{t('全部原始听写')}</summary>
          <pre
            id="subtitleRawList"
            className="max-h-[200px] overflow-auto border-t border-line bg-inset px-3 py-2 font-mono text-xs whitespace-pre-wrap break-words text-fg-2"
          >
            {review ? rawListText(review) : ''}
          </pre>
        </details>
      </section>
    </section>
  );
}
