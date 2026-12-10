import { useEffect, useState } from 'react';
import { Download, ExternalLink, Plug, RefreshCw } from '@/components/icons';
import { Button } from '@/components/ui/Button';
import { errorMessage } from '@/lib/api';
import { t } from '@/lib/i18n';
import type { DesktopMagpieStatus } from '@/lib/types';
import { useApp, useLocked } from '@/store/app';

function bytes(value: number): string {
  if (!value) return '0 MB';
  return `${(value / (1024 * 1024)).toFixed(value >= 100 * 1024 * 1024 ? 0 : 1)} MB`;
}

function version(status: DesktopMagpieStatus | null): string {
  return status?.version ? ` v${status.version}` : '';
}

function isWorking(status: DesktopMagpieStatus | null): boolean {
  return !!status && ['checking', 'downloading', 'installing', 'starting', 'stopping', 'signing_in'].includes(status.phase);
}

interface ProviderRow {
  id: string;
  name: string;
  signedIn: boolean;
  accountId: string | null;
  modelCount: number;
}

const KNOWN_PROVIDERS = [
  { id: 'qoder-cn', name: 'Qoder CN' },
  { id: 'qoder', name: 'Qoder' },
  { id: 'qoder-team', name: 'Qoder Teams' },
  { id: 'qwenwork', name: 'QwenWork' },
];

function providerRows(status: DesktopMagpieStatus | null): ProviderRow[] {
  const rows = new Map<string, ProviderRow>(
    KNOWN_PROVIDERS.map(provider => [provider.id, { ...provider, signedIn: false, accountId: null, modelCount: 0 }]),
  );
  for (const provider of status?.providers ?? []) {
    if (!provider.oauth || provider.id === 'qwenwork-enterprise') continue;
    rows.set(provider.id, {
      id: provider.id,
      name: provider.name || rows.get(provider.id)?.name || provider.id,
      signedIn: provider.signedIn,
      accountId: provider.accountId,
      modelCount: provider.modelCount,
    });
  }
  return [...rows.values()];
}

