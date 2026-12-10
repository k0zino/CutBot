import { api, errorMessage } from '@/lib/api';
import { Button } from '@/components/ui/Button';
import { StatusDot } from '@/components/ui/surfaces';
import type { HealthItem } from '@/lib/types';
import { useApp, useLocked } from '@/store/app';
import { t } from '@/lib/i18n';

const ROWS = [
  { key: 'filmcraft', name: 'FilmCraft', purpose: '多轨剪辑与成片导出' },
  { key: 'effectcraft', name: 'EffectCraft', purpose: '动效与合成' },
  { key: 'photocraft', name: 'PhotoCraft', purpose: '图层封面' },
  { key: 'gimp', name: 'GIMP', purpose: '图层封面' },
  { key: 'ffmpeg', name: 'FFmpeg', purpose: '媒体编解码' },
  { key: 'ffprobe', name: 'FFprobe', purpose: '成片校验' },
];

const STATUS_LABELS: Record<string, string> = {
  not_configured: '未配置',
  unchecked: '未检查连接',
  reachable: '已连通',
  unreachable: '未连通',
  missing: '未找到 CLI',
  not_runnable: 'CLI 无法运行',
  flatpak_only: '仅 Flatpak',
};

const SOURCE_LABELS: Record<string, string> = {
  override: '手动指定',
  path: 'PATH',
  native_install: '系统安装目录',
  snap: 'Snap',
  workspace: '工作区',
};

const PROBLEM_STATUSES = ['unreachable', 'not_runnable'];

const DOWNLOAD_CLASS =
  'btn inline-flex h-[var(--control-md)] flex-none items-center justify-center gap-1.5 rounded-md border border-line bg-raised px-2 text-xs font-medium whitespace-nowrap select-none hover:border-line-strong hover:bg-active';

export function HealthList() {
  const health = useApp(state => state.data?.health);
  const checked = useApp(state => state.cube);
  const locked = useLocked();

  if (!health) {
    return <p className="px-3 py-8 text-center text-xs text-fg-3">{t('正在读取本机引擎状态…')}</p>;
  }

  // A manual check overrides the bootstrap snapshot until the next refresh.
  const cube = health.cutecube.configured ? (checked ?? health.cutecube) : health.cutecube;
  const rows = [
    ...ROWS.map(row => ({ ...row, item: health[row.key] as HealthItem | undefined })),
    { key: 'cutecube', name: 'CuteCube', purpose: t('动效模板'), item: cube as HealthItem | undefined },
  ];

  async function check() {
    await useApp.getState().work(async () => {
      const app = useApp.getState();
      app.notice('settingsStatus', t('正在检查 CuteCube MCP…'));
      try {
        const result = await api<HealthItem>('/api/cutecube/health');
        app.setCube(result);
        app.notice(
          'settingsStatus',
          result.available
            ? t('CuteCube MCP 已完成认证检查。')
            : t('未能确认 CuteCube MCP 连通，请检查服务与本机配置。'),
          !result.available,
        );
      } catch (error) {
        app.notice('settingsStatus', errorMessage(error), true);
      }
    });
  }

  return (
    <div id="health" aria-live="polite" className="flex flex-col divide-y divide-line">
      {rows.map(row => {
        const item = row.item;
        if (!item) return null;
        const install = item.available
          ? t(SOURCE_LABELS[item.source ?? ''] ?? '')
          : item.desktop_available
            ? t('桌面版已找到')
            : null;
        const label = item.version
          ? `CLI ${item.version}`
          : t(STATUS_LABELS[item.status] ?? (item.available ? '已找到' : '未找到'));
        const tone = item.available ? 'ok' : PROBLEM_STATUSES.includes(item.status) ? 'problem' : 'idle';
        return (
          <div
            key={row.key}
            title={[item.path, item.detail].filter(Boolean).join('\n')}
            className="flex flex-wrap items-center gap-3 px-3 py-2.5"
          >
            <div className="min-w-0 flex-1">
              <strong className="text-[13px] font-medium text-fg">{row.name}</strong>
              <small className="block truncate text-[11px] text-fg-3">
                {[row.purpose, install].filter(Boolean).join(' · ')}
              </small>
            </div>
            <span className="flex flex-none items-center gap-1.5 text-xs text-fg-2">
              <StatusDot tone={tone} />
              {label}
            </span>
            {item.cli_download_url && (
              <a
                className={DOWNLOAD_CLASS}
                href={item.cli_download_url}
                target="_blank"
                rel="noopener noreferrer"
                aria-label={`${t('打开 ')}${row.name}${t(' CLI 官网下载页')}`}
              >
                {item.available ? t('官网下载') : t('下载 CLI')}
              </a>
            )}
            {row.key === 'cutecube' && item.configured && (
              <Button variant="default" size="sm" disabled={locked} onClick={() => void check()}>
                {t('检查连接')}
              </Button>
            )}
          </div>
        );
      })}
    </div>
  );
}
