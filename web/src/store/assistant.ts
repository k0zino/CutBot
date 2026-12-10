import { create } from 'zustand';
import { api, errorCode, errorMessage, jsonRequest, post, projectUrl } from '@/lib/api';
import type { AssistantHistory, AssistantTurn, Project, PromptEntry, ProviderStatus } from '@/lib/types';
import { useApp } from './app';
import { toast } from './ui';
import { useRoughCut } from './roughcut';
import { t } from '@/lib/i18n';

export type AssistantAction = 'chat' | 'brief' | 'skill' | 'footage';

export const ACTION_NAMES: Record<string, string> = {
  chat: '剪辑助手',
  brief: '剪辑要求',
  skill: '技能草稿',
  footage: '画面建议',
};

interface Draft {
  input: string;
  script: string;
}

interface AssistantState {
  providerId: string;
  history: AssistantHistory | null;
  skills: PromptEntry[];
  /** Skill id → revision the operator agreed to. */
  chosen: Record<string, number>;
  applied: PromptEntry[];
  input: string;
  script: string;
  attachImage: boolean;
  drafts: Record<string, Draft>;
  footage: AssistantTurn | null;
  /** Set when a model drafted a skill; the review dialog opens on it. */
  skillDraft: { title: string; body: string } | null;
  panelOpen: boolean;
  finderOpen: boolean;
  busy: boolean;

  setProvider: (id: string) => void;
  setInput: (value: string) => void;
  setScript: (value: string) => void;
  setAttachImage: (value: boolean) => void;
  setPanelOpen: (open: boolean) => void;
  setFinderOpen: (open: boolean) => void;
  setSkillDraft: (draft: { title: string; body: string } | null) => void;
  setFootage: (turn: AssistantTurn | null) => void;
  syncProject: (project: Project | null) => void;
  loadHistory: () => Promise<void>;
  loadSkills: () => Promise<void>;
  toggleSkill: (skill: PromptEntry) => void;
  resetSkills: () => void;
  selection: () => { id: string; revision: number }[];
  modelId: () => string | undefined;
  provider: () => ProviderStatus | undefined;
  ask: (action: AssistantAction, fromExport?: boolean) => Promise<void>;
  clearHistory: () => Promise<void>;
  afterCut: (verified: Project) => Promise<void>;
}