export function MagpiePanel() {
  const bridge = window.cutbotDesktop?.magpie;
  const locked = useLocked();
  const [status, setStatus] = useState<DesktopMagpieStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');

  useEffect(() => {
    if (!bridge) return;
    let live = true;
    bridge.status().then(next => live && setStatus(next)).catch(next => live && setError(errorMessage(next)));
    const off = bridge.onStatus(next => live && setStatus(next));
    return () => {
      live = false;
      off();
    };
  }, [bridge]);

  if (!bridge) return null;

  async function run(action: () => Promise<DesktopMagpieStatus>, refresh = true) {
    setBusy(true);
    setError('');
    try {
      const next = await action();
      setStatus(next);
      if (refresh) await useApp.getState().refreshProviderCatalog();
    } catch (next) {
      setError(errorMessage(next));
      await bridge?.status().then(setStatus).catch(() => {});
    } finally {
      setBusy(false);
    }
  }

  async function installAndConnect() {
    await run(async () => {
      await bridge!.install();
      return bridge!.start();
    });
  }

  async function startAndConnect() {
    await run(() => bridge!.start());
  }

  const working = busy || locked || !status || isWorking(status);
  const progress = status?.progress;
  const percent = progress?.total ? Math.min(100, Math.round((progress.received / progress.total) * 100)) : null;
  const system = status?.system;

  return (
    <section id="magpiePanel" aria-labelledby="magpieHeading" className="grid gap-2 rounded-lg border border-line bg-inset px-3 py-3">
      <div className="flex flex-wrap items-center gap-2">
        <Plug className="size-4 text-fg-3" aria-hidden="true" />
        <h3 id="magpieHeading" className="text-[13px] font-semibold text-fg">
          {t('Magpie 订阅')}
        </h3>
        {status?.running && (
          <span className="rounded border border-line-strong px-1.5 py-0.5 text-[10.5px] text-fg-3">
            {status.qoderCn ? t('Qoder CN 已连接') : t('运行中')}
          </span>
        )}
        <small className="text-[11px] text-fg-3">{version(status)}</small>
      </div>

      <p className="text-xs leading-relaxed text-fg-3">
        {t('在 CutBot 里下载并管理一个独立的 Magpie。Qoder CN、ChatGPT 等订阅由 Magpie 登录；CutBot 核心只读取它的本机网关，登录信息保存在 Magpie 自己的 data 目录。首次下载会校验官方 SHA-256。')}
      </p>

      {system?.running && !status?.installed && (
        <p id="magpieSystem" className="text-xs text-fg-2">
          {`${t('已检测到本机 Magpie')}${system.version ? ` v${system.version}` : ''}${t('，当前模型直接来自它。也可以下载一个只属于 CutBot 的独立副本。')}`}
        </p>
      )}

      {system?.running && status?.installed && !status.running && (
        <p id="magpieSystemFallback" className="text-xs text-fg-2">
          {t('本机另一个 Magpie 正在运行，当前模型来自它；启动独立副本后会切换到这个副本。')}
        </p>
      )}

      {status?.installed && (
        <p id="magpieState" className="text-xs text-fg-2">
          {status.running
            ? `${t('独立 Magpie 正在本机运行')}${status.port ? ` · 127.0.0.1:${status.port}` : ''}`
            : t('独立 Magpie 已安装，尚未启动。')}
        </p>
      )}

      {status?.message && <p className="text-xs text-fg-2">{status.message}</p>}

      {progress && (
        <div className="grid gap-1">
          <progress
            id="magpieProgress"
            className="h-1.5 w-full overflow-hidden rounded accent-[var(--color-accent)]"
            value={progress.received}
            max={progress.total || progress.received || 1}
          />
          <p className="text-[11px] text-fg-3">
            {percent === null
              ? `${t('已下载')} ${bytes(progress.received)}`
              : `${t('已下载')} ${bytes(progress.received)} / ${bytes(progress.total)} · ${percent}%`}
          </p>
        </div>
      )}

      {error && (
        <p id="magpieError" role="alert" className="text-xs text-danger">
          {error}
        </p>
      )}

      <div className="flex flex-wrap items-center gap-1.5">
        {!status?.installed ? (
          <Button
            id="magpieInstall"
            variant="primary"
            size="sm"
            disabled={working}
            icon={<Download className="size-3.5" aria-hidden="true" />}
            onClick={() => void installAndConnect()}
          >
            {system?.running ? t('下载独立 Magpie') : t('下载并连接 Magpie')}
          </Button>
        ) : !status.running ? (
          <Button
            id="magpieStart"
            variant="primary"
            size="sm"
            disabled={working}
            onClick={() => void startAndConnect()}
          >
            {t('启动 Magpie')}
          </Button>
        ) : null}

        {status?.installed && (
          <Button
            id="magpieUpgrade"
            variant="default"
            size="sm"
            disabled={working}
            icon={<RefreshCw className="size-3.5" aria-hidden="true" />}
            onClick={() => void run(() => bridge!.upgrade())}
          >
            {t('检查更新')}
          </Button>
        )}

        {status?.installed && (
          <Button
            id="magpieRefresh"
            variant="default"
            size="sm"
            disabled={working}
            onClick={() => void run(() => bridge!.refresh())}
          >
            {t('刷新订阅')}
          </Button>
        )}

        {status?.running && (
          <Button
            id="magpieOpen"
            variant="default"
            size="sm"
            disabled={working}
            icon={<ExternalLink className="size-3.5" aria-hidden="true" />}
            onClick={() => void run(() => bridge!.open(), false)}
          >
            {t('打开 Magpie 管理')}
          </Button>
        )}

        {status?.running && (
          <Button
            id="magpieStop"
            variant="quiet"
            size="sm"
            disabled={working}
            onClick={() => void run(() => bridge!.stop())}
          >
            {t('停止')}
          </Button>
        )}
      </div>

      {status?.running && (
        <div id="magpieProviders" className="grid gap-1 border-t border-line pt-2">
          <p className="text-[11px] font-medium text-fg-2">{t('Magpie 支持的 Provider')}</p>
          {providerRows(status).map(provider => (
            <div key={provider.id} className="flex flex-wrap items-center gap-2 rounded border border-line px-2 py-1">
              <span className="text-xs text-fg">{provider.name}</span>
              {provider.signedIn && <span className="text-[10.5px] text-ok">{t('已连接')}</span>}
              <Button
                id={provider.id === 'qoder-cn' ? 'magpieLogin' : `magpieLogin-${provider.id}`}
                variant="quiet"
                size="sm"
                className="ml-auto"
                disabled={working}
                onClick={() => void run(() => bridge!.login(provider.id))}
              >
                {provider.signedIn ? t('重新登录') : t('连接')}
              </Button>
            </div>
          ))}
          <p className="text-[11px] leading-relaxed text-fg-3">
            {t('ChatGPT、Claude、Copilot 和 API Key 服务请在 Magpie 管理页添加。')}
          </p>
        </div>
      )}

      {!status?.installed && (
        <p className="text-[11px] leading-relaxed text-fg-3">
          {t('安装包默认不包含 Magpie。首次使用会下载约 100 MB 的 CLI，登录 Qoder CN 时再下载插件运行时；都放在 CutBot 自己的数据目录。')}
        </p>
      )}
    </section>
  );
}
