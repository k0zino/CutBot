import { useEffect, useRef, useState } from 'react';
import { Film, Image as ImageIcon, Music, Search, Upload } from '@/components/icons';
import { Button, IconButton } from '@/components/ui/Button';
import { Notice } from '@/components/ui/feedback';
import { Collapse, EmptyState, Panel, PanelHeader, SearchField } from '@/components/ui/surfaces';
import { clockDuration } from '@/lib/format';
import { useApp, useLocked, type MediaItem } from '@/store/app';
import { useAssistant } from '@/store/assistant';
import { useBin } from '@/store/bin';
import { importMedia, MEDIA_TYPES } from './importMedia';
import { KIND_LABELS, thumbUrl } from './binItems';
import { FootageFinder } from './FootageFinder';
import { t } from '@/lib/i18n';

const KIND_ICONS = { video: Film, image: ImageIcon, audio: Music };

export function MediaBin({ items }: { items: MediaItem[] }) {
  const project = useApp(state => state.data?.project);
  const preview = useApp(state => state.preview);
  const highlight = useApp(state => state.highlightRole);
  const selection = useApp(state => state.binSelection);
  const locked = useLocked();
  const finderOpen = useAssistant(state => state.finderOpen);
  const query = useBin(state => state.query);
  const kind = useBin(state => state.kind);
  const setQuery = useBin(state => state.setQuery);
  const setKind = useBin(state => state.setKind);
  const files = useRef<HTMLInputElement>(null);
  const grid = useRef<HTMLDivElement>(null);
  const [dragging, setDragging] = useState(false);

  // A clip selected on the timeline brings its media into view here.
  useEffect(() => {
    if (!highlight) return;
    const tile = grid.current?.querySelector<HTMLElement>(`[data-role="${CSS.escape(highlight)}"]`);
    tile?.scrollIntoView({ block: 'nearest' });
  }, [highlight]);

  const visible = items.filter(
    item => (!kind || item.kind === kind) && item.name.toLowerCase().includes(query.trim().toLowerCase()),
  );
  // Media is grouped by kind and each group folds away, like an editor's bin.
  const groups = (['video', 'image', 'audio'] as const)
    .map(group => ({ group, items: visible.filter(item => item.kind === group) }))
    .filter(entry => entry.items.length);

  return (
    <Panel
      id="mediaBin"
      className={`bin border-r border-line ${dragging ? 'ring-2 ring-accent ring-inset' : ''}`}
      onDragOver={event => {
        if (!event.dataTransfer.types.includes('Files')) return;
        event.preventDefault();
        event.dataTransfer.dropEffect = locked ? 'none' : 'copy';
        setDragging(true);
      }}
      onDragLeave={event => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDragging(false);
      }}
      onDrop={event => {
        event.preventDefault();
        setDragging(false);
        void importMedia(Array.from(event.dataTransfer.files));
      }}
    >
      <PanelHeader className="gap-2">
        <div className="bin-tabs flex items-center gap-1" role="group" aria-label={t('素材')}>
          <button
            id="binTitle"
            type="button"
            aria-pressed={!finderOpen}
            aria-controls="binContents"
            onClick={() => useAssistant.getState().setFinderOpen(false)}
            className="tab h-[var(--control-lg)] px-2 text-[12.5px] font-medium text-fg-3 hover:text-fg aria-pressed:text-fg"
          >
            {t('素材库')} <span id="binCount" className="ml-1 font-mono text-[11px] text-fg-3">{visible.length}</span>
          </button>
          <button
            id="showFinder"
            type="button"
            aria-pressed={finderOpen}
            aria-controls="footageFinder"
            onClick={() => useAssistant.getState().setFinderOpen(true)}
            className="tab h-[var(--control-lg)] px-2 text-[12.5px] font-medium text-fg-3 hover:text-fg aria-pressed:text-fg"
          >
            {t('找素材')}
          </button>
        </div>
        <div className="ml-auto flex items-center gap-1">
          <IconButton
            id="importMedia"
            label={t('导入素材')}
            hint={t('导入视频、图片或音频（也可拖入）')}
            size="sm"
            data-lock
            disabled={locked || !project}
            onClick={() => files.current?.click()}
          >
            <Upload className="size-3.5" aria-hidden="true" />
          </IconButton>
          <input
            ref={files}
            id="binFiles"
            type="file"
            multiple
            hidden
            accept={MEDIA_TYPES}
            onChange={event => {
              const batch = Array.from(event.target.files ?? []);
              event.target.value = '';
              void importMedia(batch);
            }}
          />
        </div>
      </PanelHeader>

      <Notice slot="binStatus" className="mx-3 mt-2" />

      {finderOpen ? (
        <FootageFinder />
      ) : (
        <div id="binContents" className="flex min-h-0 flex-1 flex-col">
          <div hidden={!items.length} className="bin-tools grid grid-cols-[minmax(0,1fr)_96px] gap-2 border-b border-line p-3">
            <SearchField
              id="binSearch"
              value={query}
              onChange={setQuery}
              placeholder={t('搜索素材')}
              label={t('搜索素材')}
              icon={<Search className="size-3.5" aria-hidden="true" />}
            />
            <select id="binFilter" aria-label={t('筛选素材')} value={kind} onChange={event => setKind(event.target.value)} className="text-xs">
              <option value="">{t('全部')}</option>
              <option value="video">{t('视频')}</option>
              <option value="image">{t('图片')}</option>
              <option value="audio">{t('音频')}</option>
            </select>
          </div>

          {!items.length ? (
            <button
              id="binEmpty"
              type="button"
              data-lock
              disabled={locked}
              onClick={() => files.current?.click()}
              className="m-3 flex flex-1 flex-col items-center justify-center gap-1.5 rounded-lg border border-dashed border-line-strong text-fg-2 hover:border-accent hover:bg-hover"
            >
              <Upload className="size-6 text-accent" aria-hidden="true" />
              <strong className="text-[13px] font-medium text-fg">{t('拖入或点击导入')}</strong>
              <span className="text-xs text-fg-3">{t('视频、图片、音频 · 可多选')}</span>
            </button>
          ) : groups.length ? (
            <div id="binGrid" ref={grid} className="bin-grid flex min-h-0 flex-1 flex-col overflow-auto">
              {groups.map(({ group, items: groupItems }) => (
                <Collapse
                  key={group}
                  title={t(KIND_LABELS[group])}
                  meta={`${groupItems.length}`}
                  defaultOpen
                  storageKey={`bin.${group}`}
                >
                  <div className="grid gap-2.5 p-3 [grid-template-columns:repeat(auto-fill,minmax(min(104px,100%),1fr))]">
                    {groupItems.map(item => {
                      const Icon = KIND_ICONS[item.kind];
                      const active = preview?.role === item.role;
                      const marked = active || highlight === item.role;
                      return (
                        <div key={item.role} className="media-tile relative min-w-0" data-role={item.role} data-kind={item.kind}>
                          <button
                            type="button"
                            title={item.name}
                            onClick={() => useApp.getState().setPreview(item)}
                            className="block w-full min-w-0 text-left"
                          >
                            <span className={`thumbnail border ${marked ? 'border-accent' : 'border-line'}`}>
                              <Icon className="size-5" aria-hidden="true" />
                              <img
                                src={project ? thumbUrl(project, item.role) : ''}
                                alt=""
                                loading="lazy"
                                onError={event => event.currentTarget.remove()}
                              />
                              {clockDuration(item.duration_ticks) && (
                                <span className="tile-caption">{clockDuration(item.duration_ticks)}</span>
                              )}
                            </span>
                            <span className="asset-name mt-1 flex items-center gap-1 text-[11px]">
                              <Icon className="size-3 flex-none text-fg-3" aria-hidden="true" />
                              <span className={`clip-name truncate ${marked ? 'text-fg' : 'text-fg-2'}`}>{item.name}</span>
                            </span>
                          </button>
                          {item.eligible && (
                            <input
                              type="checkbox"
                              className="clip-check absolute top-1.5 left-1.5"
                              checked={selection.includes(item.role)}
                              title={t('选入 AI 粗剪')}
                              aria-label={`${t('选入粗剪 ')}${item.name}`}
                              onChange={() => useApp.getState().toggleBinRole(item.role)}
                            />
                          )}
                        </div>
                      );
                    })}
                  </div>
                </Collapse>
              ))}
            </div>
          ) : (
            <EmptyState title={t('没有匹配的素材')} className="text-xs" />
          )}

          <footer
            id="binSelection"
            hidden={!selection.length}
            className="flex flex-none items-center justify-between border-t border-line px-3 py-1.5 text-xs text-fg-2"
          >
            <span>{t('已选 N 段用于粗剪').replace('N', String(selection.length))}</span>
            <Button id="clearSelection" variant="quiet" size="sm" data-lock disabled={locked} onClick={() => useApp.getState().setBinSelection([])}>
              {t('取消选择')}
            </Button>
          </footer>
        </div>
      )}
    </Panel>
  );
}
