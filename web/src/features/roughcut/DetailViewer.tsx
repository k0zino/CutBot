import { useEffect, useMemo, useRef, useState } from 'react';
import { Button } from '@/components/ui/Button';
import { Field } from '@/components/ui/surfaces';
import { errorMessage, post } from '@/lib/api';
import { secondsAt, sizeLabel } from '@/lib/format';
import type { RoughCutRun } from '@/lib/types';
import type { DetailRequest } from './CutSummary';
import { t } from '@/lib/i18n';

interface SourceOption {
  value: number;
  label: string;
  frames: number;
}

interface ZoomPart {
  type: string;
  text?: string;
  data?: string;
}

/** Consecutive frames or a pixel region of one source, decoded on this machine. */
export function DetailViewer({ run, request }: { run: RoughCutRun | null; request: DetailRequest | null }) {
  const details = useRef<HTMLDetailsElement>(null);
  const version = useRef(0);
  const [source, setSource] = useState('0');
  const [start, setStart] = useState(0);
  const [count, setCount] = useState(3);
  const [edge, setEdge] = useState('1280');
  const [rect, setRect] = useState('');
  const [info, setInfo] = useState('');
  const [busy, setBusy] = useState(false);
  const [pictures, setPictures] = useState<Map<number, string>>(new Map());
  const [frames, setFrames] = useState<number[]>([]);
  const [index, setIndex] = useState(0);
  const [region, setRegion] = useState<number[] | null>(null);

  const options = useMemo<SourceOption[]>(() => {
    if (!run) return [];
    const list: SourceOption[] = [];
    if (run.review) {
      const out = run.review.original.output;
      list.push({ value: 0, label: `${t('0 · 原版成片 · ')}${sizeLabel(out)}`, frames: run.review.frames });
    }
    run.sources.forEach((item, position) => {
      if (item.width) list.push({ value: position + 1, label: `${position + 1} · ${item.name} · ${sizeLabel(item)}`, frames: item.frames });
    });
    return list;
  }, [run]);

  const max = (options.find(option => String(option.value) === source)?.frames ?? 1) - 1;

  function reset() {
    version.current += 1;
    setPictures(new Map());
    setFrames([]);
    setIndex(0);
    setRegion(null);
    setInfo('');
    setBusy(false);
  }

  // A new run invalidates everything and closes the panel.
  useEffect(() => {
    reset();
    if (details.current) details.current.open = false;
    const first = options[0];
    if (!first) return;
    setSource(String(first.value));
    setRect('');
    setStart(0);
    setCount(Math.min(3, first.frames));
    setInfo(`${t('可选 0–')}${first.frames - 1}${t(' 帧')}`);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [run?.run_id, options.length]);

  async function fetchFrames(params: { source: number; start: number; count: number; edge: number; rect: string }) {
    if (!run) return;
    const mine = ++version.current;
    setPictures(new Map());
    setFrames([]);
    setIndex(0);
    setRegion(null);
    setBusy(true);
    try {
      const { start: first, count: total } = params;
      const limit = (options.find(option => option.value === params.source)?.frames ?? 1) - 1;
      if (!Number.isInteger(first) || !Number.isInteger(total) || first < 0 || total < 1 || total > 12 || first + total - 1 > limit) {
        throw new Error(`${t('请选择 0–')}${limit}${t(' 范围内的 1 至 12 帧。')}`);
      }
      const detail: { edge: number; rect?: number[] } = { edge: params.edge };
      const text = params.rect.trim();
      if (text) {
        const parts = text.split(/[,，]/).map(part => part.trim());
        if (parts.length !== 4 || parts.some(part => !/^\d{1,6}$/.test(part))) {
          throw new Error(t('请输入原图上的左、上、宽、高，用逗号分隔。'));
        }
        detail.rect = parts.map(Number);
      }
      setInfo(t('正在从本机读取…'));
      const list = Array.from({ length: total }, (_, offset) => first + offset);
      const content = await post<ZoomPart[]>(`/api/rough-cuts/${run.run_id}/zoom`, {
        source: params.source,
        frames: list,
        detail,
      });
      if (mine !== version.current) return;
      const map = new Map<number, string>();
      let keys = [first];
      for (const part of content) {
        if (part.type === 'text' && part.text) keys = JSON.parse(part.text.slice(part.text.indexOf(':') + 1));
        else if (part.data) for (const key of keys) map.set(key, `data:image/jpeg;base64,${part.data}`);
      }
      setPictures(map);
      setFrames(list);
      setIndex(0);
      setRegion(detail.rect ?? null);
    } catch (error) {
      if (mine === version.current) setInfo(errorMessage(error));
    } finally {
      if (mine === version.current) setBusy(false);
    }
  }

  // "复看原图" on a clip: open the panel on that source and read the frames.
  useEffect(() => {
    if (!request || !run) return;
    const option = options.find(item => item.value === request.source);
    if (!option) return;
    const limit = option.frames - 1;
    const first = Math.min(request.start, limit);
    const total = Math.min(request.count, limit - first + 1);
    setSource(String(request.source));
    setRect('');
    setStart(first);
    setCount(total);
    if (details.current) {
      details.current.open = true;
      details.current.scrollIntoView({ block: 'start' });
    }
    void fetchFrames({ source: request.source, start: first, count: total, edge: Number(edge), rect: '' });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [request?.nonce]);

  const frame = frames[index];
  const frameText =
    frames.length && pictures.size && run
      ? `${t('第 ')}${frame}${t(' 帧 · ')}${secondsAt(frame, run.frame_rate)}${region ? `${t(' · 局部 ')}${region.join(', ')}` : t(' · 全图')}`
      : info;

  return (
    <details id="detailViewer" ref={details} className="skill-picker rounded-lg border border-line bg-inset px-3 py-2">
      <summary className="cursor-pointer text-xs text-fg-2">{t('连续帧与局部复看')}</summary>
      <div className="cut-options mt-3 grid gap-3 [grid-template-columns:repeat(auto-fit,minmax(min(100%,200px),1fr))]">
        <Field label={t('画面来源')} htmlFor="detailSource">
          <select
            id="detailSource"
            value={source}
            onChange={event => {
              const next = event.target.value;
              const option = options.find(item => String(item.value) === next);
              reset();
              setSource(next);
              setRect('');
              setStart(0);
              const framesCount = option?.frames ?? 1;
              setCount(Math.min(3, framesCount));
              setInfo(`${t('可选 0–')}${framesCount - 1}${t(' 帧')}`);
            }}
          >
            {options.map(option => (
              <option key={option.value} value={option.value}>
                {option.label}
              </option>
            ))}
          </select>
        </Field>
        <Field label={t('起始帧')} htmlFor="detailStart">
          <input id="detailStart" type="number" min={0} max={max} value={start} onChange={event => setStart(Number(event.target.value))} />
        </Field>
        <Field label={t('连续帧数')} htmlFor="detailCount">
          <input id="detailCount" type="number" min={1} max={12} value={count} onChange={event => setCount(Number(event.target.value))} />
        </Field>
        <Field label={t('最长边（像素）')} htmlFor="detailEdge">
          <select id="detailEdge" value={edge} onChange={event => setEdge(event.target.value)}>
            <option value="768">768</option>
            <option value="1280">1280</option>
            <option value="1920">1920</option>
          </select>
        </Field>
      </div>
      <Field label={t('局部范围（原图像素）')} htmlFor="detailRect" className="mt-3">
        <input
          id="detailRect"
          value={rect}
          placeholder={t('左, 上, 宽, 高 · 留空看全图')}
          onChange={event => setRect(event.target.value)}
        />
      </Field>
      <p className="mt-2 text-[11px] text-fg-3">{t('按时间线帧率取图。一次最多 1200 万像素，在本机复看不调用模型。')}</p>
      <Button
        id="detailFetch"
        variant="default"
        size="sm"
        className="mt-2"
        disabled={busy || !run}
        onClick={() => void fetchFrames({ source: Number(source), start, count, edge: Number(edge), rect })}
      >
        {t('读取画面')}
      </Button>
      <p id="detailInfo" className="mt-2 text-xs text-fg-2" role="status">
        {frameText}
      </p>
      <input
        id="detailSlider"
        type="range"
        min={0}
        max={Math.max(0, frames.length - 1)}
        value={index}
        aria-label={t('逐帧查看')}
        hidden={frames.length <= 1}
        className="mt-2 w-full"
        onChange={event => setIndex(Number(event.target.value))}
      />
      <img
        id="detailImage"
        src={pictures.get(frame) ?? undefined}
        alt={frameText}
        hidden={!pictures.get(frame)}
        className="mt-2 max-h-[55vh] w-full bg-stage object-contain"
      />
    </details>
  );
}
