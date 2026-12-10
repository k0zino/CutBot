import { create } from 'zustand';
import { api, errorCode, errorMessage, post } from '@/lib/api';
import type { Bootstrap, HealthItem, ProviderStatus, ServicesCatalog } from '@/lib/types';
import { serviceItems } from '@/features/settings/servicesModel';
import { toast } from './ui';
import { useDesk } from './desk';
import { useAssistant } from './assistant';
import { useBin } from './bin';
import { useLive } from './live';
import { useRoughCut } from './roughcut';
import { t } from '@/lib/i18n';

export const PAGES = ['projects', 'studio', 'subtitles', 'library', 'prompts', 'settings'] as const;
export type Page = (typeof PAGES)[number];

export interface Notice {
  text: string;
  error: boolean;
}

/** One previewed media item, shared by the bin, the monitor and the assistant. */
export interface MediaItem {
  role: string;
  name: string;
  kind: 'video' | 'image' | 'audio';
  eligible: boolean;
  duration_ticks?: string | number;
  size?: number;
  width?: number;
  height?: number;
  asset_role?: string;
}

interface AppState {
  data: Bootstrap | null;
  catalog: ServicesCatalog | null;
  /** Configured providers that can be picked for a model call. */
  providers: ProviderStatus[];
  imageProviders: ProviderStatus[];
  cube: HealthItem | null;
  busy: boolean;
  busyDialog: string | null;
  /** Native-view reads in flight; they lock writes just like `busy`. */
  pending: number;
  connection: { kind: 'online' | 'problem' | 'idle'; label: string };
  notices: Record<string, Notice>;
  page: Page;
  /** Bumped to force a native re-read even when the revision did not change. */
  nativeToken: number;
  binSelection: string[];
  preview: MediaItem | null;
  /** Media role highlighted from the timeline (bin tile) or from the bin (timeline clip). */
  highlightRole: string | null;
  /** Which studio panels are visible; at least one always stays open. */
  panels: { bin: boolean; viewer: boolean; desk: boolean };
  inspectorOpen: boolean;
  /** Poll the committed revision so outside changes show up without a reload. */
  following: boolean;

  setPage: (page: Page) => void;
  notice: (slot: string, text?: string, error?: boolean) => void;
  work: <T>(task: () => Promise<T>, dialog?: string | null) => Promise<T | undefined>;
  loadWorkspace: (projectId?: string | null, options?: { reloadNative?: boolean }) => Promise<void>;
  loadProviders: () => Promise<void>;
  refreshProviderCatalog: () => Promise<void>;
  refreshSettings: (startup?: boolean) => Promise<void>;
  setCube: (cube: HealthItem | null) => void;
  setPending: (delta: number) => void;
  setBinSelection: (roles: string[]) => void;
  toggleBinRole: (role: string) => void;
  setPreview: (item: MediaItem | null) => void;
  setHighlightRole: (role: string | null) => void;
  togglePanel: (panel: 'bin' | 'viewer' | 'desk') => void;
  setInspectorOpen: (open: boolean) => void;
  setFollowing: (following: boolean) => void;
}

