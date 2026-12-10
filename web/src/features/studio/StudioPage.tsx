import { useEffect, useMemo, useRef, useState } from 'react';
import { ArrowUpRight, FileVideo, FolderOpen, MapPin, Mic, RefreshCw, Scissors } from '@/components/icons';
import { EngineNotice } from '@/components/EngineNotice';
import { Button, IconButton } from '@/components/ui/Button';
import { Notice } from '@/components/ui/feedback';
import { Tooltip } from '@/components/ui/Tooltip';
import { api, errorMessage, post, projectUrl } from '@/lib/api';
import { narrationReviewBus, studioBus } from '@/lib/bus';
import { goTo } from '@/lib/router';
import { reloadAfterWrite, showWriteError, useApp, useLocked } from '@/store/app';
import { useAssistant } from '@/store/assistant';
import { useDesk } from '@/store/desk';
import { useLive } from '@/store/live';
import { taskActive, useRoughCut } from '@/store/roughcut';
import { CutTaskStatus } from '@/features/roughcut/CutTaskStatus';
import { AssistantPanel } from './AssistantPanel';
import { DraftActions, StartWork } from './StartWork';
import { mediaItems } from './binItems';
import { ColumnDivider } from './ColumnDivider';
import { CompositionDesk } from './CompositionDesk';
import { HandoffDialog } from './HandoffDialog';
import { Inspector } from './Inspector';
import { MarkerDialog } from './MarkerDialog';
import { MediaBin } from './MediaBin';
import { Monitor } from './Monitor';
import { NarrationDialog } from './NarrationDialog';
import { exportRevisionOf } from './exportRevision';
import { getPlayer, playheadTicks } from './player';
import { useCovers } from '@/store/covers';
import { confirmAction } from '@/store/ui';
import { Timeline } from './Timeline';
import { t } from '@/lib/i18n';

const VIEWER_MIN = 240;
const DESK_MIN = 190;
const SPLIT = 5;

