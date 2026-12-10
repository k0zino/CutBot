import { setViewPreference, viewPreference } from '@/lib/viewPreferences';
import { useMemo, useRef, useState } from 'react';
import {
  AudioLines, Dots, FileVideo, FolderOpen, Grid2x2, List, Note, Pencil, Play, Plus, Scissors, Search, Trash2, Upload,
} from '@/components/icons';
import { EngineNotice } from '@/components/EngineNotice';
import { PageHeader } from '@/components/PageHeader';
import { Button } from '@/components/ui/Button';
import { Menu } from '@/components/ui/Menu';
import { Notice } from '@/components/ui/feedback';
import { EmptyState, SearchField, Segmented } from '@/components/ui/surfaces';
import { projectUrl } from '@/lib/api';
import { clockDuration, dateFormat } from '@/lib/format';
import { t } from '@/lib/i18n';
import type { ProjectSummary } from '@/lib/types';
import { useApp, useLocked } from '@/store/app';
import { useLive } from '@/store/live';
import { MEDIA_TYPES } from '@/features/studio/importMedia';
import { EmptyTimeline } from './Artwork';
import { byLastEdit, openProject, projectDialogs, removeProject, STARTS } from './actions';

type Filter = 'all' | 'ready' | 'draft';
type Layout = 'grid' | 'list';

const STATE_LABELS: Record<string, string> = { ready: '有成片', draft: '草稿', failed: '未完成' };
const FILTERS = [['all', '全部工程'], ['draft', '草稿'], ['ready', '有成片']] as const;

function readLayout(): Layout {
  return viewPreference('cutbot.projects.layout') === 'list' ? 'list' : 'grid';
}

function ProjectTile({ item }: { item: ProjectSummary }) {
  const locked = useLocked();
  const live = useLive(state => state.session?.status.project_id === item.id);
  const type = item.thumbnail === 'preview_image' ? 'artifact' : 'thumbnail';
  const src = item.thumbnail ? projectUrl(item, `${type}/${item.thumbnail}?v=${item.revision}`) : null;
  const duration = Number(item.duration_ticks) > 0 ? clockDuration(item.duration_ticks) : '';
  const [failed, setFailed] = useState<string | null>(null);
  const hasImage = src && src !== failed;

  return (
    <article className="project-tile" data-state={item.status}>
      <button type="button" className="project-item" title={item.name} disabled={locked}
        onClick={() => void openProject(item.id)}>
        <span className="thumbnail">
          {hasImage ? (
            <img src={src} alt="" loading="lazy" onError={() => setFailed(src)} />
          ) : (
            <span className="blank-cover">
              <FileVideo size={34} weight="duotone" />
            </span>
          )}
          {duration && <span className="tile-caption">{duration}</span>}
        </span>
        <strong className="project-name truncate">{item.name}</strong>
        <span className="state-mark">{t(STATE_LABELS[item.status] ?? '处理中')}</span>
        <span className="project-revision">R{item.revision}</span>
        <time className="modified" dateTime={item.updated_at}>{dateFormat.format(new Date(item.updated_at))}</time>
      </button>
      <Menu label={`${t('管理工程')} · ${item.name}`} trigger={<Dots size={19} weight="bold" />} align="end"
        entries={[
          { label: t('打开工程'), icon: <FolderOpen />, disabled: locked, onSelect: () => void openProject(item.id) },
          { label: t('重命名'), icon: <Pencil />, disabled: locked, onSelect: () => projectDialogs.emit({ kind: 'rename', project: item }) },
          { separator: true },
          { label: t('删除工程'), icon: <Trash2 />, danger: true, disabled: locked || live, onSelect: () => void removeProject(item) },
        ]} />
    </article>
  );
}

const START_ICONS = { cut: Scissors, dialogue: AudioLines, script: Note };

function FirstProject() {
  const locked = useLocked();
  const [dragging, setDragging] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  function start(files: FileList | null) {
    if (!locked && files?.length) projectDialogs.emit({ kind: 'blank', files: Array.from(files) });
  }
  return (
    <div className="first-project" data-drag={dragging}
      onDragOver={event => {
        if (!event.dataTransfer.types.includes('Files')) return;
        event.preventDefault();
        setDragging(!locked);
      }}
      onDragLeave={event => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDragging(false);
      }}
      onDrop={event => { event.preventDefault(); setDragging(false); start(event.dataTransfer.files); }}>
      <input ref={input} type="file" multiple accept={MEDIA_TYPES} hidden
        onChange={event => { start(event.target.files); event.target.value = ''; }} />
      <button className="first-import" disabled={locked} onClick={() => input.current?.click()}>
        <EmptyTimeline />
        <strong>{dragging ? t('松开即可导入') : t('拖入素材，新建工程')}</strong>
        <span>{t('支持视频、图片和音频，可以一次导入多个文件。')}</span>
        <span className="import-label"><Upload size={16} />{t('选择文件')}</span>
      </button>
    </div>
  );
}

