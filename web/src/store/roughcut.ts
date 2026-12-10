import { create } from 'zustand';
import { api, errorCode, errorMessage, post, projectUrl } from '@/lib/api';
import type { CutTask, Project, RoughCutRun } from '@/lib/types';
import { goTo } from '@/lib/router';
import { reloadAfterWrite, useApp, visionProviders } from './app';
import { useAssistant } from './assistant';
import { usePrefs } from './prefs';
import { t } from '@/lib/i18n';

export interface BuildAuthorization {
  confirmed?: boolean;
  delivery_key?: string | null;
  auditioned?: boolean;
  manual_key?: string;
  confirm_native_closed?: boolean;
}

type TaskRequest =
  | { action: 'cut'; expected_revision: number; fields: Record<string, string> }
  | { action: 'review'; input: Record<string, unknown> }
  | { action: 'retry'; run_id: string };

export function taskActive(task: CutTask | null) {
  return !!task && (task.phase === 'analyzing' || task.phase === 'planning' || task.phase === 'building' || task.phase === 'verifying');
}

interface OpenOptions {
  /** Skip the pending-plan lookup; used when the assistant hands over a brief. */
  fresh?: boolean;
  external?: boolean;
  review?: boolean;
  brief?: string;
  provider?: string;
}

interface RoughCutState {
  open: boolean;
  review: boolean;
  local: boolean;
  external: boolean;
  run: RoughCutRun | null;
  building: boolean;
  unattendedStopped: boolean;
  task: CutTask | null;
  watchingTask: boolean;
  projectId: string | null;
  /** Bumped whenever the form must start from the project defaults again. */
  formKey: number;
  request: { brief?: string; provider?: string } | null;
  resumeProjectId: string | null;

  openDialog: (options?: OpenOptions) => void;
  openWith: (request: { brief?: string; provider?: string }) => void;
  openLocal: () => void;
  close: () => void;
  setResume: (projectId: string | null, brief: string) => void;
  syncProject: (projectId: string | null) => void;
  setRun: (run: RoughCutRun | null, unattendedStopped?: boolean) => void;
  refresh: (id?: string | null) => Promise<void>;
  plan: (create: () => Promise<RoughCutRun>, progress: string) => Promise<void>;
  build: (run: RoughCutRun, authorization: BuildAuthorization) => Promise<Project | undefined>;
  loadTask: (projectId: string) => Promise<void>;
  startTask: (request: TaskRequest, inDialog: boolean) => Promise<void>;
  openTaskPlan: (task: CutTask) => Promise<void>;
  /** One review of an exported cut, started without asking: reports only. */
  autoReview: (project: Project) => Promise<void>;
}

/** Last exported revision that already got its automatic review. */
let autoReviewed: string | null = null;

