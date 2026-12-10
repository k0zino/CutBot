import { useEffect, useState } from 'react';
import { Button } from '@/components/ui/Button';
import { Field } from '@/components/ui/surfaces';
import { post, projectUrl } from '@/lib/api';
import type { EffectCraftView } from '@/lib/types';
import { reloadAfterWrite, showWriteError, useApp, useLocked } from '@/store/app';
import { useDesk } from '@/store/desk';
import { confirmAction } from '@/store/ui';
import { exportRevisionOf } from './exportRevision';
import { t } from '@/lib/i18n';

/** Stable empty list: a fresh [] in a selector would re-render forever. */
const NO_ITEMS: never[] = [];

export function CompositionDesk() {
  const project = useApp(state => state.data?.project);
  const operations = useApp(state => state.data?.operations ?? NO_ITEMS);
  const view = useDesk(state => state.view) as EffectCraftView | null;
  const editing = useDesk(state => state.titleEditing);
  const locked = useLocked();
  const [title, setTitle] = useState('');
  const [error, setError] = useState('');

  const comp = view?.info.activeComp ?? null;
  const editable = typeof view?.editable_title === 'string';
  const exportRevision = exportRevisionOf(project ?? null, operations);

  useEffect(() => {
    if (editing && typeof view?.editable_title === 'string') setTitle(view.editable_title);
  }, [editing, view?.editable_title]);

  async function apply(event: React.FormEvent) {
    event.preventDefault();
    const before = view?.editable_title;
    if (!project || typeof before !== 'string') return;
    const text = title.trim();
    if (!text || text === before || new TextEncoder().encode(text).length > 160) {
      setError(t('请输入不同的片头文字（最多 160 字节）。'));
      return;
    }
    const confirmed = await confirmAction(
      t('应用片头文字'),
      t('请先保存并关闭 FilmCraft 和 EffectCraft 中的此工程。确认后会写入原生文字、重渲片头并验收成片。'),
      t('应用并重渲'),
    );
    if (!confirmed) return;
    const app = useApp.getState();
    await app.work(async () => {
      app.notice('nativeStatus', t('正在修改 .ecproj、重渲并检查成片…'));
      try {
        const updated = await post<{ revision: number }>(projectUrl(project, 'effectcraft/title'), {
          expected_revision: project.revision,
          expected_title: before,
          title: text,
        });
        useDesk.getState().setTitleEditing(false);
        await reloadAfterWrite(project.id, 'studioStatus', `${t('片头已写入 .ecproj · R')}${updated.revision}`);
      } catch (writeError) {
        await showWriteError('studioStatus', writeError, project);
      } finally {
        if (useDesk.getState().view) app.notice('nativeStatus');
      }
    });
  }

  return (
    <>
      <p id="effectMeta" className="desk-meta">
        {comp ? `${comp.name} · ${comp.width} × ${comp.height} · ${comp.duration}${t(' 秒')}` : t('没有活动合成')}
      </p>
      <div className="composition grid min-h-0 flex-1 grid-cols-[minmax(0,340px)_minmax(0,1fr)] content-start gap-4 overflow-auto border-t border-line p-3">
        <figure className="min-w-0">
          <div className="alpha-monitor aspect-video overflow-hidden rounded-md border border-line bg-[repeating-conic-gradient(var(--color-raised)_0%_25%,var(--color-inset)_0%_50%)_50%/18px_18px]">
            {project?.artifacts.some(artifact => artifact.role === 'title_preview') && (
              <img
                id="effectPreview"
                src={projectUrl(project, `artifact/title_preview?v=${exportRevision}`)}
                alt={t('EffectCraft 透明动效预览')}
                className="block size-full object-contain"
              />
            )}
          </div>
          <figcaption className="mt-1 text-[11px] text-fg-3">{t('CutBot Title · 最近一次渲染的片头帧')}</figcaption>
        </figure>

        <div className="layer-panel grid content-start justify-items-start gap-2">
          <h3 className="text-[13px] font-semibold">{t('图层')}</h3>
          <div id="layerList" className="layer-list w-full border-t border-line">
            {(comp?.layers ?? []).map(layer => (
              <div
                key={`${layer.id}-${layer.index}`}
                className="grid grid-cols-[24px_minmax(0,1fr)_auto] items-center gap-2 border-b border-line px-1.5 py-1.5 text-xs"
                title={`${t('图层 ')}${layer.index} · ${layer.type} · ID ${layer.id}`}
              >
                <code className="text-fg-3">{layer.index == null ? '—' : String(layer.index).padStart(2, '0')}</code>
                <strong className="font-medium break-words">{layer.name}</strong>
                <small className="text-fg-3">{layer.type === 'Text' ? t('文字') : layer.type}</small>
              </div>
            ))}
            {!comp?.layers.length && <p className="px-1.5 py-3 text-xs text-fg-3">{t('活动合成没有图层。')}</p>}
          </div>

          {editing ? (
            <form id="editTitleForm" className="title-form grid w-full max-w-[620px] gap-2" onSubmit={apply}>
              <Field label={t('片头文字')} htmlFor="editTitleText">
                <input
                  id="editTitleText"
                  value={title}
                  maxLength={160}
                  required
                  autoFocus
                  onChange={event => {
                    setTitle(event.target.value);
                    setError('');
                  }}
                />
                {error && <span className="text-[11px] text-danger">{error}</span>}
              </Field>
              <div className="form-actions flex justify-end gap-2">
                <Button
                  id="cancelTitle"
                  variant="quiet"
                  size="sm"
                  data-lock
                  disabled={locked}
                  onClick={() => {
                    setError('');
                    useDesk.getState().setTitleEditing(false);
                  }}
                >
                  {t('取消')}
                </Button>
                <Button id="applyTitle" type="submit" variant="primary" size="sm" data-lock disabled={locked}>
                  {t('应用并重渲')}
                </Button>
              </div>
            </form>
          ) : (
            <Button
              id="showTitle"
              variant="default"
              size="sm"
              data-lock
              hidden={!editable}
              disabled={locked}
              onClick={() => useDesk.getState().setTitleEditing(true)}
            >
              {t('修改片头文字')}
            </Button>
          )}
          <p id="titleHint" hidden={editable} className="text-[11px] text-fg-3">
            {t('此合成没有可直接编辑的静态 Title 图层。其他修改请用 EffectCraft 打开。')}
          </p>
        </div>
      </div>
    </>
  );
}