export function ProjectsPage() {
  const data = useApp(state => state.data);
  const connection = useApp(state => state.connection);
  const locked = useLocked();
  const [filter, setFilter] = useState<Filter>('all');
  const [query, setQuery] = useState('');
  const [sort, setSort] = useState<'date' | 'name'>('date');
  const [layout, setLayout] = useState<Layout>(readLayout);
  const projects = data?.projects ?? [];
  const visible = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return projects.filter(
      item => (filter === 'all' || filter === item.status) && item.name.toLowerCase().includes(needle),
    ).sort(
      sort === 'date'
        ? byLastEdit
        : (a, b) => a.name.localeCompare(b.name, 'zh-CN', { numeric: true }),
    );
  }, [projects, filter, query, sort]);

  function changeLayout(next: Layout) {
    setLayout(next);
    setViewPreference('cutbot.projects.layout', next);
  }

  return (
    <div className="page-shell projects-page">
      <PageHeader title={t('我的工程')} actions={
        <>
          <Button variant="quiet" data-compose size="md" disabled={locked || !data}
            title={t('用内置素材生成一个 6 秒的示例工程')}
            icon={<Play size={15} />} onClick={() => projectDialogs.emit({ kind: 'compose' })}>
            {t('体验示例')}
          </Button>
          <Button id="newProject" variant="primary" size="md" data-lock disabled={locked || !data}
            icon={<Plus size={16} weight="bold" />} onClick={() => projectDialogs.emit({ kind: 'blank' })}>
            {t('新建工程')}
          </Button>
        </>
      } />
      <EngineNotice variant="page" />
      <Notice slot="projectsStatus" />
      {connection.kind === 'problem' && (
        <Button className="self-start" disabled={locked} onClick={() => void useApp.getState().refreshSettings(true)}>
          {t('重新连接')}
        </Button>
      )}
      <section className="project-starts" aria-label={t('快速开始')}>
        {STARTS.map(({ id, title, detail }) => {
          const Icon = START_ICONS[id];
          return (
            <button key={id} className="project-start" data-start={id} disabled={locked || !data}
              onClick={() => projectDialogs.emit({ kind: id })}>
              <Icon size={22} />
              <span className="start-label">
                <strong>{t(title)}</strong>
                <span>{t(detail)}</span>
              </span>
            </button>
          );
        })}
      </section>
      <section aria-label={t('工程库')} className="project-library" data-empty={data && !projects.length}>
        <div className="projects-tools" hidden={!projects.length}>
          <div className="project-filters" role="group" aria-label={t('工程状态')}>
            {FILTERS.map(([value, label]) => (
              <button key={value} data-filter={value} aria-pressed={filter === value}
                onClick={() => setFilter(value)}>
                {t(label)}
                <span id={value === 'all' ? 'projectCount' : undefined}>
                  {value === 'all' ? projects.length : projects.filter(item => item.status === value).length}
                </span>
              </button>
            ))}
          </div>
          <div className="project-controls">
            <SearchField id="projectSearch" value={query} onChange={setQuery}
              placeholder={t('搜索工程')} label={t('搜索工程')} icon={<Search size={16} />} />
            <select id="projectSort" aria-label={t('工程排序')} value={sort}
              onChange={event => setSort(event.target.value as 'date' | 'name')}>
              <option value="date">{t('最近修改')}</option>
              <option value="name">{t('按名称')}</option>
            </select>
            <Segmented<Layout> value={layout} onChange={changeLayout}
              options={[
                { value: 'grid', label: <Grid2x2 size={17} active={layout === 'grid'} />, title: t('网格') },
                { value: 'list', label: <List size={17} />, title: t('列表') },
              ]}
              attributes={value => ({ 'data-layout': value })} />
          </div>
        </div>
        <div id="projectList" className="project-list" data-layout={layout}>
          {!data && connection.kind !== 'problem' && (
            <>
              <span className="sr-only" role="status">{t('正在读取本机工程…')}</span>
              {Array.from({ length: 6 }, (_, index) => <div key={index} className="skeleton-card" aria-hidden="true" />)}
            </>
          )}
          {data && visible.map(item => <ProjectTile item={item} key={item.id} />)}
          {data && !visible.length && (
            <div className="gallery-empty col-span-full">
              {projects.length ? (
                <EmptyState icon={<Search size={28} />} title={t('没有匹配的工程')}
                  action={<Button onClick={() => { setFilter('all'); setQuery(''); }}>{t('清除筛选')}</Button>} />
              ) : (
                <FirstProject />
              )}
            </div>
          )}
        </div>
      </section>
    </div>
  );
}
