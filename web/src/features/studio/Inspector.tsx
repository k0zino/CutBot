import { useEffect, useMemo, useState } from 'react';
import { Bot, Download, ExternalLink, Film, HelpCircle, Layers, MapPin, RefreshCw, RotateCcw, Sparkles } from '@/components/icons';
import { Button, IconButton } from '@/components/ui/Button';
import { Notice } from '@/components/ui/feedback';
import { Collapse, Switch } from '@/components/ui/surfaces';
import { Tooltip } from '@/components/ui/Tooltip';
import { api, errorMessage, post, projectUrl } from '@/lib/api';
import { dateFormat, secondsFromTicks } from '@/lib/format';
import { goTo } from '@/lib/router';
import type { Operation, Project, RevisionView } from '@/lib/types';
import { reloadAfterWrite, showWriteError, useApp, useLocked } from '@/store/app';
import { useDesk } from '@/store/desk';
import { useLive } from '@/store/live';
import { useRoughCut } from '@/store/roughcut';
import { useSettings } from '@/store/settings';
import { confirmAction, toast } from '@/store/ui';
import { t } from '@/lib/i18n';

/** Stable empty list: a fresh [] in a selector would re-render forever. */
const NO_ITEMS: never[] = [];

const ACTOR_NAMES: Record<string, string> = { human: '人工', system: '系统', ai: 'Agent · MCP' };
const ENGINES = [
  { engine: 'filmcraft', brand: 'FilmCraft', extension: '.fcproj', icon: Film },
  { engine: 'effectcraft', brand: 'EffectCraft', extension: '.ecproj', icon: Layers },
] as const;

function operationName(operation: Operation): string {
  if (operation.kind === 'project.rough_cut') {
    return operation.payload?.planner?.kind === 'provider' ? t('模型 · API') : t('外部 Agent');
  }
  return t(ACTOR_NAMES[operation.actor] ?? operation.actor);
}

