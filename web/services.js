const $ = selector => document.querySelector(selector);
const presets = {
  go: ['OpenCode Go', 'https://opencode.ai/inference/go/openai/v1', 'openai-compatible', 'deepseek-v4.1-flash'],
  openai: ['OpenAI', 'https://api.openai.com/v1', 'openai-responses'],
  anthropic: ['Anthropic', 'https://api.anthropic.com', 'anthropic-messages'],
  gemini: ['Google Gemini', 'https://generativelanguage.googleapis.com/v1beta', 'gemini-generate-content'],
  custom: ['', '', 'openai-compatible'],
};

export function selectModels(select, items, placeholder) {
  const previous = select.value;
  const count = new Map();
  for (const p of items) count.set(p.default_model, (count.get(p.default_model) || 0) + 1);
  select.replaceChildren(...items.map(p => {
    const name = p.default_model === 'deepseek-v4.1-flash' ? 'DeepSeek V4.1 Flash' : p.default_model;
    const label = count.get(p.default_model) > 1 ? name + ' · ' + p.serviceName : name;
    const option = new Option(label, p.id);
    option.title = p.serviceName + ' · ' + p.default_model;
    return option;
  }));
  if (!items.length) select.append(new Option(placeholder, ''));
  else if (items.some(p => p.id === previous)) select.value = previous;
}