export const useAssistant = create<AssistantState>((set, get) => ({
  providerId: '',
  history: null,
  skills: [],
  chosen: {},
  applied: [],
  input: '',
  script: '',
  attachImage: false,
  drafts: {},
  footage: null,
  skillDraft: null,
  panelOpen: false,
  finderOpen: false,
  busy: false,

  setProvider: id => set({ providerId: id, attachImage: false }),
  setInput: input => set({ input }),
  setScript: script => set({ script }),
  setAttachImage: attachImage => set({ attachImage }),
  setPanelOpen: panelOpen => set({ panelOpen }),
  setFinderOpen: finderOpen => set({ finderOpen }),
  setSkillDraft: skillDraft => set({ skillDraft }),
  setFootage: footage => set({ footage }),

  syncProject: project => {
    const previous = useApp.getState().data?.project;
    if (previous?.id === project?.id) return;
    const drafts = { ...get().drafts };
    if (previous) drafts[previous.id] = { input: get().input, script: get().script };
    const next = project ? drafts[project.id] : undefined;
    set({
      history: null,
      chosen: {},
      applied: [],
      input: next?.input ?? '',
      script: next?.script ?? '',
      attachImage: false,
      footage: null,
      drafts,
      finderOpen: !!next?.script && !project?.artifacts.length,
      panelOpen: false,
    });
    useApp.getState().notice('assistantStatus');
    useApp.getState().notice('footageStatus');
  },

  provider: () => useApp.getState().providers.find(item => item.id === get().providerId),
  modelId: () => get().provider()?.default_model,
  selection: () => Object.entries(get().chosen).map(([id, revision]) => ({ id, revision })),

  loadHistory: async () => {
    const project = useApp.getState().data?.project;
    if (!project) return;
    void get().loadSkills();
    try {
      const result = await api<AssistantHistory>(projectUrl(project, 'assistant'), { cache: 'no-store' });
      if (useApp.getState().data?.project?.id !== project.id) return;
      if (result.revision === get().history?.revision) return;
      set({ history: result });
      const plan = result.turns.findLast(turn => turn.action === 'footage');
      set(state => ({
        footage: plan ?? null,
        script: plan && !state.script ? plan.text : state.script,
      }));
    } catch (error) {
      useApp
        .getState()
        .notice(get().finderOpen ? 'footageStatus' : 'assistantStatus', errorMessage(error), true);
    }
  },

  loadSkills: async () => {
    try {
      const items = await api<PromptEntry[]>('/api/prompts', { cache: 'no-store' });
      const skills = items.filter(item => item.draft.purpose === 'skill');
      const chosen = { ...get().chosen };
      let dropped = false;
      for (const [id, revision] of Object.entries(chosen)) {
        if (!skills.some(skill => skill.id === id && skill.revision === revision)) {
          delete chosen[id];
          dropped = true;
        }
      }
      set({ skills, chosen });
      if (dropped) toast('已取消选择有改动的技能，请重新核对');
    } catch (error) {
      toast(errorMessage(error));
    }
  },

  toggleSkill: skill => {
    const chosen = { ...get().chosen };
    if (chosen[skill.id] !== undefined) {
      delete chosen[skill.id];
    } else {
      if (Object.keys(chosen).length >= 4) {
        toast('最多选 4 项');
        return;
      }
      chosen[skill.id] = skill.revision;
    }
    set({ chosen });
  },

  resetSkills: () => set({ chosen: {} }),

  ask: async (action, fromExport = false) => {
    const app = useApp.getState();
    const project = app.data?.project;
    const { providerId, history, input, script, attachImage } = get();
    const model = get().modelId();
    if (!project || !model) return;
    if (!history) return;
    const finding = action === 'footage';
    const status = finding ? 'footageStatus' : 'assistantStatus';
    const request = {
      action,
      expected_revision: project.revision,
      history_revision: history.revision,
      provider: providerId,
      model,
      text: fromExport ? '' : (finding ? script : input).trim(),
      skills: fromExport ? [] : get().selection(),
      thumbnail: action === 'chat' && attachImage ? app.preview?.role ?? null : null,
    };
    let reply: string | undefined;
    await app.work(async () => {
      app.notice(status, t('正在等模型回复…'));
      try {
        const result = await post<AssistantHistory>(projectUrl(project, 'assistant'), request);
        if (useApp.getState().data?.project?.id !== project.id) return;
        set({ history: result, attachImage: false });
        reply = result.turns.at(-1)?.reply;
        if (!finding && !fromExport) set({ input: '' });
        app.notice(status);
      } catch (error) {
        if (useApp.getState().data?.project?.id !== project.id) return;
        app.notice(status, errorMessage(error), true);
        if (errorCode(error) === 'assistant_stale') void get().loadHistory();
      }
    });
    if (!reply || useApp.getState().data?.project?.id !== project.id) return;
    if (action === 'brief') {
      useRoughCut.getState().openWith({ brief: reply, provider: providerId });
    } else if (action === 'skill') {
      const [first, ...lines] = reply.split('\n');
      set({
        skillDraft: {
          title: first.replace(/^#+\s*|\*\*/g, '').trim().slice(0, 64),
          body: lines.join('\n').trim(),
        },
      });
    } else if (action === 'footage') {
      const turn = get().history?.turns.at(-1);
      set({ footage: turn ?? null, finderOpen: true });
    }
  },

  clearHistory: async () => {
    const app = useApp.getState();
    const project = app.data?.project;
    const history = get().history;
    if (!project || !history) return;
    await app.work(async () => {
      try {
        const result = await jsonRequest<AssistantHistory>(projectUrl(project, 'assistant'), 'DELETE', {
          expected_revision: history.revision,
        });
        if (useApp.getState().data?.project?.id !== project.id) return;
        const drafts = { ...get().drafts };
        delete drafts[project.id];
        set({
          history: result,
          drafts,
          input: '',
          script: '',
          attachImage: false,
          footage: null,
          chosen: {},
        });
        app.notice('assistantStatus');
        app.notice('footageStatus');
      } catch (error) {
        app.notice('assistantStatus', errorMessage(error), true);
      }
    });
  },

  afterCut: async verified => {
    const project = useApp.getState().data?.project;
    if (!project || project.id !== verified.id) return;
    const { providerId } = get();
    const model = get().modelId();
    set({ panelOpen: true });
    await get().loadHistory();
    const current = useApp.getState().data?.project;
    if (
      !get().history ||
      useApp.getState().busy ||
      current?.id !== verified.id ||
      current.revision !== verified.revision ||
      get().providerId !== providerId ||
      get().modelId() !== model
    ) {
      toast('成片已保存。需要时请在助手里点「总结技能」');
      return;
    }
    await get().ask('skill', true);
  },
}));
