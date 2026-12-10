import { useEffect, useState } from 'react';
import { BrandMark } from './BrandMark';
import {
  AudioLines,
  Bot,
  ClipboardCheck,
  History,
  Download,
  Menu as MenuIcon,
  Scissors,
  PanelLeft,
  PanelBottom,
  Search,
} from '@/components/icons';
import { QuickOpen, modifier } from './QuickOpen';
import { Button, IconButton, ToolbarDivider } from '@/components/ui/Button';
import { Menu, type MenuEntry } from '@/components/ui/Menu';
import { projectDialogs, removeProject } from '@/features/projects/actions';
import { useGuide } from '@/store/guide';
import { projectDetails } from '@/features/studio/projectMeta';
import { exportRevisionOf } from '@/features/studio/exportRevision';
import { getPlayer } from '@/features/studio/player';
import { useLocale, t } from '@/lib/i18n';
import { studioBus } from '@/lib/bus';
import { projectUrl } from '@/lib/api';
import { goTo } from '@/lib/router';
import { useApp, useLocked } from '@/store/app';
import { useAssistant } from '@/store/assistant';
import { useDialogue } from '@/store/dialogue';
import { useLive } from '@/store/live';
import { taskActive, useRoughCut } from '@/store/roughcut';
import { useSettings } from '@/store/settings';
import { useTheme } from '@/store/theme';

/** Stable empty list: a fresh [] in a selector would re-render forever. */
const NO_ITEMS: never[] = [];

/**
 * The window title bar: a collapsed menu, the project context and the handful of
 * actions that are used on every cut. Everything else lives in the menu, so the
 * bar stays one row tall at any window width.
 */