export function mountServices({ post, work, element, button, toast, notice, confirmAction, reload }) {
  let catalog, editing;
  const dialog = $('#serviceDialog');
  const rows = $('#serviceModels');
  const preset = $('#servicePreset');

  function addModel(name = '', vision = false) {
    const row = element('div', 'service-model-row');
    const id = element('input');
    id.value = name;
    id.maxLength = 200;
    id.placeholder = '模型 ID';
    id.required = true;
    id.setAttribute('aria-label', '模型 ID');
    const visionLabel = element('label', 'check-label');
    const check = element('input');
    check.type = 'checkbox';
    check.checked = vision;
    visionLabel.append(check, '可看图');
    row.append(id, visionLabel, button('移除模型', 'tool', () => {
      if (rows.childElementCount > 1) row.remove();
      else toast('服务至少需要一个模型');
    }, 'close'));
    rows.append(row);
    return id;
  }
  preset.onchange = () => {
    const [name, url, , model] = presets[preset.value];
    $('#serviceName').value = name;
    $('#serviceUrl').value = url;
    $('#serviceUrl').readOnly = !!url;
    $('#serviceKey').value = '';
    rows.replaceChildren();
    addModel(model, !!model);
  };
  $('#addModel').onclick = () => addModel().focus();
  function edit(service) {
    editing = service;
    $('#serviceFields').hidden = !!service;
    $('#serviceHeading').textContent = service ? service.name + ' · 管理模型' : '添加模型服务';
    $('#serviceForm').reset();
    if (service) {
      rows.replaceChildren();
      service.models.forEach(m => addModel(m.name, m.vision));
    } else preset.onchange();
    notice('#serviceStatus');
    dialog.showModal();
  }
  dialog.onclose = () => { $('#serviceKey').value = ''; };
  $('#addService').onclick = () => edit(null);
  async function change(change, modal) {
    await work(async () => {
      try {
        await post('/api/services', { revision: catalog.revision, change });
        if (modal) dialog.close();
        toast('模型服务设置已更新');
      } catch (error) {
        notice(modal ? '#serviceStatus' : '#settingsStatus', error.message, true);
      } finally { await reload(); }
    }, modal ? dialog : null);
  }
  $('#serviceForm').onsubmit = event => {
    event.preventDefault();
    const models = [...rows.children].map(row => ({
      name: row.querySelector('input').value.trim(), vision: row.querySelector('[type=checkbox]').checked,
    }));
    const config = {
      name: $('#serviceName').value.trim(), url: $('#serviceUrl').value.trim(),
      protocol: presets[preset.value][2], models,
    };
    void change(editing ? { action: editing.imported ? 'imported_models' : 'models', id: editing.id, models }
      : { action: 'add', config, key: $('#serviceKey').value }, true);
  };
  async function remove(item) {
    const message = item.imported ? '从可用服务中移除。启动环境和外部配置文件会保留。'
      : '会删除这个服务、模型和在此保存的密钥。已生成的方案与成片会保留。';
    if (!await confirmAction('删除 ' + item.name, message, '删除', true)) return;
    await change(item.imported ? { action: 'toggle_imported', id: item.id, enabled: false } : { action: 'remove', id: item.id });
  }
  $('#copyMcpConfig').onclick = async () => {
    try { await navigator.clipboard.writeText($('#mcpConfig').value); toast('已复制 Codex 配置'); }
    catch { $('#mcpConfig').select(); toast('请复制选中的配置'); }
  };

  function render(data) {
    catalog = data;
    $('#addService').hidden = !data.editable;
    $('#serviceHint').textContent = data.editable ? '保存和切换模型都不会发起请求。' : '请在 CutBot 桌面版管理服务，或配置 providers.toml。';
    if (data.mcp) {
      const { command, env } = data.mcp;
      $('#mcpConfig').value = '[mcp_servers.cutbot]\ncommand = ' + JSON.stringify(command) +
        '\nargs = ["mcp"]\n[mcp_servers.cutbot.env]\n' +
        Object.entries(env).map(([k, v]) => k + ' = ' + JSON.stringify(v)).join('\n');
    } else $('#mcpConfig').value = '[mcp_servers.cutbot]\ncommand = "/请替换为实际路径/cutbot-harness"\nargs = ["mcp"]';
    const byId = new Map(data.providers.map(p => [p.id, p]));
    const items = data.services.map(s => ({ id: s.id, ids: s.providers, ...s.config }));
    for (const p of data.providers) {
      if (p.id.startsWith('ui-') || p.protocol === 'opencode-go-decision' || !p.adapter_available) continue;
      if (!p.configured && !data.disabled.includes(p.id)) continue;
      if (!p.default_model && !data.imports[p.id] && ['lm-studio', 'localai', 'ollama', 'llama-cpp', 'vllm'].includes(p.id)) continue;
      const ids = data.imports[p.id] || [p.id];
      const models = ids.map(id => ({ name: byId.get(id).default_model || '', vision: !!byId.get(id).default_model && byId.get(id).capabilities.vision }));
      items.push({ id: p.id, name: p.id === 'opencode-go-chat' ? 'OpenCode Go' : p.id,
        ids, models, imported: true, disabled: data.disabled.includes(p.id) });
    }
    const list = $('#providerList');
    list.replaceChildren();
    const choices = [];
    const removed = element('details', 'settings-details');
    removed.append(element('summary', 'settings-row', '已移除的外部配置'));
    for (const item of items) {
      const row = element('div', 'settings-row service-row');
      const text = element('div');
      text.append(element('strong', '', item.name));
      if (item.imported) text.append(element('small', 'hint', ' · 来自启动配置'));
      else text.append(element('small', 'hint', ' · ' + new URL(item.url).host));
      row.append(text);
      if (item.disabled) {
        if (data.editable) row.append(button('恢复', 'button compact secondary', () =>
          change({ action: 'toggle_imported', id: item.id, enabled: true })));
        removed.append(row);
        continue;
      }
      for (const id of item.ids) {
        const p = byId.get(id);
        if (p.configured && p.default_model) choices.push({ ...p, serviceName: item.name });
        text.append(element('p', 'hint', !p.configured ? '缺少密钥' : !p.default_model ? '请添加模型'
          : p.default_model + (p.capabilities.vision ? ' · 可看图' : ' · 文字')));
      }
      if (data.editable) row.append(button('管理模型', 'button compact secondary', () => edit(item)),
        button('删除服务', 'tool', () => remove(item), 'trash'));
      list.append(row);
    }
    if (!list.childElementCount) list.append(element('p', 'settings-row hint', '还没有模型服务，添加后即可在工程里选模型。'));
    if (removed.childElementCount > 1) list.append(removed);
    return choices;
  }
  return { render };
}