export const useApp = create<AppState>((set, get) => ({
  data: null,
  catalog: null,
  providers: [],
  imageProviders: [],
  cube: null,
  busy: false,
  busyDialog: null,
  pending: 0,
  connection: { kind: 'idle', label: '正在连接' },
  notices: {},
  page: 'projects',
  nativeToken: 0,
  binSelection: [],
  preview: null,
  highlightRole: null,
  panels: { bin: true, viewer: true, desk: true },
  inspectorOpen: false,
  following: true,

  setPage: page => set({ page }),

  notice: (slot, text = '', error = false) =>
    set(state => {
      if (!text) {
        if (!state.notices[slot]) return state;
        const next = { ...state.notices };
        delete next[slot];
        return { notices: next };
      }
      return { notices: { ...state.notices, [slot]: { text, error } } };
    }),

  work: async (task, dialog = null) => {
    if (get().busy) return undefined;
    set({ busy: true, busyDialog: dialog });
    try {
      return await task();
    } finally {
      set({ busy: false, busyDialog: null });
    }
  },

  loadWorkspace: async (projectId, options) => {
    const previous = get().data?.project;
    const id = projectId === undefined ? (previous?.id ?? null) : projectId;
    const query = id ? `?project_id=${encodeURIComponent(id)}` : '';
    const data = await api<Bootstrap>(`/api/bootstrap${query}`);
    const project = data.project;
    const changedProject = project?.id !== previous?.id;
    const switched = changedProject || project?.status !== previous?.status;
    if (switched) {
      get().notice('binStatus');
      get().notice('studioStatus');
      get().notice('nativeStatus');
    }
    if (changedProject) {
      // Save any unsent text under the outgoing id before replacing the workspace.
      useAssistant.getState().syncProject(project);
      useBin.setState({ query: '', kind: '' });
      useLive.getState().stop('', false, false);
      useDesk.setState({ engine: 'filmcraft', view: null, key: null, pendingMarker: null });
    }
    set(state => ({
      data,
      connection: { kind: 'online', label: '本机服务在线' },
      nativeToken: options?.reloadNative ? state.nativeToken + 1 : state.nativeToken,
      binSelection: switched
        ? []
        : state.binSelection.filter(role => project?.artifacts.some(artifact => artifact.role === role)),
      preview: switched ? null : state.preview,
      highlightRole: switched ? null : state.highlightRole,
      inspectorOpen: changedProject ? false : state.inspectorOpen,
    }));
    useRoughCut.getState().syncProject(project?.id ?? null);
    // Serialize the native read before the caller writes again: an inspect holds
    // a data-dir read lock, and a write that races it is rejected with data_busy.
    if (get().page === 'studio') await useDesk.getState().load();
  },

  loadProviders: async () => {
    try {
      const catalog = await api<ServicesCatalog>('/api/services', { cache: 'no-store' });
      const { choices } = serviceItems(catalog);
      set({
        catalog,
        providers: choices,
        imageProviders: catalog.providers.filter(
          provider => provider.configured && provider.adapter_available && provider.image_generation_model,
        ),
      });
    } catch (error) {
      get().notice('settingsStatus', `${t('无法读取模型服务：')}${errorMessage(error)}`, true);
    }
  },

  refreshProviderCatalog: async () => {
    try {
      await post('/api/services/refresh');
    } catch {
      // A browser build has no desktop refresh route; the catalog still reloads.
    }
    await get().loadProviders();
  },

  refreshSettings: async (startup = false) => {
    await get().work(async () => {
      get().notice('settingsStatus');
      if (!startup) set({ cube: null });
      try {
        const hadWorkspace = !!get().data;
        await get().loadWorkspace();
        if (!hadWorkspace) {
          get().notice('studioStatus');
          get().notice('projectsStatus');
        }
        if (!startup && get().catalog?.editable) {
          // Re-read the local Magpie catalog; the gateway does not call a
          // model while listing, so this costs nothing.
          try { await post('/api/services/refresh'); } catch { /* keep the catalog already shown */ }
        }
        await get().loadProviders();
      } catch (error) {
        set({ connection: { kind: 'problem', label: '无法读取工程' } });
        const message = `${t('未能读取工作区：')}${errorMessage(error)}`;
        get().notice('settingsStatus', message, true);
        if (startup) {
          get().notice('projectsStatus', message, true);
          get().notice('studioStatus', `${message}${t(' 可以到「设置」刷新状态。')}`, true);
        }
      }
    });
  },

  setCube: cube => set({ cube }),
  setPending: delta => set(state => ({ pending: Math.max(0, state.pending + delta) })),
  setBinSelection: roles => set({ binSelection: roles }),
  toggleBinRole: role =>
    set(state => ({
      binSelection: state.binSelection.includes(role)
        ? state.binSelection.filter(item => item !== role)
        : [...state.binSelection, role],
    })),
  setPreview: item => set({ preview: item, highlightRole: null }),
  setHighlightRole: highlightRole => set({ highlightRole }),
  togglePanel: panel =>
    set(state => {
      const next = { ...state.panels, [panel]: !state.panels[panel] };
      // Never leave the workspace with nothing on screen.
      if (!next.bin && !next.viewer && !next.desk) return state;
      return { panels: next };
    }),
  setInspectorOpen: inspectorOpen => set({ inspectorOpen }),
  setFollowing: following => set({ following }),
}));

/** Writes are locked while a request or a native read is in flight. */
export const useLocked = (): boolean => useApp(state => state.busy || state.pending > 0);

export const readyProviders = (providers: ProviderStatus[]): ProviderStatus[] =>
  providers.filter(provider => provider.configured && provider.adapter_available);

export const visionProviders = (providers: ProviderStatus[]): ProviderStatus[] =>
  readyProviders(providers).filter(provider => provider.capabilities.vision);

/** Re-read the workspace after a write and report the outcome in one place. */
export async function reloadAfterWrite(
  projectId: string | null | undefined,
  slot: string,
  message: string,
): Promise<void> {
  const app = useApp.getState();
  app.notice(slot);
  try {
    await app.loadWorkspace(projectId ?? undefined);
    toast(message);
  } catch (error) {
    app.notice(slot, `${message}${t('，但界面未能刷新：')}${errorMessage(error)}${t(' 请重新读取工程。')}`, true);
  }
}

/** A stale revision means someone else committed; re-read before showing the error. */
export async function showWriteError(slot: string, error: unknown, project?: { id: string } | null): Promise<void> {
  if (errorCode(error) === 'revision_conflict' && project) {
    try {
      await useApp.getState().loadWorkspace(project.id);
    } catch {
      /* Keep the revision error visible. */
    }
  }
  useApp.getState().notice(slot, errorMessage(error), true);
}
