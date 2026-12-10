import { useEffect, useMemo, useRef, useState } from 'react';
import { Bot, Check, ChevronRight, Copy, Cpu, Palette, Plug, Plus, RefreshCw, Sliders, Trash2 } from '@/components/icons';
import { Button, IconButton } from '@/components/ui/Button';
import { Notice } from '@/components/ui/feedback';
import { PageHeader } from '@/components/PageHeader';
import { Segmented, Switch } from '@/components/ui/surfaces';
import { cn } from '@/lib/cn';
import { useLocale, t } from '@/lib/i18n';
import { goTo } from '@/lib/router';
import type { ProviderStatus } from '@/lib/types';
import { useApp, useLocked } from '@/store/app';
import { usePrefs } from '@/store/prefs';
import { useRoughCut } from '@/store/roughcut';
import { useSettings } from '@/store/settings';
import { ACCENTS, useTheme } from '@/store/theme';
import { confirmAction, toast } from '@/store/ui';
import { HealthList } from './HealthList';
import { MagpiePanel } from './MagpiePanel';
import { ModelConsole } from './ModelConsole';
import { ServiceDialog } from './ServiceDialog';
import { changeServices } from './servicesApi';
import { mcpConfigText, serviceItems, type ServiceItem } from './servicesModel';

type SectionId = 'appearance' | 'workflow' | 'providers' | 'codex' | 'engines';

const SECTIONS: { id: SectionId; label: string; icon: typeof Palette }[] = [
  { id: 'appearance', icon: Palette, label: '外观' },
  { id: 'workflow', icon: Sliders, label: '工作流' },
  { id: 'providers', icon: Bot, label: '模型服务' },
  { id: 'codex', icon: Plug, label: '外部协作' },
  { id: 'engines', icon: Cpu, label: '引擎与工具' },
];

const SECTION_KEY = 'cutbot.settings.section';

/** Tokens already acted on, so a remount does not replay an old intent. */
let consumedCodexToken = 0;
let consumedEnginesToken = 0;
let consumedConsoleToken = 0;

function hostOf(url?: string): string {
  if (!url) return '';
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}

function modelLines(item: ServiceItem, byId: Map<string, ProviderStatus>): string[] {
  const lines: string[] = [];
  const imageModel = item.ids.map(id => byId.get(id)?.image_generation_model).find(Boolean);
  if (imageModel) lines.push(`${t('生图 · ')}${imageModel}`);
  for (const id of item.ids) {
    const provider = byId.get(id);
    if (!provider) continue;
    if (provider.image_generation_model) continue;
    lines.push(
      !provider.configured
        ? t('缺少密钥')
        : !provider.default_model
          ? t('请添加模型')
          : `${provider.id === 'opencode-go-chat' ? 'DeepSeek V4.1 Flash' : provider.display_name || provider.default_model}${provider.capabilities.vision ? t(' · 可看图') : t(' · 文字')}`,
    );
  }
  return lines;
}

/** One settings row: what it is on the left, the control on the right. */
function Row({
  title,
  description,
  children,
}: {
  title: string;
  description?: React.ReactNode;
  children?: React.ReactNode;
}) {
  return (
    <div className="settings-row flex flex-wrap items-start gap-x-6 gap-y-2 border-b border-line px-5 py-4 last:border-b-0">
      <div className="min-w-0 flex-1">
        <p className="text-[13px] text-fg">{title}</p>
        {description && <div className="mt-1 grid gap-1 text-xs leading-relaxed text-fg-3">{description}</div>}
      </div>
      {children && <div className="flex flex-none items-center gap-2">{children}</div>}
    </div>
  );
}

