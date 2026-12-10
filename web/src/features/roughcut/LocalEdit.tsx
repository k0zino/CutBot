import { useState } from 'react';
import { Button } from '@/components/ui/Button';
import { Field } from '@/components/ui/surfaces';
import { post } from '@/lib/api';
import { secondsAt } from '@/lib/format';
import { t } from '@/lib/i18n';
import type { CutReview, RoughCutRun } from '@/lib/types';
import { showWriteError, useApp } from '@/store/app';
import { useRoughCut } from '@/store/roughcut';

type Track = 'clips' | 'music' | 'titles';

export function LocalEdit({ run, original, disabled }: { run: RoughCutRun; original: CutReview['original']; disabled: boolean }) {
  const base = run.output ? run : original;
  const [track, setTrack] = useState<Track>('clips');
  const [index, setIndex] = useState(0);
  const segments = base[track];
  const clip = base.clips[index];
  const range = original.clips[index];
  let nextShot = 0;
  const labels = segments.map(segment => {
    if (!('source' in segment)) return `${secondsAt(segment.start_frame, run.frame_rate)} · ${segment.text}`;
    const start = 'start_frame' in segment ? segment.start_frame : nextShot;
    nextShot += segment.out_frame - segment.in_frame;
    return `${secondsAt(start, run.frame_rate)} · ${run.sources[segment.source - 1]?.name ?? ''}`;
  });

  async function save(change: Record<string, unknown>) {
    const app = useApp.getState();
    await app.work(async () => {
      app.notice('roughCutStatus', t('正在生成并验收修改预览…'));
      try {
        const next = await post<RoughCutRun>(`/api/rough-cuts/${run.run_id}/local-edit`, {
          expected_revision: run.expected_revision,
          key: run.planner?.key,
          change,
        });
        useRoughCut.getState().setRun(next);
        app.notice('roughCutStatus');
      } catch (reason) {
        await showWriteError('roughCutStatus', reason, app.data?.project);
      }
    }, 'roughCutDialog');
  }

  function submit(event: React.FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const fields = new FormData(event.currentTarget);
    const number = (name: string) => Number(fields.get(name));
    if (track === 'clips') {
      void save({ kind: 'clip', index, in_frame: number('in'), out_frame: number('out') });
    } else if (track === 'music') {
      void save({ kind: 'music', index, gain_db: number('gain') });
    } else {
      void save({ kind: 'title', index, text: fields.get('text') });
    }
  }

  return (
    <details id="localCutEdit" className="rounded-md border border-line bg-raised p-3" open>
      <summary className="cursor-pointer text-sm font-semibold">{t('局部修改')}</summary>
      <p className="my-2 text-xs text-fg-2">{t('生成可播放的预览，确认后提交到当前工程。已锁定的交付条件仍然有效。')}</p>
      <form onSubmit={submit}>
        <fieldset disabled={disabled} className="grid gap-2">
          <div className="grid grid-cols-2 gap-2">
            <Field label={t('修改内容')} htmlFor="localCutTrack">
              <select id="localCutTrack" value={track} onChange={event => {
                setTrack(event.target.value as Track);
                setIndex(0);
              }}>
                <option value="clips">{t('缩短镜头')}</option>
                <option value="music" disabled={!base.music.length}>{t('配乐音量')}</option>
                <option value="titles" disabled={!base.titles.length}>{t('片中文字')}</option>
              </select>
            </Field>
            <Field label={t('片段')} htmlFor="localCutSegment">
              <select id="localCutSegment" value={index} onChange={event => setIndex(Number(event.target.value))}>
                {labels.map((label, i) => (
                  <option key={i} value={i}>{i + 1} · {label}</option>
                ))}
              </select>
            </Field>
          </div>
          <div className="grid gap-2 sm:grid-cols-2" key={`${track}/${index}/${run.planner?.key ?? ''}`}>
            {track === 'clips' && (
              <>
                <label>{t('素材入点（含）')}<input name="in" type="number" min={range.in_frame} max={range.out_frame - 1} defaultValue={clip.in_frame} required /></label>
                <label>{t('素材出点（不含）')}<input name="out" type="number" min={range.in_frame + 1} max={range.out_frame} defaultValue={clip.out_frame} required /></label>
                <p className="text-xs text-fg-2 sm:col-span-2">
                  {t('后续镜头会合拢，独立配乐、旁白和文字保留原时间。')}
                </p>
              </>
            )}
            {track === 'music' && <label>{t('音量（dB）')}<input name="gain" type="number" min="-60" max="6" defaultValue={base.music[index].gain_db} required /></label>}
            {track === 'titles' && <label>{t('文字')}<input name="text" maxLength={40} defaultValue={base.titles[index].text} required /></label>}
          </div>
          <div className="flex flex-wrap justify-end gap-2">
            {run.status === 'pending_confirmation' && run.planner?.kind === 'manual' && (
              <Button type="button" variant="quiet" size="sm" onClick={() => void save({ kind: 'reset' })}>{t('撤销本次调整')}</Button>
            )}
            <Button type="submit" variant="primary" size="sm">{t('生成修改预览')}</Button>
          </div>
        </fieldset>
      </form>
    </details>
  );
}
