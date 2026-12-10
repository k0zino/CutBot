import { create } from 'zustand';

/** Cross-page intents into the settings page (assistant, prompts, engine notices). */
interface SettingsState {
  serviceDialogOpen: boolean;
  openServiceDialog: () => void;
  closeServiceDialog: () => void;
  /** Prompt text the skill library wants to test in the model console. */
  modelDraft: string | null;
  fillModelPrompt: (text: string) => void;
  clearModelDraft: () => void;
  /** Bumped to open the model console / Codex details / focus the engine list. */
  consoleOpenToken: number;
  codexOpenToken: number;
  enginesFocusToken: number;
  openModelConsole: () => void;
  openCodexSetup: () => void;
  focusEngines: () => void;
}

export const useSettings = create<SettingsState>(set => ({
  serviceDialogOpen: false,
  openServiceDialog: () => set({ serviceDialogOpen: true }),
  closeServiceDialog: () => set({ serviceDialogOpen: false }),
  modelDraft: null,
  fillModelPrompt: text => set(state => ({ modelDraft: text, consoleOpenToken: state.consoleOpenToken + 1 })),
  clearModelDraft: () => set({ modelDraft: null }),
  consoleOpenToken: 0,
  codexOpenToken: 0,
  enginesFocusToken: 0,
  openModelConsole: () => set(state => ({ consoleOpenToken: state.consoleOpenToken + 1 })),
  openCodexSetup: () => set(state => ({ codexOpenToken: state.codexOpenToken + 1 })),
  focusEngines: () => set(state => ({ enginesFocusToken: state.enginesFocusToken + 1 })),
}));