export function StudioPage() {
  const data = useApp(state => state.data);
  const page = useApp(state => state.page);
  const locked = useLocked();
  const nativeToken = useApp(state => state.nativeToken);
  const preview = useApp(state => state.preview);
  const inspectorOpen = useApp(state => state.inspectorOpen);
  const panels = useApp(state => state.panels);
  const panelOpen = useAssistant(state => state.panelOpen);
  const engine = useDesk(state => state.engine);
  const liveSession = useLive(state => state.session);
  const cutTask = useRoughCut(state => state.task);

  const project = data?.project;
  const ready = project?.status === 'ready';
  const draft = project?.status === 'draft' && project.preset_id === 'blank';
  const workspaceVisible = ready || draft;
  const cutOpen = useRoughCut(state => state.open);
  const filmcraft = !!data?.health.filmcraft?.available;

  const workspace = useRef<HTMLDivElement>(null);
  const [deskHeight, setDeskHeight] = useState<number | null>(null);
  const [markerOpen, setMarkerOpen] = useState(false);
  const [handoffOpen, setHandoffOpen] = useState(false);
  const [narration, setNarration] = useState<{ projectId: string; frame?: number } | null>(null);
  const drag = useRef<{ id: number; start: number; height: number } | null>(null);

  const items = useMemo(
    () => (project ? mediaItems(project, data?.library ?? []) : []),
    [project, data?.library],
  );

  const startVisible = draft && !items.length && !cutOpen && !taskActive(cutTask);
  const showBin = !startVisible && (draft || panels.bin);
  const showViewer = !startVisible && (draft || panels.viewer);
  const showDesk = ready && panels.desk;
  const showNext = draft && !startVisible && !(cutOpen && panelOpen) && !taskActive(cutTask);

  useEffect(() => {
    if (draft && !preview && items.length) {
      useApp.getState().setPreview(items.find(item => item.kind === 'video') ?? items[0]);
    }
  }, [draft, items, preview]);

  // Native view follows the project revision, the engine tab and the live mirror.
  const liveKey = liveSession
    ? `${liveSession.status.session_id}/${liveSession.status.active_sequence}/${liveSession.status.native_revision}`
    : '';
  useEffect(() => {
    void useDesk.getState().load();
  }, [page, project?.id, project?.revision, engine, nativeToken, liveKey]);

  useEffect(() => narrationReviewBus.on(target => {
    if (target.projectId !== project?.id) return;
    getPlayer()?.pause();
    setNarration(target);
  }), [project?.id]);

  const taskRunning = taskActive(cutTask);
  useEffect(() => {
    const id = project?.id;
    if (!id) return;
    let reading = false;
    const refresh = async () => {
      if (reading || document.hidden) return;
      reading = true;
      try { await useRoughCut.getState().loadTask(id); }
      finally { reading = false; }
    };
    void refresh();
    const timer = setInterval(() => void refresh(), taskRunning ? 1000 : 2400);
    return () => clearInterval(timer);
  }, [project?.id, project?.revision, taskRunning]);

  // Follow committed changes made outside this window (Codex, the CLI, native editors).
  useEffect(() => {
    let polling = false;
    const tick = async () => {
      const app = useApp.getState();
      const current = app.data?.project;
      if (
        polling ||
        !current ||
        app.busy ||
        app.pending > 0 ||
        app.page !== 'studio' ||
        document.hidden ||
        document.querySelector('[role="dialog"]') ||
        useDesk.getState().titleEditing
      ) {
        return;
      }
      polling = true;
      try {
        const { revision } = await api<{ revision: number | null }>(projectUrl(current, 'revision'));
        if (revision === null) {
          app.notice('activityHint', t('本机工程有写入，等待提交…'));
          return;
        }
        if (revision !== current.revision) {
          await app.work(async () => {
            await app.loadWorkspace(current.id);
            const fresh = useApp.getState();
            const added = (fresh.data?.operations ?? []).filter(item => item.revision > current.revision);
            const agent = added.findLast(item => item.actor === 'ai');
            fresh.notice('activityHint', agent ? `${t('Agent 已提交 R')}${agent.revision}` : `${t('已读取 R')}${fresh.data?.project?.revision}`);
          });
        } else {
          const hint = app.notices.activityHint?.text ?? '';
          if (hint.includes(t('等待提交')) || hint === t('暂无法跟踪，稍后重试')) app.notice('activityHint');
        }
      } catch {
        useApp.getState().notice('activityHint', t('暂无法跟踪，稍后重试'));
      } finally {
        polling = false;
      }
    };
    const timer = setInterval(() => void tick(), 2200);
    return () => clearInterval(timer);
  }, []);

  const exportRevision = exportRevisionOf(project ?? null, data?.operations ?? []);
  const current = data?.operations?.find(op => op.revision === project?.revision);
  const previousCut = current?.kind === 'project.rough_cut' && current.payload?.planner?.kind === 'manual'
    ? current.payload.parent?.revision as number | undefined : undefined;

  async function undoLocalCut() {
    if (!project || previousCut === undefined) return;
    const accepted = await confirmAction(
      t('撤销局部修改'),
      t('恢复修改前的原生工程和成片，并记为新版本。请先保存并关闭 FilmCraft 工程。'),
      t('已关闭原件，撤销'),
    );
    if (!accepted) return;
    await useApp.getState().work(async () => {
      try {
        await post(projectUrl(project, 'rollback'), {
          expected_revision: project.revision,
          to_revision: previousCut,
          confirm_native_closed: true,
        });
        await reloadAfterWrite(project.id, 'studioStatus', t('局部修改已撤销。'));
      } catch (error) {
        await showWriteError('studioStatus', error, project);
      }
    });
  }

  function openCovers() {
    if (!project || project.status !== 'ready') return;
    getPlayer()?.pause();
    const ticks = playheadTicks();
    const end = BigInt(project.duration_ticks);
    useCovers.getState().open({
      projectId: project.id,
      projectName: project.name,
      revision: project.revision,
      exportRevision,
      ticks: ticks === null ? null : Number(ticks < end ? ticks : end),
    });
  }

  async function reloadNative() {
    if (!project) return;
    const app = useApp.getState();
    await app.work(async () => {
      try {
        await app.loadWorkspace(project.id, { reloadNative: true });
      } catch (error) {
        app.notice('nativeStatus', errorMessage(error), true);
      }
    });
    await useDesk.getState().reload();
  }

  // The title-bar menu drives the dialogs this page owns.
  useEffect(
    () =>
      studioBus.on(command => {
        if (command === 'marker') {
          if (ready && !liveSession) setMarkerOpen(true);
        } else if (command === 'handoff') {
          if (ready) setHandoffOpen(true);
        } else if (command === 'cover') openCovers();
        else if (command === 'voice') {
          if (ready && project?.native?.filmcraft) {
            getPlayer()?.pause();
            setNarration({ projectId: project.id });
          }
        } else if (command === 'reload-native') void reloadNative();
      }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [ready, liveSession, project?.id, project?.revision, exportRevision],
  );

  const limits = () => {
    const height = workspace.current?.clientHeight ?? 0;
    return { min: DESK_MIN, max: Math.max(DESK_MIN, height - VIEWER_MIN - SPLIT) };
  };

  function resize(height: number) {
    const { min, max } = limits();
    setDeskHeight(Math.max(min, Math.min(max, height)));
  }

  const deskNow = () => workspace.current?.querySelector<HTMLElement>('#nativeDesk')?.offsetHeight ?? DESK_MIN;

  if (!data) {
    return (
      <div className="flex h-full min-h-0 items-center justify-center bg-app text-xs text-fg-3" role="status">
        {t('正在读取本机工程…')}
      </div>
    );
  }

  return (
    <div className="flex h-full min-h-0 flex-col bg-app">
      <div className="flex min-h-0 flex-1 flex-col">
        <EngineNotice variant="page" />
        <Notice slot="studioStatus" className="mx-3 mt-2" />
        {cutTask && cutTask.project_id === project?.id && (
          <div className="mx-3 my-2"><CutTaskStatus task={cutTask} /></div>
        )}
        {previousCut !== undefined && (
          <div className="mx-3 mb-2 flex items-center gap-2 text-xs text-fg-2">
            <span>{t('局部修改已提交')} · R{project?.revision}</span>
            <Button id="undoLocalCut" variant="quiet" size="sm" disabled={locked || taskRunning || !!liveSession}
              onClick={() => void undoLocalCut()}>{t('撤销局部修改')}</Button>
          </div>
        )}

        {!workspaceVisible ? (
          <div id="emptyProject" className="flex flex-1 flex-col items-center justify-center gap-3 px-6 text-center">
            <FileVideo className="size-9 text-fg-3" aria-hidden="true" />
            <h2 className="text-lg font-semibold">{t('没有可预览的工程')}</h2>
            {project?.status === 'failed' && <p className="text-[13px] text-danger">{t('此工程未能通过成片验收。')}</p>}
            <Button variant="primary" icon={<FolderOpen className="size-4" aria-hidden="true" />} onClick={() => goTo('projects')}>
              {t('选择工程')}
            </Button>
          </div>
        ) : (
          <div
            id="projectView"
            ref={workspace}
            className="workspace min-h-0 flex-1"
            data-bin={showBin}
            data-viewer={showViewer}
            data-desk={showDesk}
            data-next={showNext}
            data-side={panelOpen || inspectorOpen}
            style={deskHeight === null ? undefined : ({ '--desk-height': `${deskHeight}px` } as React.CSSProperties)}
          >
            {startVisible && <StartWork />}
            {showBin && <MediaBin items={items} />}
            {showBin && showViewer && <ColumnDivider pane="mediaBin" />}
            {showViewer && <Monitor exportRevision={exportRevision} />}
            {showNext && <DraftActions items={items} />}

            {(panelOpen || cutOpen) && <AssistantPanel hidden={!panelOpen} />}
            {inspectorOpen && <Inspector />}
            {(panelOpen || inspectorOpen) && <ColumnDivider pane={panelOpen ? 'assistantPanel' : 'projectInspector'} />}

            {showDesk && (showViewer || showBin) && (
            <div
              id="deskDivider"
              role="separator"
              tabIndex={0}
              aria-orientation="horizontal"
              aria-controls="nativeDesk"
              aria-label={t('调整下方面板高度')}
              aria-valuemin={DESK_MIN}
              aria-valuemax={limits().max}
              aria-valuenow={deskNow()}
              aria-valuetext={`${deskNow()}${t(' 像素')}`}
              title={t('拖动或按上下键调整，双击或按回车复位')}
              className="desk-divider"
              onPointerDown={event => {
                if (event.button !== 0 || !event.isPrimary) return;
                event.currentTarget.setPointerCapture(event.pointerId);
                drag.current = { id: event.pointerId, start: event.clientY, height: deskNow() };
              }}
              onPointerMove={event => {
                if (drag.current?.id === event.pointerId) resize(drag.current.height + drag.current.start - event.clientY);
              }}
              onLostPointerCapture={() => {
                drag.current = null;
              }}
              onDoubleClick={() => setDeskHeight(null)}
              onKeyDown={event => {
                if (event.key === 'Enter') {
                  event.preventDefault();
                  setDeskHeight(null);
                  return;
                }
                const height = {
                  ArrowUp: deskNow() + 20,
                  ArrowDown: deskNow() - 20,
                  Home: DESK_MIN,
                  End: limits().max,
                }[event.key];
                if (typeof height !== 'number') return;
                event.preventDefault();
                resize(height);
              }}
            />
            )}

            {showDesk && (
            <section id="nativeDesk" className="native-desk" aria-label={t('原生工程视图')}>
              <header className="desk-toolbar">
                <div className="view-tabs" role="group" aria-label={t('选择原生视图')}>
                  <button
                    type="button"
                    data-native="filmcraft"
                    aria-pressed={engine === 'filmcraft'}
                    aria-controls="filmDesk"
                    onClick={() => useDesk.getState().setEngine('filmcraft')}
                  >
                    {t('时间线')} <span>FilmCraft</span>
                  </button>
                  <button
                    type="button"
                    data-native="effectcraft"
                    aria-pressed={engine === 'effectcraft'}
                    aria-controls="effectDesk"
                    hidden={!project?.native?.effectcraft}
                    onClick={() => useDesk.getState().setEngine('effectcraft')}
                  >
                    {t('合成')} <span>EffectCraft</span>
                  </button>
                </div>
                <div className="desk-actions">
                  {project?.preset_id === 'rough-cut' && (
                    <Button id="showLocalCut" variant="quiet" size="sm" icon={<Scissors size={15} />}
                      disabled={locked || taskRunning || !!liveSession || !filmcraft}
                      onClick={() => { getPlayer()?.pause(); useRoughCut.getState().openLocal(); }}>
                      {t('局部修改')}
                    </Button>
                  )}
                  <Button id="showMarker" variant="quiet" size="sm" data-lock icon={<MapPin size={15} />}
                    title={t('在当前播放位置添加标记')} aria-haspopup="dialog" aria-controls="markerDialog"
                    hidden={!!liveSession || engine !== 'filmcraft'} disabled={locked} onClick={() => setMarkerOpen(true)}>
                    {t('添加标记')}
                  </Button>
                  {project?.native?.filmcraft && (
                    <Button id="showNarration" variant="quiet" size="sm" icon={<Mic size={15} />}
                      disabled={locked || !!liveSession || !filmcraft} onClick={() => studioBus.emit('voice')}>
                      {t('配旁白')}
                    </Button>
                  )}
                  <Button id="showHandoff" variant="quiet" size="sm" data-lock icon={<ArrowUpRight size={15} />}
                    title={t('导出给 Premiere / After Effects / 剪映')} aria-haspopup="dialog" aria-controls="handoffDialog"
                    disabled={locked} onClick={() => setHandoffOpen(true)}>
                    {t('编辑器交接')}
                  </Button>
                  <Tooltip label={t('重新读取原生工程')}>
                    <IconButton
                      id="reloadNative"
                      label={t('重新读取原生工程')}
                      size="sm"
                      data-lock
                      disabled={locked}
                      onClick={() => void reloadNative()}
                    >
                      <RefreshCw className="size-3.5" aria-hidden="true" />
                    </IconButton>
                  </Tooltip>
                </div>
              </header>
              <Notice slot="nativeStatus" tone="bare" className="px-3 py-1.5" />

              {engine === 'filmcraft' ? (
                <div id="filmDesk" className="desk-view">
                  <Timeline items={items} />
                </div>
              ) : (
                <div id="effectDesk" className="desk-view">
                  <CompositionDesk />
                </div>
              )}
            </section>
            )}
          </div>
        )}
      </div>

      <MarkerDialog open={markerOpen} onOpenChange={setMarkerOpen} />
      <HandoffDialog open={handoffOpen} onOpenChange={setHandoffOpen} />
      {ready && project && narration?.projectId === project.id && (
        <NarrationDialog key={project.id} project={project} exportRevision={exportRevision} initialFrame={narration.frame} onClose={() => setNarration(null)} />
      )}
    </div>
  );
}
