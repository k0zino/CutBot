import { create } from 'zustand';
import { errorCode, errorMessage, post, projectUrl } from '@/lib/api';
import type { LiveStatus, Sequence } from '@/lib/types';
import { getPlayer } from '@/features/studio/player';
import { useApp, showWriteError } from './app';
import { useDesk } from './desk';
import { t } from '@/lib/i18n';

export type Transport = { action: 'seek'; ticks: number } | { action: 'play' } | { action: 'pause' };

export interface LiveSession {
  status: LiveStatus;
  sequence: Sequence | null;
  hasFrame: boolean;
  moving: boolean;
  scrub: { sequence: number; ticks: number } | null;
  transportError: boolean;
}

interface LiveState {
  session: LiveSession | null;
  start: () => Promise<void>;
  /** Leave the mirror and fall back to the exported MP4. */
  stop: (message?: string, error?: boolean, reload?: boolean) => void;
  drive: (action: Transport, expectedSequence?: number) => Promise<void>;
  setScrub: (ticks: number | null) => void;
  applyStatus: (status: LiveStatus) => void;
  setSequence: (sequence: Sequence | null) => void;
  registerCanvas: (element: HTMLCanvasElement | null) => void;
  /** Re-arm the frame loop after the studio is shown again or the tab is visible. */
  resume: () => void;
}

let canvas: HTMLCanvasElement | null = null;
let timer: ReturnType<typeof setTimeout> | undefined;
let capture: AbortController | null = null;

const livePath = (session: LiveSession): string =>
  `/api/projects/${session.status.project_id}/live/${session.status.session_id}`;

const isDetached = (error: unknown): boolean =>
  errorCode(error) === 'live_closed' || errorCode(error) === 'live_switched';

function clearLoop(): void {
  if (timer !== undefined) clearTimeout(timer);
  timer = undefined;
  capture?.abort();
  capture = null;
}

function canCapture(session: LiveSession): boolean {
  const app = useApp.getState();
  return useLive.getState().session === session && app.page === 'studio' && !document.hidden && !session.moving;
}

function schedule(session: LiveSession, delay = 0): void {
  clearTimeout(timer);
  if (capture) return;
  if (canCapture(session)) timer = setTimeout(() => void captureFrame(session), delay);
}

async function captureFrame(session: LiveSession): Promise<void> {
  if (!canCapture(session) || capture) return;
  const controller = new AbortController();
  capture = controller;
  let frame: ImageBitmap | undefined;
  try {
    const response = await fetch(`${livePath(session)}/frame`, { cache: 'no-store', signal: controller.signal });
    if (!response.ok) {
      const body = await response.json().catch(() => null);
      throw new Error(body?.error || t('FilmCraft 没有返回 Program 画面。'));
    }
    const status = JSON.parse(response.headers.get('x-cutbot-live-state') || 'null') as LiveStatus | null;
    if (status?.session_id !== session.status.session_id || status.project_id !== session.status.project_id) {
      throw new Error(t('收到不同会话的画面。'));
    }
    frame = await createImageBitmap(await response.blob());
    if (!canCapture(session)) return;
    if (canvas) {
      if (canvas.width !== frame.width || canvas.height !== frame.height) {
        canvas.width = frame.width;
        canvas.height = frame.height;
      }
      canvas.getContext('2d')?.drawImage(frame, 0, 0);
    }
    session.hasFrame = true;
    const state = useLive.getState();
    if (state.session !== session) return;
    if (!session.transportError) useApp.getState().notice('monitorNotice');
    state.applyStatus(status!);
  } catch (error) {
    if (useLive.getState().session === session) {
      useLive.getState().stop(`${errorMessage(error)}${t(' 已切到导出 MP4。原生窗口未关闭。')}`, true);
    }
  } finally {
    frame?.close();
    capture = null;
    schedule(session, session.status.playing ? 100 : 600);
  }
}

export const useLive = create<LiveState>((set, get) => ({
  session: null,

  start: async () => {
    const app = useApp.getState();
    const project = app.data?.project;
    if (get().session || !app.data?.live_filmcraft || project?.status !== 'ready') return;
    await app.work(async () => {
      app.notice('monitorNotice', t('正在 FilmCraft 打开预览副本，原工程不变…'));
      try {
        const status = await post<LiveStatus>(projectUrl(project!, 'live'), { expected_revision: project!.revision });
        getPlayer()?.pause();
        const session: LiveSession = {
          status,
          sequence: null,
          hasFrame: false,
          moving: false,
          scrub: null,
          transportError: false,
        };
        set({ session });
        app.notice('monitorNotice', t('已连接 FilmCraft，正在读取 Program 面板…'));
        void useDesk.getState().load();
        schedule(session);
      } catch (error) {
        await showWriteError('monitorNotice', error, project);
      }
    });
  },

  stop: (message = '', error = false, reload = true) => {
    const previous = get().session;
    if (previous) {
      clearLoop();
      set({ session: null });
      if (canvas) canvas.width = canvas.height = 1;
      if (document.fullscreenElement === canvas) void document.exitFullscreen().catch(() => {});
      const desk = useDesk.getState();
      if (desk.engine === 'filmcraft') {
        desk.invalidate();
        if (reload) void desk.load();
      }
    }
    useApp.getState().notice('monitorNotice', message, error);
  },

  drive: async (action, expectedSequence) => {
    const session = get().session;
    if (!session || session.moving) return;
    const sequence = expectedSequence ?? session.status.active_sequence;
    if (session.status.active_sequence !== sequence) return;
    session.moving = true;
    session.transportError = false;
    try {
      const status = await post<LiveStatus>(`${livePath(session)}/transport`, {
        expected_sequence: sequence,
        transport: action,
      });
      if (get().session === session) {
        useApp.getState().notice('monitorNotice');
        get().applyStatus(status);
      }
    } catch (error) {
      if (get().session !== session) return;
      if (isDetached(error)) {
        get().stop(`${errorMessage(error)}${t(' 已切到导出 MP4。')}`, true);
      } else {
        session.transportError = true;
        useApp.getState().notice('monitorNotice', errorMessage(error), true);
      }
    } finally {
      session.moving = false;
      schedule(session);
    }
  },

  setScrub: ticks => {
    const session = get().session;
    if (!session) return;
    session.scrub = ticks === null ? null : { sequence: session.status.active_sequence, ticks };
  },

  applyStatus: status => {
    const session = get().session;
    if (!session) return;
    if (status.active_sequence !== session.status.active_sequence) session.sequence = null;
    session.status = status;
    set({ session: { ...session } });
    if (!useApp.getState().pending) void useDesk.getState().load();
  },

  setSequence: sequence => {
    const session = get().session;
    if (!session) return;
    session.sequence = sequence;
    set({ session: { ...session } });
  },

  registerCanvas: element => {
    canvas = element;
  },

  resume: () => {
    const session = get().session;
    if (session) schedule(session);
  },
}));

export const livePathFor = livePath;
