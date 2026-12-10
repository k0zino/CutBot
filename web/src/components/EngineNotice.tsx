import { Download } from '@/components/icons';
import { goTo } from '@/lib/router';
import { useApp } from '@/store/app';
import { useSettings } from '@/store/settings';
import { Button } from './ui/Button';
import { t } from '@/lib/i18n';

const ENGINE_CLIS = [
  ['filmcraft', 'FilmCraft'],
  ['effectcraft', 'EffectCraft'],
] as const;

const DEMO_DEPENDENCIES = [
  ['filmcraft', 'FilmCraft CLI'],
  ['effectcraft', 'EffectCraft CLI'],
  ['ffmpeg', 'FFmpeg'],
  ['ffprobe', 'FFprobe'],
] as const;

/**
 * Missing-engine banner. `page` explains which editing CLIs are absent;
 * `compose` lists everything the built-in example needs.
 */
export function EngineNotice({ variant, onGuide }: { variant: 'page' | 'compose'; onGuide?: () => void }) {
  const health = useApp(state => state.data?.health);
  if (!health) return null;
  const missingClis = ENGINE_CLIS.filter(([key]) => !health[key]?.available);
  const missingDependencies = DEMO_DEPENDENCIES.filter(([key]) => !health[key]?.available).map(([, name]) => name);

  const guide = (
    <Button
      variant="quiet"
      size="sm"
      data-engine-guide
      onClick={() => {
        onGuide?.();
        goTo('settings');
        useSettings.getState().focusEngines();
      }}
    >
      {t('安装说明')}
    </Button>
  );

  if (variant === 'compose') {
    if (!missingDependencies.length) return null;
    return (
      <div
        id="composeDependencies"
        className="flex flex-wrap items-center gap-x-3 gap-y-2 rounded-md border border-warn/40 bg-warn/10 px-3 py-2 text-xs text-fg"
      >
        <p id="composeRequirements" role="status" className="min-w-0 flex-1">
          {t('生成示例需要以下工具。安装后请重新打开 CutBot。')} {missingDependencies.join(' / ')}
        </p>
        {guide}
      </div>
    );
  }

  if (!missingClis.length) return null;
  return (
    <div
      data-engine-setup
      className="flex flex-wrap items-center gap-x-3 gap-y-2 rounded-md border border-warn/40 bg-warn/10 px-3 py-2 text-xs text-fg"
    >
      <p role="status" className="min-w-0 flex-1">
        {t('以下剪辑引擎的 CLI 不可用。安装后请重新打开 CutBot。')} {missingClis.map(([, name]) => name).join(' / ')}
      </p>
      <div className="dependency-actions flex flex-wrap items-center gap-1">
        {missingClis.map(([key, name]) => {
          const url = health[key]?.cli_download_url;
          if (!url) return null;
          return (
            <a
              key={key}
              href={url}
              target="_blank"
              rel="noopener noreferrer"
              className="btn inline-flex h-[var(--control-md)] items-center gap-1.5 rounded-md border border-line bg-raised px-2 text-xs font-medium text-fg hover:border-line-strong hover:bg-active"
            >
              <Download className="size-3.5" aria-hidden="true" />
              {t('下载')} {name} CLI
            </a>
          );
        })}
        {guide}
      </div>
    </div>
  );
}
