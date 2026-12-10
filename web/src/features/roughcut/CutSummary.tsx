import type { CropKey, RoughCutClip, RoughCutRun, RoughCutSource } from '@/lib/types';
import { encodingLabel, gcd, rateLabel, secondsAt, sizeLabel } from '@/lib/format';
import { t } from '@/lib/i18n';

export interface DetailRequest {
  source: number;
  start: number;
  count: number;
  nonce: number;
}

/** Interpolated crop window at a frame inside a clip. */
export function cropAt(
  first: { x: number; y: number },
  keys: CropKey[] | undefined,
  frame: number,
): { x: number; y: number } {
  let a = { ...first, frame: 0 };
  for (const b of keys ?? []) {
    if (frame < b.frame) {
      const t = (frame - a.frame) / (b.frame - a.frame);
      return { x: a.x + (b.x - a.x) * t, y: a.y + (b.y - a.y) * t };
    }
    a = b as { x: number; y: number; frame: number };
  }
  return a;
}

function clipCautions(clip: RoughCutClip, source: RoughCutSource, out: { width: number; height: number; framing: string }) {
  const layout = clip.layout ?? { framing: out.framing, x: 50, y: 50 };
  const fill = layout.framing === 'fill';
  const sx = out.width / (source.width ?? out.width);
  const sy = out.height / (source.height ?? out.height);
  const loss = Math.round(100 * (1 - Math.min(sx, sy) / Math.max(sx, sy)));
  const zoom = fill ? Math.max(sx, sy) : Math.min(sx, sy);
  const cautions: string[] = [];
  if (clip.pan?.length) cautions.push(`${t('移动裁窗 · ')}${clip.pan.length + 1}${t(' 个关键帧')}`);
  if (clip.layout) cautions.push(`${fill ? t('铺满') : t('保留完整画面')}${t(' · 水平 ')}${layout.x}${t('% / 垂直 ')}${layout.y}%`);
  if (loss) cautions.push(`${fill ? t('预计裁掉原画面 ') : t('预计画布留黑 ')}${loss}%`);
  if (zoom > 1.05) cautions.push(`${t('放大 ')}${zoom.toFixed(1)}${t(' 倍')}`);
  if (!source.shots?.length) cautions.push(t('动态扫描未完成'));
  return cautions;
}

const POSITIONS: Record<string, string> = { top: '上方', center: '中间', bottom: '下方' };