export const useRoughCut = create<RoughCutState>((set, get) => ({
  open: false,
  review: false,
  local: false,
  external: false,
  run: null,
  building: false,
  unattendedStopped: false,
  task: null,
  watchingTask: false,
  projectId: null,
  formKey: 0,
  request: null,
  resumeProjectId: null,

  openDialog: (options = {}) => {
    const app = useApp.getState();
    const project = app.data?.project;
    if (!project) return;
    const review = !!options.review;
    const external = !!options.external;
    if (!options.fresh && get().open && !get().local && get().review === review && get().external === external) {
      app.setInspectorOpen(false);
      useAssistant.setState({ panelOpen: true });
      return;
    }
    const task = get().task;
    const watchingTask = task?.review === review && taskActive(task);
    set(state => ({
      open: true,
      resumeProjectId: null,
      review,
      local: false,
      external,
      run: null,
      building: false,
      unattendedStopped: false,
      watchingTask,
      formKey: state.formKey + 1,
      request: options.brief || options.provider ? { brief: options.brief, provider: options.provider } : null,
    }));
    app.notice('roughCutStatus');
    // The task lives in the conversation column, so make sure it is showing —
    // and that its history is loaded, or the composer stays disabled.
    app.setInspectorOpen(false);
    if (review) {
      app.setPreview(null);
      if (!app.panels.viewer) app.togglePanel('viewer');
    }
    useAssistant.setState({ panelOpen: true });
    void useAssistant.getState().loadSkills();
    void useAssistant.getState().loadHistory();
    if (!options.fresh && !watchingTask) void app.work(() => get().refresh(null), 'roughCutDialog');
  },

  // The assistant keeps the previous pending plan recoverable until a new one is submitted.
  openWith: request => get().openDialog({ fresh: true, brief: request.brief, provider: request.provider }),

  openLocal: () => {
    const project = useApp.getState().data?.project;
    if (!project) return;
    get().openDialog({ review: true, fresh: true });
    set({ local: true, watchingTask: false });
    void get().plan(
      () => post(projectUrl(project, 'local-cut'), { expected_revision: project.revision }),
      t('正在核对当前工程和成片…'),
    );
  },

  close: () => set({ open: false }),

  setResume: (resumeProjectId, brief) => set({ resumeProjectId, request: { brief } }),

  syncProject: projectId => {
    if (get().projectId === projectId) return;
    set(state => ({
      projectId, open: false, review: false, local: false, run: null, request: null, task: null,
      watchingTask: false, resumeProjectId: null, formKey: state.formKey + 1,
    }));
  },

  setRun: (run, unattendedStopped = false) => set({ run, unattendedStopped }),

  refresh: async id => {
    const app = useApp.getState();
    const project = app.data?.project;
    if (!project) return;
    app.notice('roughCutStatus', t('正在读取剪辑方案…'));
    try {
      const run = await api<RoughCutRun | null>(
        id
          ? `/api/rough-cuts/${id}`
          : get().review
            ? `/api/projects/${project.id}/cut-review`
            : `/api/projects/${project.id}/pending-cut?external=${get().external}`,
      );
      if (run?.status === 'verified') {
        set({ run: null, open: false });
        goTo('studio');
        await reloadAfterWrite(run.project?.id ?? project.id, 'studioStatus', t('原生工程和 MP4 已验收'));
        return;
      }
      const task = get().task;
      set({ run, unattendedStopped: !!run && task?.run_id === run.run_id && (task.phase === 'stopped' || task.phase === 'failed') });
      app.notice('roughCutStatus');
    } catch (error) {
      if (['rough_cut_missing', 'revision_conflict'].includes(errorCode(error) ?? '')) set({ run: null });
      app.notice('roughCutStatus', errorMessage(error), true);
    }
  },

  plan: async (create, progress) => {
    const app = useApp.getState();
    await app.work(async () => {
      app.notice('roughCutStatus', progress);
      let run: RoughCutRun;
      try {
        run = await create();
      } catch (error) {
        app.notice('roughCutStatus', errorMessage(error), true);
        return;
      }
      set({ run, unattendedStopped: false });
      app.notice('roughCutStatus');
    }, 'roughCutDialog');
  },

  build: async (run, authorization) => {
    const app = useApp.getState();
    set({ building: true });
    app.notice('roughCutStatus', t('正在剪辑并验收 FilmCraft 工程和 MP4…'));
    let project: Project;
    try {
      project = await post<Project>(`/api/rough-cuts/${run.run_id}/apply`, {
        expected_revision: run.expected_revision,
        ...authorization,
      });
    } catch (error) {
      app.notice('roughCutStatus', errorMessage(error), true);
      return undefined;
    } finally {
      set({ building: false });
    }
    useAssistant.getState().resetSkills();
    set({ run: null, open: false });
    goTo('studio');
    await reloadAfterWrite(project.id, 'studioStatus', t('原生工程和 MP4 已验收。'));
    const state = useApp.getState();
    const operation = state.data?.operations?.find(
      item => item.kind === 'project.rough_cut' && item.payload?.run_id === run.run_id,
    );
    const quality = operation?.payload?.quality;
    if (quality && state.data?.project?.id === project.id) {
      const checks = (quality.unchanged || []).map((track: string) =>
        track === 'video' ? t('画面逐帧未变') : t('音频采样未变'),
      );
      if (operation?.payload?.delivery_check) checks.push(t('已复核交付条件'));
      if (operation?.payload?.export_bytes) {
        checks.push(`${(operation.payload.export_bytes / 1048576).toFixed(2)} MiB`);
      }
      state.notice(
        'studioStatus',
        [
          `${t('已回读原生工程并解码 ')}${quality.decoded_frames}${t(' 帧')}`,
          ...checks,
          quality.local?.length
            ? `${quality.local.length}${t(' 条提示，可在「审片与返修」回看')}`
            : t('未发现本机检查项异常'),
        ].join(' · '),
      );
    }
    return project;
  },

  loadTask: async projectId => {
    const requested = get().task;
    try {
      const task = await api<CutTask | null>(projectUrl({ id: projectId }, 'cut-task'), { cache: 'no-store' });
      if (get().projectId !== projectId) return;
      // A GET sent just before a new POST may still carry the previous task.
      const previous = get().task;
      if (previous !== requested && previous?.run_id !== task?.run_id) return;
      set({ task });
      const app = useApp.getState();
      if (task?.phase === 'verified' && task.result_project === projectId
          && app.data?.project?.revision === task.expected_revision && app.page === 'studio') {
        await app.work(() => app.loadWorkspace(projectId));
        const exported = useApp.getState().data?.project;
        if (exported && !task.review) await get().autoReview(exported);
      }
    } catch {
      // Keep the last reported state through a transient connection failure.
    }
  },

  startTask: async (request, inDialog) => {
    const app = useApp.getState();
    const project = app.data?.project;
    if (!project) return;
    const slot = inDialog ? 'roughCutStatus' : 'studioStatus';
    await app.work(async () => {
      app.notice(slot);
      try {
        const task = await post<CutTask>(projectUrl(project, 'cut-task'), request);
        if (get().projectId === project.id) {
          set({ task, watchingTask: inDialog, ...(inDialog ? { run: null } : {}) });
          useAssistant.getState().resetSkills();
        }
      } catch (error) {
        app.notice(slot, errorMessage(error), true);
      }
    }, inDialog ? 'roughCutDialog' : null);
  },

  openTaskPlan: async task => {
    if (get().projectId !== task.project_id) return;
    get().openDialog({ review: task.review, external: task.review, fresh: true });
    set({ watchingTask: false });
    await useApp.getState().work(() => get().refresh(task.run_id), 'roughCutDialog');
  },

  autoReview: async project => {
    if (!usePrefs.getState().autoReview) return;
    const app = useApp.getState();
    // Never fight a running operation, an open run or a review already under way.
    if (app.busy || get().run || get().task?.review) return;
    const key = `${project.id}:${project.revision}`;
    if (autoReviewed === key) return;
    autoReviewed = key;
    const vision = visionProviders(app.providers);
    const assistant = useAssistant.getState().providerId;
    const provider = vision.some(item => item.id === assistant) ? assistant : vision[0]?.id ?? null;
    get().openDialog({ review: true, fresh: true });
    await get().plan(
      () =>
        post<RoughCutRun>(projectUrl(project, 'cut-review'), {
          expected_revision: project.revision,
          focus: '',
          provider,
          transcribe: false,
          cache_dialogue: false,
        }),
      `${t('正在检查实际成片')}${provider ? t('并请求模型复审…') : '…'}`,
    );
  },
}));
