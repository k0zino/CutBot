import { setViewPreference, viewPreference } from '@/lib/viewPreferences';
import { useMemo, useState, type ReactNode } from 'react';
import {
  Clapperboard, FileVideo, FolderOpen, Globe, HelpCircle, Library, Moon,
  Music, Settings2, Subtitles, Sun,
} from '@/components/icons';
import { byLastEdit, openProject, projectDialogs } from '@/features/projects/actions';
import { t, useLocale } from '@/lib/i18n';
import { goTo } from '@/lib/router';
import { useApp, useLocked, type Page } from '@/store/app';
import { useGuide } from '@/store/guide';
import { useTheme } from '@/store/theme';
import { TitleBar } from './TitleBar';
import { IconButton } from './ui/Button';
import { StatusDot } from './ui/surfaces';

const LINKS = {
  projects: [FolderOpen, '我的工程', '工程'],
  studio: [Clapperboard, '剪辑工作台', '剪辑'],
  subtitles: [Subtitles, '字幕审阅', '字幕'],
  library: [Music, '音频库', '音频'],
  prompts: [Library, '剪辑技能', '技能'],
  settings: [Settings2, '偏好设置', '设置'],
} as const;

function RailLink({ to }: { to: Page }) {
  const page = useApp(state => state.page);
  const data = useApp(state => state.data);
  const active = page === to;
  const [Icon, title, short] = LINKS[to];
  return (
    <a
      href={`#${to}`}
      aria-label={t(title)}
      title={t(title)}
      aria-current={active ? 'page' : undefined}
      onClick={event => {
        event.preventDefault();
        if (to === 'studio' && data && !data.project) {
          if (data.projects.length) void openProject(data.projects.slice().sort(byLastEdit)[0].id);
          else projectDialogs.emit({ kind: 'blank' });
        } else goTo(to);
      }}
      className="rail-link"
    >
      <Icon size={17} />
      <span>{t(page === 'studio' ? short : title)}</span>
    </a>
  );
}

export function AppShell({ children }: { children: ReactNode }) {
  const connection = useApp(state => state.connection);
  const page = useApp(state => state.page);
  const data = useApp(state => state.data);
  const locked = useLocked();
  const locale = useLocale(state => state.locale);
  const dark = useTheme(state => state.theme === 'dark');
  const studio = page === 'studio';
  const recent = useMemo(() => data?.projects.slice()
    .sort(byLastEdit).slice(0, 8) ?? [], [data?.projects]);
  const [compact, setCompact] = useState(() => viewPreference('cutbot.rail.compact') === '1');
  function toggleRail() {
    setViewPreference('cutbot.rail.compact', compact ? '0' : '1');
    setCompact(!compact);
  }

  return (
    <div className="app-frame" data-page={page} data-compact={compact || studio}>
      <TitleBar compact={compact} toggleRail={toggleRail} />
      <nav aria-label={t('页面')} className="app-rail">
        <div className="rail-group">
          {!studio && <h2>{t('创作空间')}</h2>}
          <RailLink to="projects" />
          <RailLink to="studio" />
        </div>
        <div className="rail-group">
          {!studio && <h2>{t('工具与资源')}</h2>}
          <RailLink to="subtitles" />
          <RailLink to="library" />
          <RailLink to="prompts" />
        </div>
        {!studio && recent.length > 0 && (
          <div className="rail-group recent-links">
            <h2>{t('最近修改')}</h2>
            {recent.map(item => (
              <button
                key={item.id}
                className="rail-link"
                aria-current={data?.project?.id === item.id || undefined}
                title={item.name}
                disabled={locked}
                onClick={() => void openProject(item.id)}
              >
                <FileVideo size={15} />
                <span className="truncate">{item.name}</span>
              </button>
            ))}
          </div>
        )}
        <div className="rail-group rail-foot">
          <button className="rail-link" title={t('新手指南')} aria-label={t('新手指南')}
            onClick={() => useGuide.getState().openGuide()}>
            <HelpCircle size={17} />
            {!studio && <span>{t('新手指南')}</span>}
          </button>
          <RailLink to="settings" />
        </div>
        <div className="rail-utilities">
          <span className="rail-status" role="status" aria-label={t(connection.label)} title={t(connection.label)}>
            <StatusDot tone={connection.kind === 'online' ? 'ok' : connection.kind === 'problem' ? 'problem' : 'idle'} />
            {!studio && <span>{t(connection.label)}</span>}
          </span>
          <IconButton size="sm" label={locale === 'zh' ? 'Switch to English' : t('切换到中文')}
            onClick={() => useLocale.getState().setLocale(locale === 'zh' ? 'en' : 'zh')}>
            <Globe size={17} />
          </IconButton>
          <IconButton size="sm" label={dark ? t('切换到浅色') : t('切换到深色')}
            onClick={() => useTheme.getState().setTheme(dark ? 'light' : 'dark')}>
            {dark ? <Sun size={17} /> : <Moon size={17} />}
          </IconButton>
        </div>
      </nav>
      {children}
    </div>
  );
}
