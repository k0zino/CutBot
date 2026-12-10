import { create } from 'zustand';
import { api, errorCode, errorMessage, projectUrl } from '@/lib/api';
import type { EffectCraftView, FilmCraftView, LiveTimeline } from '@/lib/types';
import { useApp } from './app';
import { livePathFor, useLive } from './live';
import { t } from '@/lib/i18n';

export type DeskEngine = 'filmcraft' | 'effectcraft';

interface DeskState {
  engine: DeskEngine;
  view: FilmCraftView | EffectCraftView | null;
  /** Identifies the fetched view; a change means the next load must re-read. */
  key: string | null;
  selection: string;
  /** Marker the timeline should focus once it has rendered. */
  pendingMarker: { id: number | string; start: number } | null;
  titleEditing: boolean;
  setEngine: (engine: DeskEngine) => void;
  setSelection: (text: string) => void;
  setPendingMarker: (marker: { id: number | string; start: number } | null) => void;
  setTitleEditing: (open: boolean) => void;
  invalidate: () => void;
  load: () => Promise<void>;
  reload: () => Promise<void>;
}

let ticket = 0;
/** In-flight read, so a second caller with the same key waits instead of racing. */
let inflight: { key: string; promise: Promise<void> } | null = null;

export const useDesk = create<DeskState>((set, get) => ({
  engine: 'filmcraft',
  view: null,
  key: null,
  selection: '',
  pendingMarker: null,
  titleEditing: false,

  setEngine: engine => {
    if (useApp.getState().data?.project?.status !== 'ready') return;
    useApp.getState().setPreview(null);
    set({ engine, titleEditing: false });
    void get().load();
  },

  setSelection: selection => set({ selection }),
  setPendingMarker: pendingMarker => set({ pendingMarker }),
  setTitleEditing: titleEditing => set({ titleEditing }),
  invalidate: () => set({ key: null, view: null }),

  reload: async () => {
    set({ key: null });
    await get().load();
  },

  load: async () => {
    const app = useApp.getState();
    const project = app.data?.project;
    if (app.page !== 'studio' || project?.status !== 'ready') return;
    const engine = get().engine;
    const session = engine === 'filmcraft' ? useLive.getState().session : null;
    const key = session
      ? `live/${session.status.session_id}/${session.status.active_sequence}/${session.status.native_revision}`
      : `${project.id}/${project.revision}/${engine}/${app.nativeToken}`;
    if (get().key === key) return inflight?.promise;
    const mine = ++ticket;
    set({ key, view: null, selection: '', titleEditing: false });
    app.notice('nativeStatus', t('正在读取原生工程…'));
    app.setPending(1);
    const current = () =>
      mine === ticket &&
      get().engine === engine &&
      useApp.getState().data?.project?.id === project.id &&
      (engine !== 'filmcraft' || useLive.getState().session === session) &&
      (!!session || useApp.getState().data?.project?.revision === project.revision);
    const token: { promise?: Promise<void> } = {};
    const promise = (async () => {
      try {
        if (session) {
          const data = await api<LiveTimeline>(`${livePathFor(session)}/timeline`);
          if (!current()) return;
          useLive.getState().setSequence(data.sequence);
          set({
            view: { revision: project.revision, sequence: data.sequence },
            key: `live/${data.status.session_id}/${data.status.active_sequence}/${data.status.native_revision}`,
          });
        } else {
          const view = await api<FilmCraftView | EffectCraftView>(projectUrl(project, `inspect/${engine}`));
          if (!current()) return;
          if (view.revision !== project.revision) {
            set({ key: null });
            app.notice('nativeStatus', t('已有更新的版本，请等待跟踪更新或刷新工作区。'));
            return;
          }
          set({ view });
        }
        app.notice('nativeStatus');
      } catch (error) {
        if (!current()) return;
        set({ key: null });
        const code = errorCode(error);
        if (session && (code === 'live_closed' || code === 'live_switched')) {
          useLive.getState().stop(`${errorMessage(error)}${t(' 已切到导出 MP4。')}`, true);
        } else {
          app.notice('nativeStatus', code === 'data_busy' ? t('工程正在写入，请在提交完成后重新读取。') : errorMessage(error), true);
        }
      } finally {
        app.setPending(-1);
        if (inflight?.promise === token.promise) inflight = null;
      }
    })();
    token.promise = promise;
    inflight = { key, promise };
    return promise;
  },
}));