export function Inspector() {
  const project = useApp(state => state.data?.project);
  const operations = useApp(state => state.data?.operations ?? NO_ITEMS);
  const liveFilmcraft = useApp(state => state.data?.live_filmcraft);
  const following = useApp(state => state.following);
  const locked = useLocked();
  const [actor, setActor] = useState<'all' | 'ai' | 'human'>('all');
  const [revisions, setRevisions] = useState<RevisionView[] | null>(null);

  const ready = project?.status === 'ready';

  useEffect(() => {
    let cancelled = false;
    if (!project || !ready) {
      setRevisions(null);
      return;
    }
    api<RevisionView[]>(projectUrl(project, 'history'))
      .then(list => {
        if (!cancelled) setRevisions(list);
      })
      .catch((error: unknown) => {
        if (!cancelled) setRevisions([]);
        useApp.getState().notice('projectActionStatus', `${t('读取版本失败：')}${errorMessage(error)}`, true);
      });
    return () => {
      cancelled = true;
    };
  }, [project, ready]);

  // The log is a revision history, not a feed: one entry per committed version,
  // expandable to the operations, warnings and diffs it carries.
  const groups = useMemo(() => {
    const filtered = operations.filter(operation => actor === 'all' || operation.actor === actor);
    const byRevision = new Map<number, Operation[]>();
    for (const operation of filtered) {
      const list = byRevision.get(operation.revision);
      if (list) list.push(operation);
      else byRevision.set(operation.revision, [operation]);
    }
    return [...byRevision.entries()].sort((a, b) => b[0] - a[0]);
  }, [operations, actor]);

  async function rollback(view: RevisionView) {
    if (!project) return;
    const confirmed = await confirmAction(
      t('回退版本'),
      `${t('把「')}${project.name}${t('」恢复成 R')}${view.revision}${t(' 的文件和清单，并生成新版本。回退前请保存并关闭 FilmCraft 与 EffectCraft 中的此工程。')}`,
      `${t('回退到 R')}${view.revision}`,
    );
    if (!confirmed) return;
    const app = useApp.getState();
    await app.work(async () => {
      app.notice('projectActionStatus', `${t('正在核对指纹并恢复 R')}${view.revision}…`);
      try {
        const updated = await post<{ revision: number }>(projectUrl(project, 'rollback'), {
          expected_revision: project.revision,
          to_revision: view.revision,
          confirm_native_closed: true,
        });
        await reloadAfterWrite(project.id, 'projectActionStatus', `${t('已回退到 R')}${view.revision}${t('，现为 R')}${updated.revision}`);
      } catch (error) {
        app.notice('projectActionStatus', errorMessage(error), true);
      }
    });
  }


  async function open(engine: string, brand: string) {
    if (!project) return;
    const app = useApp.getState();
    await app.work(async () => {
      app.notice('studioStatus');
      try {
        await post(projectUrl(project, `open/${engine}`));
        toast(`${t('已请求 ')}${brand}${t(' 打开此工程')}`);
      } catch (error) {
        app.notice('studioStatus', errorMessage(error), true);
      }
    });
  }

  async function syncEffect() {
    if (!project) return;
    const confirmed = await confirmAction(
      t('同步动效'),
      `${t('用「')}${project.name}」R${project.revision}${t(' 中保存的动效重新渲染。请先保存并关闭 FilmCraft 和 EffectCraft 中的此工程。')}`,
      t('开始同步'),
    );
    if (!confirmed) return;
    const app = useApp.getState();
    await app.work(async () => {
      app.notice('studioStatus', t('正在重渲动效并验收成片，请等待完成。'));
      try {
        const updated = await post<{ revision: number }>(projectUrl(project, 'sync/effectcraft'), {
          expected_revision: project.revision,
        });
        await reloadAfterWrite(project.id, 'studioStatus', `${t('已同步至 R')}${updated.revision}${t('，旧媒体已保留')}`);
      } catch (error) {
        await showWriteError('studioStatus', error, project);
      }
    });
  }

  function locateMarker(operation: Operation, marker: { id: number | string; start: number }) {
    const session = useLive.getState().session;
    if (
      session &&
      (operation.revision > session.status.base_revision ||
        !session.sequence?.markers?.some(pin => pin.id === marker.id && pin.start === marker.start))
    ) {
      useLive.getState().stop(t('当前会话副本不含这条已提交的标记，已切到导出 MP4。'), false, false);
    }
    useDesk.getState().setPendingMarker(marker);
    useDesk.getState().setEngine('filmcraft');
    document.getElementById('timeline')?.scrollIntoView({ block: 'nearest' });
  }

  return (
    <aside id="projectInspector" className="inspector flex min-h-0 min-w-0 flex-col overflow-auto border-l border-line bg-panel">
      <div className="flex h-[28px] flex-none items-center gap-0.5 border-b border-line px-1.5" role="toolbar" aria-label={t('外部协作')}>
        <IconButton
          id="externalCut"
          label={t('交给 Codex')}
          hint={t('把剪辑任务交给已连接的 Codex')}
          size="sm"
          tone="ai"
          data-lock
          disabled={locked || !ready}
          onClick={() => useRoughCut.getState().openDialog({ external: true })}
        >
          <Bot className="size-3.5" aria-hidden="true" />
        </IconButton>
        <IconButton
          id="openCodexSetup"
          label={t('连接说明')}
          hint={t('如何把 CutBot MCP 接入 Codex')}
          size="sm"
          onClick={() => {
            goTo('settings');
            useSettings.getState().openCodexSetup();
          }}
        >
          <HelpCircle className="size-3.5" aria-hidden="true" />
        </IconButton>
      </div>

      <Collapse
        id="activitySection"
        title={t('协作记录')}
        meta={`${groups.length}${t(' 个版本')}`}
        defaultOpen
        storageKey="inspector.activity"
        className="flex min-h-0 flex-1 flex-col"
        bodyClassName="flex min-h-0 flex-1 flex-col"
      >
        <div className="activity-filters flex flex-none items-center gap-0.5 border-b border-line px-2 py-1" role="group" aria-label={t('筛选操作来源')}>
          <label className="mr-auto flex items-center gap-2 text-[11px] text-fg-3" title={t('只读取当前工程已提交的改动，不调用模型')}>
            {t('自动刷新')}
            <Switch
              id="followChanges"
              checked={following}
              onCheckedChange={next => {
                useApp.getState().setFollowing(next);
                if (!next) useApp.getState().notice('activityHint', t('已暂停自动刷新'));
                else useApp.getState().notice('activityHint');
              }}
            />
          </label>
          {(['all', 'ai', 'human'] as const).map(value => (
            <button
              key={value}
              type="button"
              data-actor={value}
              aria-pressed={actor === value}
              onClick={() => setActor(value)}
              className="tab h-6 rounded-md px-2 text-xs text-fg-3 hover:text-fg aria-pressed:bg-active aria-pressed:text-fg"
            >
              {value === 'all' ? t('全部') : value === 'ai' ? 'Agent' : t('人工')}
            </button>
          ))}
        </div>
        <Notice slot="activityHint" tone="bare" className="border-b border-line px-3 py-1" />
        <div id="operations" className="operations min-h-0 flex-1 overflow-auto">
          {groups.length ? (
            groups.map(([revision, entries], index) => {
              const head = entries[entries.length - 1];
              return (
                <details key={revision} open={index === 0} className="border-b border-line">
                  <summary className="flex cursor-pointer items-center gap-2 px-2.5 py-1.5 text-[11.5px] hover:bg-hover">
                    <code className="text-[10.5px] text-fg-3">R{revision}</code>
                    <strong className={`font-medium ${head.actor === 'ai' ? 'text-ai' : 'text-fg'}`}>
                      {operationName(head)}
                    </strong>
                    <span className="min-w-0 flex-1 truncate text-fg-3">{head.summary}</span>
                    <time dateTime={head.created_at} className="text-[10.5px] whitespace-nowrap text-fg-3">
                      {dateFormat.format(new Date(head.created_at))}
                    </time>
                  </summary>
                  <div className="grid gap-2 px-2.5 pb-2">
                  {entries.map(operation => {
                  const marker = operation.kind === 'timeline.marker.add' ? operation.payload?.result : null;
                  const titleChange = operation.kind === 'effectcraft.title.edit' ? operation.payload?.title_change : null;
                  return (
                    <article
                      key={`${operation.revision}-${operation.kind}-${operation.created_at}`}
                      className="operation grid gap-1 border-l border-line pl-2"
                    >
                      <p className="text-[11.5px] break-words text-fg-2">{operation.summary}</p>
                  {(operation.payload?.receipt?.warnings ?? []).map((warning: string) => (
                    <p key={warning} className="text-xs text-warn">
                      {warning}
                    </p>
                  ))}
                  {titleChange && (
                    <div className="title-diff grid gap-0.5 text-[11px]">
                      <div className="flex gap-2 border-l-2 border-l-danger pl-2">
                        <span className="flex-none text-fg-3">{t('之前')}</span>
                        <del className="min-w-0 break-words">{titleChange.before}</del>
                      </div>
                      <div className="flex gap-2 border-l-2 border-l-ok pl-2">
                        <span className="flex-none text-fg-3">{t('之后')}</span>
                        <ins className="min-w-0 break-words text-ok no-underline">{titleChange.after}</ins>
                      </div>
                    </div>
                  )}
                  {titleChange && (
                    <Button
                      variant="quiet"
                      size="sm"
                      className="justify-self-start"
                      icon={<Sparkles className="size-3.5" aria-hidden="true" />}
                      onClick={() => {
                        useDesk.getState().setEngine('effectcraft');
                        document.getElementById('effectDesk')?.scrollIntoView({ block: 'nearest' });
                      }}
                    >
                      {t('查看当前合成')}
                    </Button>
                  )}
                  {marker && Number.isSafeInteger(marker.start) && marker.start >= 0 && (
                    <Button
                      variant="quiet"
                      size="sm"
                      className="justify-self-start"
                      icon={<MapPin className="size-3.5" aria-hidden="true" />}
                      onClick={() => locateMarker(operation, marker)}
                    >
                      定位 {secondsFromTicks(marker.start)}s
                    </Button>
                  )}
                </article>
              );
                  })}
                  </div>
                </details>
              );
            })
          ) : (
            <p className="px-3 py-3 text-[11.5px] text-fg-3">{actor === 'ai' ? t('尚无 Agent 提交。') : t('暂无此类改动。')}</p>
          )}
        </div>
      </Collapse>

      <Collapse
        id="nativeFilesSection"
        title={t('原生工程')}
        meta="FilmCraft · EffectCraft"
        defaultOpen={false}
        storageKey="inspector.native"
        className="flex-none"
      >
        <div id="nativeProjects" className="native-projects">
          {ENGINES.map(({ engine, brand, extension, icon: Icon }) => {
            const artifact = project?.native?.[engine as 'filmcraft' | 'effectcraft'];
            const filename = artifact?.path.split(/[\\/]/).pop();
            return (
              <article key={engine} className="native-card border-b border-line px-3 py-2 last:border-b-0">
                <div className="flex items-center gap-2">
                  <Icon className="size-4 flex-none text-fg-3" aria-hidden="true" />
                  <div className="min-w-0 flex-1">
                    <h3 className="text-xs font-semibold break-words">{brand}</h3>
                    <code className="block truncate text-[10px] text-fg-3" title={artifact?.path || t('未生成')}>
                      {filename || t('未生成')}
                    </code>
                  </div>
                  {artifact && (
                    <div className="flex flex-none items-center gap-0.5">
                      <IconButton
                        label={engine === 'filmcraft' && liveFilmcraft ? t('打开原件') : `${t('用 ')}${brand}${t(' 打开')}`}
                        hint={
                          engine === 'filmcraft' && liveFilmcraft ? t('打开已保存原件（不与监视器联动）') : `${t('用 ')}${brand}${t(' 打开')}`
                        }
                        size="sm"
                        onClick={() => void open(engine, brand)}
                      >
                        <ExternalLink className="size-3.5" aria-hidden="true" />
                      </IconButton>
                      <Tooltip label={`${t('下载 ')}${extension}${t(' 工程')}`}>
                        <a
                          href={projectUrl(project as Project, `artifact/${engine}`)}
                          download={filename}
                          aria-label={`${t('下载 ')}${extension}${t(' 工程')}`}
                          className="flex size-7 items-center justify-center rounded-md text-fg-3 hover:bg-hover hover:text-fg"
                        >
                          <Download className="size-3.5" />
                        </a>
                      </Tooltip>
                    </div>
                  )}
                </div>
                {artifact && engine === 'effectcraft' && (
                  <div className="native-bottom mt-1 pl-6">
                    {project?.artifacts.some(file => file.role === 'effectcraft_highlight') && (
                      <p className="text-[11px] text-fg-3">{t('另含 CutBot Highlight 合成')}</p>
                    )}
                    <IconButton
                      label={t('同步动效')}
                      hint={t('用已保存的动效重新渲染并验收')}
                      size="sm"
                      onClick={() => void syncEffect()}
                    >
                      <RefreshCw className="size-3.5" aria-hidden="true" />
                    </IconButton>
                  </div>
                )}
              </article>
            );
          })}
        </div>
        <details id="projectNotes" hidden={!project?.brief.trim()} className="border-t border-line px-3 py-2">
          <summary className="cursor-pointer text-xs text-fg">{t('工程备注')}</summary>
          <p id="projectBriefText" className="mt-1.5 max-h-28 overflow-auto text-xs whitespace-pre-wrap break-words text-fg-2">
            {project?.brief}
          </p>
        </details>
      </Collapse>

      <Collapse
        id="historySection"
        title={t('版本与工程')}
        meta={`${revisions?.length ?? 0}${t(' 个版本')}`}
        defaultOpen={false}
        storageKey="inspector.history"
        className="flex-none"
      >
        <p className="px-3 py-2 text-[11px] leading-relaxed text-fg-3">
          {t('回退会用历史备份生成一个新版本，并逐个核对文件指纹；被原生编辑器改过的文件不会被覆盖。回退前请保存并关闭原生工程。')}
        </p>
        <div id="revisionList" className="revision-list grid gap-1.5 px-3 pb-2">
          {(revisions ?? []).slice().reverse().map(view => (
            <div key={view.revision} className="revision-row grid grid-cols-[auto_1fr_auto] items-center gap-2">
              <code className="revision-chip text-[11px] text-fg-3">R{view.revision}</code>
              <span className="revision-summary min-w-0 text-xs break-words text-fg-2">{view.summary}</span>
              {view.restorable ? (
                <IconButton
                  label={`${t('回到 R')}${view.revision}`}
                  hint={`${t('回退到 R')}${view.revision}`}
                  size="sm"
                  onClick={() => void rollback(view)}
                >
                  <RotateCcw className="size-3.5" aria-hidden="true" />
                </IconButton>
              ) : (
                <span className="revision-why text-[11px] whitespace-nowrap text-fg-3">{view.reason || t('不可回退')}</span>
              )}
            </div>
          ))}
        </div>

        <Notice slot="projectActionStatus" className="mx-3 mb-3" />
      </Collapse>
    </aside>
  );
}
