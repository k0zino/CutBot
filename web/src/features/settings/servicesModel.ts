import type { ProviderStatus, ServicesCatalog } from '@/lib/types';

export interface ServiceItem {
  id: string;
  name: string;
  url?: string;
  ids: string[];
  models: { name: string; vision: boolean }[];
  imported: boolean;
  disabled: boolean;
  /** Discovered from the local Magpie gateway rather than providers.toml. */
  magpie?: boolean;
  /** Magpie owns its model list; only hiding or restoring the provider is allowed. */
  editableModels?: boolean;
}

const LOCAL_ONLY = ['lm-studio', 'localai', 'ollama', 'llama-cpp', 'vllm'];

/**
 * Flattens the service catalog into the rows the settings page shows, plus the
 * providers that can actually be picked for a model call. Imported providers
 * (from providers.toml or the environment) can be hidden but never edited.
 */
export function serviceItems(catalog: ServicesCatalog): { items: ServiceItem[]; choices: ProviderStatus[] } {
  const byId = new Map(catalog.providers.map(provider => [provider.id, provider]));
  const items: ServiceItem[] = catalog.services.map(service => ({
    id: service.id,
    name: service.config.name,
    url: service.config.url,
    ids: service.providers,
    models: service.config.models,
    imported: false,
    disabled: false,
    editableModels: true,
  }));

  for (const group of catalog.magpie?.groups ?? []) {
    items.push({
      id: group.id,
      name: group.name,
      url: catalog.magpie?.base_url,
      ids: group.providers,
      models: group.models.map(model => ({ name: model.name, vision: model.vision })),
      imported: true,
      disabled: catalog.disabled.includes(group.id),
      magpie: true,
      editableModels: false,
    });
  }

  for (const provider of catalog.providers) {
    if (provider.id.startsWith('ui-') || provider.id.startsWith('magpie-') || provider.protocol === 'opencode-go-decision' || !provider.adapter_available) {
      continue;
    }
    if (!provider.configured && !catalog.disabled.includes(provider.id)) continue;
    if (
      !provider.default_model &&
      !provider.image_generation_model &&
      !catalog.imports[provider.id] &&
      LOCAL_ONLY.includes(provider.id)
    ) {
      continue;
    }
    const ids = catalog.imports[provider.id] || [provider.id];
    items.push({
      id: provider.id,
      name: provider.display_name || (provider.id === 'opencode-go-chat' ? 'OpenCode Go' : provider.id),
      ids,
      models: ids.map(id => {
        const source = byId.get(id);
        return { name: source?.default_model || '', vision: !!source?.default_model && !!source?.capabilities.vision };
      }),
      imported: true,
      disabled: catalog.disabled.includes(provider.id),
      editableModels: true,
    });
  }

  const choices: ProviderStatus[] = [];
  for (const item of items) {
    if (item.disabled) continue;
    for (const id of item.ids) {
      const provider = byId.get(id);
      if (provider?.configured && provider.default_model) choices.push({ ...provider, serviceName: item.name });
    }
  }
  return { items, choices };
}

/** Model label, disambiguated by service when two services share a model id. */
export function modelLabel(provider: ProviderStatus, all: ProviderStatus[]): string {
  const name = provider.id === 'opencode-go-chat'
    ? 'DeepSeek V4.1 Flash'
    : provider.display_name || provider.default_model || '';
  if (provider.id.startsWith('magpie-')) {
    return provider.serviceName ? `${name} · ${provider.serviceName}` : name;
  }
  const same = all.filter(item => item.default_model === provider.default_model).length;
  return same > 1 ? `${name} · ${provider.serviceName ?? provider.id}` : name;
}

export const SERVICE_PRESETS: Record<string, { name: string; url: string; protocol: string; model: string }> = {
  go: {
    name: 'OpenCode Go',
    url: 'https://opencode.ai/inference/go/openai/v1',
    protocol: 'openai-compatible',
    model: 'deepseek-v4.1-flash',
  },
  openai: { name: 'OpenAI', url: 'https://api.openai.com/v1', protocol: 'openai-responses', model: '' },
  anthropic: { name: 'Anthropic', url: 'https://api.anthropic.com', protocol: 'anthropic-messages', model: '' },
  gemini: {
    name: 'Google Gemini',
    url: 'https://generativelanguage.googleapis.com/v1beta',
    protocol: 'gemini-generate-content',
    model: '',
  },
  custom: { name: '', url: '', protocol: 'openai-compatible', model: '' },
};

export function mcpConfigText(catalog: ServicesCatalog | null): string {
  if (!catalog?.mcp) {
    return '[mcp_servers.cutbot]\\ncommand = "/请替换为实际路径/cutbot-harness"\\nargs = ["mcp"]';
  }
  const { command, env } = catalog.mcp;
  return (
    '[mcp_servers.cutbot]\ncommand = ' +
    JSON.stringify(command) +
    '\nargs = ["mcp"]\n[mcp_servers.cutbot.env]\n' +
    Object.entries(env)
      .map(([key, value]) => `${key} = ${JSON.stringify(value)}`)
      .join('\n')
  );
}