/** Read-only projection of the plan: output shape, clip list and audio/title tracks. */
export function CutSummary({ run, onInspect }: { run: RoughCutRun; onInspect: (request: Omit<DetailRequest, 'nonce'>) => void }) {
  const at = (frame: number) => secondsAt(frame, run.frame_rate);
  const reused = run.sources.filter(source => source.analysis_reused).length;
  const clock = rateLabel(run.frame_rate);
  const encode = encodingLabel(run.encoding);
  const reuse = reused ? `${t('复用了 ')}${reused}${t(' 条视频的镜头索引')}` : '';
  const out = run.output;

  if (!out) {
    return (
      <>
        <div id="cutOutput" className="cut-summary rounded-lg bg-accent-soft px-3 py-2 text-[13px]">
          {[clock, encode, reuse].filter(Boolean).join(' · ')}
        </div>
        <ol id="roughCutClips" className="grid gap-1 pl-5 text-[13px]">
          {!run.review &&
            run.sources.map(source => (
              <li key={source.name}>{[source.name, source.width ? sizeLabel(source) : t('音频'), at(source.frames)].join(' · ')}</li>
            ))}
        </ol>
        <div id="cutTracks" className="grid gap-2" />
      </>
    );
  }

  const ratio = gcd(out.width, out.height);
  const fill = out.framing === 'fill';
  const changedLabels: Record<string, string> = {
    output: t('画幅或构图说明'),
    clips: t('选镜'),
    voice: t('原声与旁白'),
    music: t('配乐'),
    titles: t('文字'),
    delivery: t('交付条件'),
  };
  const changed = run.review
    ? Object.keys(changedLabels).filter(
        key => JSON.stringify((run as unknown as Record<string, unknown>)[key]) !== JSON.stringify((run.review!.original as unknown as Record<string, unknown>)[key]),
      )
    : [];

  let start = 0;
  const sound = (cue: { start_frame: number; source: number; in_frame: number; out_frame: number; gain_db: number }) =>
    [
      `${at(cue.start_frame)}${t(' 起')}`,
      run.sources[cue.source - 1]?.name ?? `${t('素材 ')}${cue.source}`,
      `${t('取第 ')}${cue.in_frame}–${cue.out_frame - 1}${t(' 帧')}`,
      `${cue.gain_db} dB`,
    ].join(' · ');

  const groups: { title: string; lines: string[] }[] = [
    {
      title:
        run.voice == null ? t('A1 · 随画面保留原声') : run.voice.length ? t('A1 · 以下声音替换全部原声') : t('A1 · 原声静音'),
      lines: (run.voice ?? []).map(sound),
    },
    { title: run.music.length ? t('A2 · 配乐') : t('无配乐'), lines: run.music.map(sound) },
    {
      title: run.titles.length ? t('V2 · 画面文字') : t('无画面文字'),
      lines: run.titles.map(
        title => `${at(title.start_frame)}${t(' 至 ')}${at(title.end_frame)} · ${t(POSITIONS[title.position] ?? title.position)} · ${title.text}`,
      ),
    },
  ];

  return (
    <>
      <div id="cutOutput" className="cut-summary grid gap-1 rounded-lg bg-accent-soft px-3 py-2 text-[13px] break-words">
        {changed.length > 0 && (
          <p>这次改动了{changed.map(key => changedLabels[key]).join('、')}，确认后另存新工程。</p>
        )}
        <strong className="font-semibold">
          {[
            sizeLabel(out),
            `${out.width / ratio}:${out.height / ratio}`,
            clock,
            encode,
            fill ? t('默认居中裁切铺满') : t('默认保留完整画面'),
          ].join(' · ')}
        </strong>
        <p className="text-xs text-fg-2">{out.reason}</p>
        {reuse && <p className="text-xs text-fg-2">{reuse}</p>}
        {run.target && <p className="text-xs text-fg-2">已符合锁定的{run.target.kind === 'size' ? t('尺寸') : t('比例')}</p>}
      </div>

      <ol id="roughCutClips" className="grid gap-2 pl-5 text-[13px]">
        {run.clips.map((clip, index) => {
          const source = run.sources[clip.source - 1];
          const within = (frame: number) => frame >= clip.in_frame && frame < clip.out_frame;
          const frame = source?.motion_frames?.find(within) ?? source?.sample_frames.find(within) ?? clip.in_frame;
          const layout = clip.layout ?? { framing: out.framing, x: 50, y: 50 };
          const clipFill = layout.framing === 'fill';
          const scale = Math.min(92 / out.width, 82 / out.height);
          const position = cropAt(layout, clip.pan, frame - clip.in_frame);
          const cautions = source ? clipCautions(clip, source, out) : [];
          const rowStart = start;
          start += clip.out_frame - clip.in_frame;
          return (
            <li key={`${clip.source}-${clip.in_frame}-${index}`}>
              <div className="rough-cut-clip flex items-start gap-3">
                {source && (
                  <img
                    src={`/api/rough-cuts/${run.run_id}/frames/${clip.source}/${frame}`}
                    alt={`${source.name}${t(' 第 ')}${frame}${t(' 帧')}`}
                    style={{
                      width: Math.round(scale * out.width),
                      height: Math.round(scale * out.height),
                      objectFit: clipFill ? 'cover' : 'contain',
                      objectPosition: `${position.x}% ${position.y}%`,
                    }}
                    className="flex-none rounded bg-black"
                  />
                )}
                <div className="min-w-0 break-words">
                  <strong className="font-medium">
                    {at(rowStart)} · {source?.name ?? `${t('素材 ')}${clip.source}`}
                  </strong>
                  {source && (
                    <p className="text-xs text-fg-3">
                      {sizeLabel(source)} · 取第 {clip.in_frame}–{clip.out_frame - 1} 帧 · {at(clip.out_frame - clip.in_frame)}
                    </p>
                  )}
                  {cautions.length > 0 && <p className="text-xs text-warn">{cautions.join(' · ')}</p>}
                  <button
                    type="button"
                    className="btn mt-1.5 inline-flex h-[var(--control-md)] items-center rounded-md border border-line bg-raised px-2 text-xs font-medium hover:border-line-strong hover:bg-active"
                    onClick={() =>
                      onInspect({
                        source: clip.source,
                        start: Math.min(frame, Math.max(clip.in_frame, clip.out_frame - 3)),
                        count: Math.min(3, clip.out_frame - clip.in_frame),
                      })
                    }
                  >
                    {t('复看原图')}
                  </button>
                </div>
              </div>
            </li>
          );
        })}
      </ol>

      <div id="cutTracks" className="grid gap-2">
        {groups.map(group => (
          <div key={group.title} className="cut-track border-l-2 border-l-accent pl-3 break-words">
            <strong className="text-[13px] font-medium">{group.title}</strong>
            {group.lines.map((line, index) => (
              <p key={index} className="mt-1 text-xs text-fg-2">
                {line}
              </p>
            ))}
          </div>
        ))}
      </div>
    </>
  );
}
