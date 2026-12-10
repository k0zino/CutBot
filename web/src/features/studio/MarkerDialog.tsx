import { useEffect, useState } from 'react';
import { Button } from '@/components/ui/Button';
import { Notice } from '@/components/ui/feedback';
import { Modal } from '@/components/ui/Modal';
import { Field } from '@/components/ui/surfaces';
import { post, projectUrl } from '@/lib/api';
import { decimalSeconds, markerTicks } from '@/lib/format';
import { reloadAfterWrite, showWriteError, useApp, useLocked } from '@/store/app';
import { getPlayer } from './player';
import { t } from '@/lib/i18n';

export function MarkerDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
  const project = useApp(state => state.data?.project);
  const busy = useApp(state => state.busy);
  const locked = useLocked();
  const [name, setName] = useState('');
  const [seconds, setSeconds] = useState('');
  const [comment, setComment] = useState('');
  const [error, setError] = useState('');

  function usePlayhead() {
    if (!project) return;
    const end = BigInt(project.duration_ticks);
    const position = markerTicks(Math.max(0, getPlayer()?.currentTime ?? 0).toFixed(6));
    if (position === null) return;
    setSeconds(decimalSeconds(position < end ? position : end, 9));
    setError('');
  }

  useEffect(() => {
    if (!open) return;
    useApp.getState().notice('markerStatus');
    setName('');
    setComment('');
    setError('');
    usePlayhead();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    if (!project) return;
    const trimmed = name.trim();
    const ticks = markerTicks(seconds);
    if (!trimmed) {
      setError(t('请输入标记名称。'));
      return;
    }
    if (ticks === null || ticks > BigInt(project.duration_ticks) || ticks > BigInt(Number.MAX_SAFE_INTEGER)) {
      setError(`${t('请输入 0 到 ')}${decimalSeconds(BigInt(project.duration_ticks), 9)}${t(' 之间的秒数（最多 9 位小数）。')}`);
      return;
    }
    const app = useApp.getState();
    await app.work(async () => {
      app.notice('markerStatus', t('正在写入原生时间线…'));
      try {
        const result = await post<{ revision: number }>(projectUrl(project, 'marker'), {
          expected_revision: project.revision,
          name: trimmed,
          comment: comment.trim(),
          ticks: Number(ticks),
        });
        setName('');
        setComment('');
        onOpenChange(false);
        await reloadAfterWrite(project.id, 'studioStatus', `${t('标记已写入 .fcproj · R')}${result.revision}`);
      } catch (writeError) {
        await showWriteError('markerStatus', writeError, project);
      }
    }, 'markerDialog');
  }

  return (
    <Modal
      id="markerDialog"
      open={open}
      onOpenChange={onOpenChange}
      locked={busy}
      size="sm"
      title={t('添加标记')}
      footer={
        <>
          <Button id="usePlayhead" variant="quiet" size="sm" data-lock disabled={locked} onClick={usePlayhead}>
            {t('用播放位置')}
          </Button>
          <Button id="addMarker" type="submit" form="markerForm" variant="primary" data-lock disabled={locked}>
            {t('写入工程')}
          </Button>
        </>
      }
    >
      <form id="markerForm" className="grid gap-3" onSubmit={submit}>
        <div className="grid grid-cols-[minmax(0,1fr)_minmax(90px,0.55fr)] gap-3">
          <Field label={t('名称')} htmlFor="markerName">
            <input
              id="markerName"
              value={name}
              maxLength={60}
              required
              autoFocus
              data-lock
              onChange={event => {
                setName(event.target.value);
                setError('');
              }}
            />
          </Field>
          <Field label={t('时间（秒）')} htmlFor="markerSeconds">
            <input
              id="markerSeconds"
              value={seconds}
              inputMode="decimal"
              maxLength={24}
              required
              data-lock
              onChange={event => {
                setSeconds(event.target.value);
                setError('');
              }}
            />
          </Field>
        </div>
        <Field label={t('说明')} htmlFor="markerComment">
          <input
            id="markerComment"
            value={comment}
            maxLength={600}
            placeholder={t('选填')}
            data-lock
            onChange={event => setComment(event.target.value)}
          />
        </Field>
        {error && <p className="text-xs text-danger">{error}</p>}
        <p className="text-[11px] text-fg-3">{t('写入前请保存并关闭 FilmCraft 中的此工程。')}</p>
        <Notice slot="markerStatus" />
      </form>
    </Modal>
  );
}