export function TitleBar({ compact, toggleRail }: { compact: boolean; toggleRail: () => void }) {
  const [quickOpen, setQuickOpen] = useState(false);
  useEffect(() => {
    function shortcut(event: KeyboardEvent) {
      if (!(event.ctrlKey || event.metaKey) || event.shiftKey || event.altKey || event.isComposing) return;
      if (event.key.toLowerCase() !== 'k' || document.querySelector('[role="dialog"]')) return;
      event.preventDefault();
      setQuickOpen(true);
    }
    document.addEventListener('keydown', shortcut);
    return () => document.removeEventListener('keydown', shortcut);
  }, []);

  const page = useApp(state => state.page);
  const project = useApp(state => state.data?.project);
  const projects = useApp(state => state.data?.projects);
  const operations = useApp(state => state.data?.operations ?? NO_ITEMS);
  const presets = useApp(state => state.data?.presets ?? NO_ITEMS);
  const health = useApp(state => state.data?.health);
  const panels = useApp(state => state.panels);
  const inspectorOpen = useApp(state => state.inspectorOpen);
  const locked = useLocked();
  const panelOpen = useAssistant(state => state.panelOpen);
  const liveSession = useLive(state => state.session);
  const taskRunning = useRoughCut(state => taskActive(state.task));
  const locale = useLocale(state => state.locale);
  const theme = useTheme(state => state.theme);

  const ready = project?.status === 'ready';
  const workspace = page === 'studio' && (ready || (project?.status === 'draft' && project.preset_id === 'blank'));
  const filmcraft = !!health?.filmcraft?.available;
  const exportRevision = exportRevisionOf(project ?? null, operations);
  const command = (name: Parameters<typeof studioBus.emit>[0]) => () => studioBus.emit(name);

  const entries: MenuEntry[] = [
    { section: t('工程') },
    { label: t('新建工程'), disabled: locked || !projects, hint: modifier + ' N', onSelect: () => projectDialogs.emit({ kind: 'blank' }) },
    { label: t('体验示例'), disabled: locked || !projects, onSelect: () => projectDialogs.emit({ kind: 'compose' }) },
  ];
  if (page === 'studio' && project) entries.push(
    { separator: true },
    { label: t('重命名'), disabled: locked, onSelect: () => projectDialogs.emit({ kind: 'rename', project }) },
    { label: t('删除工程'), danger: true, disabled: locked || !!liveSession, onSelect: () => void removeProject(project) },

    { separator: true },
    { section: t('剪辑') },
    {
      label: t('AI 粗剪'),
      disabled: locked || !workspace || !filmcraft,
      onSelect: () => useRoughCut.getState().openDialog(),
    },
    {
      label: t('审片与返修'),
      disabled: locked || !ready || project.preset_id !== 'rough-cut' || !!liveSession || !filmcraft,
      onSelect: () => {
        getPlayer()?.pause();
        useRoughCut.getState().openDialog({ review: true, external: true });
      },
    },
    {
      label: t('局部修改'),
      disabled: locked || !ready || project.preset_id !== 'rough-cut' || taskRunning || !!liveSession || !filmcraft,
      onSelect: () => {
        getPlayer()?.pause();
        useRoughCut.getState().openLocal();
      },
    },
    {
      label: t('口播改片'),
      disabled: locked || !workspace || !!liveSession || !filmcraft,
      onSelect: () => {
        getPlayer()?.pause();
        useDialogue.getState().openDialog();
      },
    },
    {
      label: t('为当前剪辑配音'),
      disabled: locked || !ready || !project.native.filmcraft || !!liveSession || !filmcraft,
      onSelect: command('voice'),
    },

    { separator: true },
    { section: t('视图') },
    {
      label: t('素材库'),
      checked: panels.bin,
      disabled: !workspace || !ready,
      onSelect: () => useApp.getState().togglePanel('bin'),
    },
    {
      label: t('监视器'),
      checked: panels.viewer,
      disabled: !workspace || !ready,
      onSelect: () => useApp.getState().togglePanel('viewer'),
    },
    {
      label: t('时间线'),
      checked: panels.desk,
      disabled: !workspace || !ready,
      onSelect: () => useApp.getState().togglePanel('desk'),
    },
    {
      label: t('AI 助手'),
      checked: panelOpen,
      disabled: !workspace,
      onSelect: () => {
        const next = !panelOpen;
        useAssistant.getState().setPanelOpen(next);
        if (next) {
          useApp.getState().setInspectorOpen(false);
          void useAssistant.getState().loadHistory();
        }
      },
    },
    {
      label: t('协作与记录'),
      checked: inspectorOpen,
      disabled: !workspace,
      onSelect: () => {
        const next = !inspectorOpen;
        useApp.getState().setInspectorOpen(next);
        if (next) useAssistant.getState().setPanelOpen(false);
      },
    },

    { separator: true },
    { section: t('工具') },
    { label: t('添加标记'), disabled: !ready || !!liveSession, onSelect: command('marker') },
    { label: t('视频封面'), disabled: !ready, onSelect: command('cover') },
    { label: t('编辑器交接'), disabled: !ready, onSelect: command('handoff') },
    { label: t('重新读取原生工程'), disabled: !ready, onSelect: command('reload-native') },
    {
      label: t('保存 MP4'),
      disabled: !ready,
      onSelect: () => {
        // The monitor already offers this download; the menu just saves a trip.
        const link = document.getElementById('downloadVideo') as HTMLAnchorElement | null;
        if (link) link.click();
        else if (project) {
          const anchor = document.createElement('a');
          anchor.href = projectUrl(project, `artifact/preview_video?v=${exportRevision}`);
          anchor.download = 'final.mp4';
          anchor.click();
        }
      },
    },

  );
  entries.push(
    { separator: true },
    { section: t('帮助') },
    { label: t('新手指南'), onSelect: () => useGuide.getState().openGuide() },
    { label: t('偏好设置'), hint: modifier + ' ,', onSelect: () => goTo('settings') },
    {
      label: t('引擎与工具'),
      onSelect: () => {
        goTo('settings');
        useSettings.getState().focusEngines();
      },
    },

    { separator: true },
    { section: t('外观') },
    { label: t('深色'), checked: theme === 'dark', onSelect: () => useTheme.getState().setTheme('dark') },
    { label: t('浅色'), checked: theme === 'light', onSelect: () => useTheme.getState().setTheme('light') },

    { separator: true },
    { section: t('语言') },
    { label: '中文', checked: locale === 'zh', onSelect: () => useLocale.getState().setLocale('zh') },
    { label: 'English', checked: locale === 'en', onSelect: () => useLocale.getState().setLocale('en') },
  );

  async function switchProject(id: string) {
    if (!id || id === project?.id) return;
    const app = useApp.getState();
    await app.work(async () => {
      try {
        await app.loadWorkspace(id);
      } catch (error) {
        app.notice('studioStatus', error instanceof Error ? error.message : String(error), true);
      }
    });
  }

  return (
    <header className="topbar">
      <a
        href="#projects"
        aria-label={t('CutBot 工程首页')}
        onClick={event => {
          event.preventDefault();
          goTo('projects');
        }}
        className="brand-link"
      >
        <BrandMark />
        <strong>CutBot</strong>
      </a>

      <Menu label={t('菜单')} trigger={<MenuIcon size={17} />} entries={entries} />
      {page !== 'studio' && (
        <IconButton id="toggleRail" label={compact ? t('展开侧栏') : t('收起侧栏')} onClick={toggleRail}>
          <PanelLeft size={17} />
        </IconButton>
      )}
      <button type="button" id="openCommands" aria-label={t('快速打开')} title={t('快速打开') + ' · ' + modifier + ' K'}
        onClick={() => setQuickOpen(true)}>
        <Search size={15} />
        <span>{t('搜索工程或命令')}</span>
        <kbd>{modifier} K</kbd>
      </button>
      {quickOpen && <QuickOpen entries={entries} close={() => setQuickOpen(false)} />}

      {workspace && project && (
        <select
          id="activeTitle"
          disabled={locked}
          aria-label={t('切换工程')}
          className="!h-[var(--control-md)] !w-auto max-w-[300px] truncate border-transparent bg-raised text-[13px] font-medium hover:border-line-strong"
          value={project.id}
          onChange={event => void switchProject(event.target.value)}
        >
          {(projects ?? []).map(item => (
            <option key={item.id} value={item.id}>
              {item.name}
            </option>
          ))}
        </select>
      )}

      {workspace && !ready && <span className="text-xs text-fg-3">{t('草稿')}</span>}
      <p id="projectDetails" hidden={!workspace || !ready} className="min-w-0 truncate pl-1 text-xs text-fg-3">
        {workspace ? projectDetails(project ?? null, presets) : ''}
      </p>
      {workspace && ready && (
        <span id="projectRevision" className="font-mono text-[10.5px] text-fg-3" title={t('已提交版本 R').replace('R', `R${project!.revision}`)}>
          R{project!.revision}
        </span>
      )}

      <div hidden={!workspace} className="ml-auto flex flex-none items-center gap-1.5" role="toolbar" aria-label={t('剪辑工具')}>
        {workspace && ready && (
          <div className="panel-switches">
            <IconButton label={t('素材库')} active={panels.bin} onClick={() => useApp.getState().togglePanel('bin')}>
              <PanelLeft size={17} />
            </IconButton>
            <IconButton label={t('时间线')} active={panels.desk} onClick={() => useApp.getState().togglePanel('desk')}>
              <PanelBottom size={17} />
            </IconButton>
            <ToolbarDivider />
          </div>
        )}
        <IconButton
          id="assistantVisibility"
          label={t('AI 助手')}
          active={panelOpen}
          onClick={() => {
            const next = !panelOpen;
            useAssistant.getState().setPanelOpen(next);
            if (next) {
              useApp.getState().setInspectorOpen(false);
              void useAssistant.getState().loadHistory();
            }
          }}
        >
          <Bot className="size-[18px]" />
        </IconButton>
        <IconButton
          id="inspectorVisibility"
          label={t('协作与记录')}
          active={inspectorOpen}
          onClick={() => {
            const next = !inspectorOpen;
            useApp.getState().setInspectorOpen(next);
            if (next) useAssistant.getState().setPanelOpen(false);
          }}
        >
          <History className="size-[17px]" />
        </IconButton>
        {workspace && ready && <>
          <ToolbarDivider />
          <Button
            id="showRoughCut"
            variant="default"
            size="md"
            icon={<Scissors className="size-3.5" />}
            data-lock
            aria-controls="roughCutDialog"
            disabled={locked || !workspace || !filmcraft}
            title={filmcraft ? t('AI 粗剪 · 从工程素材库选择视频') : t('请先安装 FilmCraft CLI')}
            onClick={() => useRoughCut.getState().openDialog()}
          >
            <span>{t('AI 粗剪')}</span>
          </Button>
          <Button
            id="showCutReview"
            title={t('审片与返修')}
            variant="quiet"
            size="md"
            icon={<ClipboardCheck className="size-3.5" />}
            data-lock
            aria-controls="roughCutDialog"
            hidden={project?.preset_id !== 'rough-cut'}
            disabled={locked || !ready || !!liveSession || !filmcraft}
            onClick={() => {
              getPlayer()?.pause();
              useRoughCut.getState().openDialog({ review: true, external: true });
            }}
          >
            <span>{t('审片')}</span>
          </Button>
          <Button
            id="showDialogue"
            variant="quiet"
            size="md"
            icon={<AudioLines className="size-3.5" />}
            aria-haspopup="dialog"
            aria-controls="dialogueReview"
            disabled={locked || !workspace || !!liveSession || !filmcraft}
            title={liveSession ? t('请先退出预览会话') : t('口播改片 · 试听并修改已保存的工程')}
            onClick={() => {
              getPlayer()?.pause();
              useDialogue.getState().openDialog();
            }}
          >
            <span>{t('口播改片')}</span>
          </Button>
          <a id="saveExport" className="btn export-link" download="final.mp4"
            href={projectUrl(project, `artifact/preview_video?v=${exportRevision}`)} title={t('保存 MP4')}>
            <Download size={16} weight="bold" />
            <span>{t('保存 MP4')}</span>
          </a>
        </>}
      </div>
    </header>
  );
}