export function SettingsPage() {
  const locale = useLocale(state => state.locale);
  const catalog = useApp(state => state.catalog);
  const project = useApp(state => state.data?.project);
  const locked = useLocked();
  const autoReview = usePrefs(state => state.autoReview);
  const theme = useTheme(state => state.theme);
  const accent = useTheme(state => state.accent);
  const codexToken = useSettings(state => state.codexOpenToken);
  const consoleToken = useSettings(state => state.consoleOpenToken);
  const enginesToken = useSettings(state => state.enginesFocusToken);
  const intentOpen = useSettings(state => state.serviceDialogOpen);

  const [section, setSection] = useState<SectionId>(() => {
    try {
      const stored = localStorage.getItem(SECTION_KEY) as SectionId | null;
      return SECTIONS.some(item => item.id === stored) ? (stored as SectionId) : 'providers';
    } catch {
      return 'providers';
    }
  });
  const [codexOpen, setCodexOpen] = useState(false);
  const [dialog, setDialog] = useState<{ open: boolean; editing: ServiceItem | null }>({
    open: false,
    editing: null,
  });
  const codexRef = useRef<HTMLDetailsElement>(null);
  const enginesRef = useRef<HTMLHeadingElement>(null);
  const mcpRef = useRef<HTMLTextAreaElement>(null);

  const { items } = useMemo(
    () => (catalog ? serviceItems(catalog) : { items: [] as ServiceItem[] }),
    [catalog],
  );
  const byId = useMemo(
    () => new Map((catalog?.providers ?? []).map(provider => [provider.id, provider])),
    [catalog],
  );
  const active = items.filter(item => !item.disabled);
  const removed = items.filter(item => item.disabled);
  const editable = !!catalog?.editable;
  const mcpText = useMemo(() => mcpConfigText(catalog), [catalog]);

  function show(next: SectionId) {
    setSection(next);
    try {
      localStorage.setItem(SECTION_KEY, next);
    } catch {
      /* Private mode: the choice lasts for this session only. */
    }
  }

  useEffect(() => {
    if (codexToken === consumedCodexToken) return;
    consumedCodexToken = codexToken;
    show('codex');
    setCodexOpen(true);
    codexRef.current?.scrollIntoView();
  }, [codexToken]);

  useEffect(() => {
    if (enginesToken === consumedEnginesToken) return;
    consumedEnginesToken = enginesToken;
    show('engines');
    enginesRef.current?.focus();
  }, [enginesToken]);

  useEffect(() => {
    if (consoleToken === consumedConsoleToken) return;
    consumedConsoleToken = consoleToken;
    show('providers');
  }, [consoleToken]);

  // Another page asked for the add-service dialog.
  useEffect(() => {
    if (!intentOpen) return;
    show('providers');
    setDialog(current => (current.open ? current : { open: true, editing: null }));
  }, [intentOpen]);

  function closeDialog(next: boolean) {
    setDialog(current => ({ ...current, open: next }));
    if (!next) useSettings.getState().closeServiceDialog();
  }

  function openAdd() {
    setDialog({ open: true, editing: null });
    useSettings.getState().openServiceDialog();
  }

  function openEdit(item: ServiceItem) {
    setDialog({ open: true, editing: item });
  }

  async function remove(item: ServiceItem) {
    const message = item.magpie
      ? t('从可用服务中移除这个 Magpie 提供方。Magpie 里的登录、模型和用量不会被修改。')
      : item.imported
        ? t('从可用服务中移除。启动环境和外部配置文件会保留。')
        : t('会删除这个服务、模型和在此保存的密钥。已生成的方案与成片会保留。');
    if (!(await confirmAction(`${t('删除 ')}${item.name}`, message, t('删除'), true))) return;
    await changeServices(
      item.imported
        ? { action: 'toggle_imported', id: item.id, enabled: false }
        : { action: 'remove', id: item.id },
      false,
    );
  }

  async function restore(item: ServiceItem) {
    await changeServices({ action: 'toggle_imported', id: item.id, enabled: true }, false);
  }

  async function copyMcp() {
    try {
      await navigator.clipboard.writeText(mcpText);
      toast('已复制 Codex 配置');
    } catch {
      mcpRef.current?.select();
      toast('请复制选中的配置');
    }
  }

  /** Back to the studio; a cut that was paused for settings reopens where it stopped. */
  function returnToEditor() {
    const rough = useRoughCut.getState();
    const resume = rough.resumeProjectId;
    goTo('studio');
    if (project && resume === project.id) rough.openDialog({ fresh: true, review: rough.review, brief: rough.request?.brief });
  }

  const showReturn =
    !!project && (project.status === 'ready' || (project.status === 'draft' && project.preset_id === 'blank'));

  function serviceRow(item: ServiceItem) {
    const lines = modelLines(item, byId);
    return (
      <div key={item.id} className="service-row flex flex-wrap items-start gap-4 px-5 py-4">
        <div className="min-w-0 flex-1">
          <p className="flex flex-wrap items-baseline gap-x-1.5">
            <strong className="text-[13px] font-medium text-fg">{item.name}</strong>
            <small className="text-[11px] text-fg-3">
              {item.magpie
                ? ` · ${t('本机 Magpie')}`
                : item.imported
                  ? t(' · 来自启动配置')
                  : ` · ${hostOf(item.url)}`}
            </small>
          </p>
          {!item.disabled && (
            <div className="service-models mt-1.5">
              {lines.slice(0, 2).map((line, index) => (
                <p key={index} className="text-[11.5px] text-fg-3">{line}</p>
              ))}
              {lines.length > 2 && (
                <details className="mt-1">
                  <summary className="w-fit cursor-pointer text-[11px] text-fg-3 select-none hover:text-fg-2">
                    {t('可选模型')} · {lines.length}
                  </summary>
                  <div className="mt-1 grid gap-0.5 border-l border-line pl-3">
                    {lines.slice(2).map((line, index) => (
                      <p key={index} className="text-[11px] text-fg-3">{line}</p>
                    ))}
                  </div>
                </details>
              )}
            </div>
          )}
        </div>
        {editable &&
          (item.disabled ? (
            <Button variant="default" size="sm" onClick={() => void restore(item)}>
              {t('恢复')}
            </Button>
          ) : (
            <div className="flex flex-none items-center gap-1">
              {item.editableModels !== false && (
                <Button variant="default" size="sm" onClick={() => openEdit(item)}>
                  {t('管理模型')}
                </Button>
              )}
              <IconButton
                label={t(item.magpie ? '从可用服务中移除 Magpie 提供方' : '删除服务')}
                onClick={() => void remove(item)}
              >
                <Trash2 className="size-4" aria-hidden="true" />
              </IconButton>
            </div>
          ))}
      </div>
    );
  }

  return (
    <section id="settingsPage" aria-label={t('偏好设置')} className="page-shell settings-shell">
      <PageHeader
        title={t('偏好设置')}
        actions={
          <>
            <Button id="refreshSettings" variant="default" disabled={locked}
              icon={<RefreshCw className="size-3.5" aria-hidden="true" />}
              onClick={() => void useApp.getState().refreshSettings()}>
              {t('刷新状态')}
            </Button>
            <Button id="returnToEditor" variant="primary" hidden={!showReturn} onClick={returnToEditor}>
              {t('返回剪辑')}
            </Button>
          </>
        }
      />
      <div className="settings-layout">
      <nav className="settings-nav flex w-full flex-none flex-col gap-1" aria-label={t('偏好设置')}>
        <div role="tablist" aria-orientation="vertical" className="grid gap-1">
          {SECTIONS.map(item => (
            <button
              key={item.id}
              type="button"
              role="tab"
              id={`${item.id}Tab`}
              aria-selected={section === item.id}
              aria-controls={`${item.id}Section`}
              onClick={() => show(item.id)}
              className={cn(
                'flex h-[var(--control-lg)] items-center gap-2.5 rounded-md px-3 text-left text-[13px]',
                section === item.id ? 'bg-accent-soft text-accent font-medium' : 'text-fg-2 hover:bg-hover hover:text-fg',
              )}
            >
              <item.icon size={17} active={section === item.id} />
              {t(item.label)}
            </button>
          ))}
        </div>
      </nav>

      <div className="settings-content min-w-0 flex-1">
        <Notice slot="settingsStatus" className="mb-3" />

        {section === 'appearance' && (
          <section id="appearanceSection" role="tabpanel" aria-labelledby="appearanceTab" className="grid gap-3">
            <h2 className="text-[15px] font-semibold text-fg">{t('外观')}</h2>
            <div className="surface overflow-hidden">
              <Row title={t('界面主题')} description={t('深色适合剪辑，浅色适合明亮环境。')}>
                <Segmented
                  aria-label={t('界面主题')}
                  value={theme}
                  onChange={next => useTheme.getState().setTheme(next)}
                  options={[
                    { value: 'dark', label: t('深色') },
                    { value: 'light', label: t('浅色') },
                  ]}
                />
              </Row>
              <Row title={t('主题色')} description={t('用于选中项、链接和主要按钮。')}>
                <div className="flex items-center gap-1.5" role="radiogroup" aria-label={t('主题色')}>
                  {ACCENTS.map(item => (
                    <button
                      key={item.id}
                      type="button"
                      role="radio"
                      data-accent={item.id}
                      aria-checked={accent === item.id}
                      aria-label={t(item.label)}
                      title={t(item.label)}
                      onClick={() => useTheme.getState().setAccent(item.id)}
                      className="grid size-[var(--control-sm)] place-items-center rounded-full bg-accent text-on-accent"
                    >
                      {accent === item.id && <Check size={17} weight="bold" />}
                    </button>
                  ))}
                </div>
              </Row>
              <Row title={t('界面语言')}>
                <Segmented
                  aria-label={t('界面语言')}
                  value={locale}
                  onChange={next => useLocale.getState().setLocale(next)}
                  options={[
                    { value: 'zh', label: '中文' },
                    { value: 'en', label: 'English' },
                  ]}
                />
              </Row>
            </div>
          </section>
        )}

        {section === 'workflow' && (
          <section id="workflowSection" role="tabpanel" aria-labelledby="workflowTab" className="grid gap-3">
            <h2 className="text-[15px] font-semibold text-fg">{t('工作流')}</h2>
            <div className="surface overflow-hidden">
              <Row
                title={t('粗剪完成后自动审片')}
                description={
                  <>
                    <p>{t('导出完成后自动做一次审片：本机检查，再让所选模型看一遍抽帧（调用一次，可能产生费用）。只出报告，不会改动工程。')}</p>
                    <p>{t('用对话栏里选中的模型；没有能看图的模型时只做本机检查。')}</p>
                  </>
                }
              >
                <Switch
                  id="autoReview"
                  checked={autoReview}
                  onCheckedChange={value => usePrefs.getState().setAutoReview(value)}
                  label={t('粗剪完成后自动审片')}
                />
              </Row>
            </div>
          </section>
        )}

        {section === 'providers' && (
          <section id="providersSection" role="tabpanel" aria-labelledby="providersTab" className="grid gap-3">
            <div className="flex items-center gap-2">
              <h2 className="text-[15px] font-semibold text-fg">{t('模型服务')}</h2>
              <Button
                id="addService"
                variant="primary"
                size="sm"
                className="ml-auto"
                hidden={!!catalog && !editable}
                disabled={locked || !catalog}
                icon={<Plus className="size-3.5" aria-hidden="true" />}
                onClick={openAdd}
              >
                {t('添加服务')}
              </Button>
            </div>
            <MagpiePanel />
            <p id="serviceHint" className="text-xs leading-relaxed text-fg-3">
              {catalog
                ? editable
                  ? t('保存和切换模型都不会发起模型请求；刷新状态只重新读取本机 Magpie 的模型目录。')
                  : t('请在 CutBot 桌面版管理服务，或配置 providers.toml。')
                : t('在这里管理服务和模型。保存设置不会调用模型。')}
            </p>
            {catalog?.magpie?.available && (
              <p id="magpieHint" className="text-xs text-fg-3">
                {`${t('已连接本机 Magpie')}${catalog.magpie.version ? ` ${catalog.magpie.version}` : ''} · ${catalog.magpie.groups.length} ${t('个提供方')}`}
              </p>
            )}

            <div className="surface overflow-hidden">
              <div id="providerList" className="flex flex-col divide-y divide-line">
                {active.map(serviceRow)}
                {!active.length && (
                  <p className="px-4 py-8 text-center text-xs text-fg-3">
                    {t('还没有模型服务，添加后即可在工程里选模型。')}
                  </p>
                )}
                {removed.length > 0 && (
                  <details className="group">
                    <summary className="flex cursor-pointer list-none items-center gap-2 px-4 py-2 text-[13px] text-fg select-none [&::-webkit-details-marker]:hidden">
                      <span>{t('已移除的外部配置')}</span>
                      <ChevronRight
                        className="size-4 text-fg-3 transition-transform group-open:rotate-90"
                        aria-hidden="true"
                      />
                    </summary>
                    <div className="divide-y divide-line border-t border-line bg-inset">
                      {removed.map(serviceRow)}
                    </div>
                  </details>
                )}
              </div>
              <ModelConsole />
            </div>
          </section>
        )}

        {section === 'codex' && (
          <section id="codexSection" role="tabpanel" aria-labelledby="codexTab" className="grid gap-3">
            <h2 className="text-[15px] font-semibold text-fg">{t('外部协作')}</h2>
            <details
              id="codexSetup"
              ref={codexRef}
              open={codexOpen}
              onToggle={event => setCodexOpen(event.currentTarget.open)}
              className="group surface overflow-hidden"
            >
              <summary className="flex cursor-pointer list-none items-center gap-2 px-4 py-2.5 text-[13px] text-fg select-none [&::-webkit-details-marker]:hidden">
                <Plug className="size-4 text-fg-3" aria-hidden="true" />
                <span>{t('连接 Codex')}</span>
                <ChevronRight
                  className="ml-auto size-4 text-fg-3 transition-transform group-open:rotate-90"
                  aria-hidden="true"
                />
              </summary>
              <div className="grid gap-3 border-t border-line bg-inset px-4 py-3">
                <p className="text-xs leading-relaxed text-fg-2">
                  {t('在 Codex 的配置文件中加入下面这段，然后重新启动 Codex。只连接你信任的客户端，它能读写本机工程。Codex 使用自己的账号。')}
                </p>
                <textarea
                  id="mcpConfig"
                  ref={mcpRef}
                  rows={6}
                  readOnly
                  aria-label={t('Codex 配置')}
                  value={mcpText}
                  className="font-mono text-xs"
                />
                <p className="text-xs leading-relaxed text-fg-2">
                  {t('回到工程，打开「协作与记录」，点「交给 Codex」。准备好任务后，把任务说明发给 Codex，等它提交方案，再回 CutBot 确认。')}
                </p>
                <div className="flex justify-end">
                  <Button
                    id="copyMcpConfig"
                    variant="default"
                    size="sm"
                    icon={<Copy className="size-3.5" aria-hidden="true" />}
                    onClick={() => void copyMcp()}
                  >
                    {t('复制配置')}
                  </Button>
                </div>
              </div>
            </details>
          </section>
        )}

        {section === 'engines' && (
          <section id="enginesSection" role="tabpanel" aria-labelledby="enginesTab" className="grid gap-3">
            <h2 ref={enginesRef} tabIndex={-1} className="text-[15px] font-semibold text-fg">
              {t('引擎与工具')}
            </h2>
            <p className="text-xs leading-relaxed text-fg-3">
              {t('从对应官网下载页选择独立安装包。安装或更新后请重新打开 CutBot。')}
            </p>
            <ul className="grid gap-1 text-[11px] leading-relaxed text-fg-3">
              <li>
                <strong className="font-medium text-fg-2">Linux</strong> 选择 deb、rpm，或解压 tarball 并运行其中的{' '}
                <code>install.sh</code>{t('，以安装可从宿主机调用的 CLI。')}
              </li>
              <li>
                <strong className="font-medium text-fg-2">Windows</strong> {t('选择适合本机架构的 MSI，CLI 随安装包提供。')}
              </li>
              <li>
                <strong className="font-medium text-fg-2">macOS</strong>{t(' 选择 ')}<span lang="en">Command-line tool</span>{' '}
                ZIP，将 CLI 放到 <code>~/.local/bin</code>{t(' 或 ')}<code>PATH</code> {t('中。')}
              </li>
            </ul>
            <div className="surface overflow-hidden">
              <HealthList />
            </div>
          </section>
        )}

        <ServiceDialog open={dialog.open} editing={dialog.editing} onOpenChange={closeDialog} />
      </div>
      </div>
    </section>
  );
}
