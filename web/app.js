const $ = selector => document.querySelector(selector);
const state = { data: null, providers: [], preset: 'minecraft-fast', busy: false };
const TICKS = 254016000000;

async function api(path, options = {}) {
  const response = await fetch(path, {
    ...options,
    headers: { ...(options.body instanceof Uint8Array ? { 'Content-Type': 'application/octet-stream' } : options.body ? { 'Content-Type': 'application/json' } : {}), ...(options.headers || {}) },
  });
  if (response.status === 204) return null;
  const body = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(body.error || `${response.status} ${response.statusText}`);
  return body;
}

function status(message, error = false) {
  $('#status').textContent = message;
  $('#status').classList.toggle('error', error);
}

async function refresh() {
  [state.data, state.providers] = await Promise.all([api('/api/bootstrap'), api('/api/providers')]);
  renderHealth();
  renderPresets();
  renderLibrary();
  renderProject();
  renderProviders();
}

function renderHealth() {
  const health = state.data.health;
  $('#health').replaceChildren(...['filmcraft', 'effectcraft', 'cutecube'].map(key => {
    const element = document.createElement('span');
    element.className = `engine ${health[key].available ? 'online' : ''}`;
    element.textContent = key === 'cutecube' ? 'CuteCube' : key === 'filmcraft' ? 'FilmCraft' : 'EffectCraft';
    element.title = health[key].path || health[key].detail;
    return element;
  }));
}

function renderPresets() {
  if (!state.data.presets.some(preset => preset.id === state.preset)) state.preset = state.data.presets[0]?.id;
  $('#presetList').replaceChildren(...state.data.presets.map(preset => {
    const button = document.createElement('button');
    button.type = 'button';
    button.className = `preset-card ${preset.id === state.preset ? 'selected' : ''}`;
    button.innerHTML = `<strong></strong><small></small>`;
    button.querySelector('strong').textContent = preset.name;
    button.querySelector('small').textContent = preset.description;
    button.onclick = () => { state.preset = preset.id; renderPresets(); };
    return button;
  }));
}

function audioOptions(kind, builtInId) {
  const items = state.data.library.filter(item => item.kind === kind);
  return [`<option value="${builtInId}">自动匹配（内置 Demo）</option>`, ...items.map(item => `<option value="${item.id}">${escapeHtml(item.name)}</option>`)].join('');
}

function renderLibrary() {
  $('#musicSelect').innerHTML = audioOptions('music', '00000000-0000-0000-0000-000000000001');
  $('#sfxSelect').innerHTML = audioOptions('sfx', '00000000-0000-0000-0000-000000000002');
  const query = $('#librarySearch').value.trim().toLowerCase();
  const kind = $('#libraryKind').value;
  const items = state.data.library.filter(item => (kind === 'all' || item.kind === kind) && (!query || `${item.name} ${item.tags.join(' ')}`.toLowerCase().includes(query)));
  $('#libraryList').replaceChildren(...items.map(item => {
    const card = document.createElement('article');
    card.className = 'audio-item';
    const title = document.createElement('div');
    title.className = 'audio-title';
    title.innerHTML = `<strong></strong><small></small>`;
    title.querySelector('strong').textContent = `${item.kind === 'music' ? '♫' : '⌁'} ${item.name}`;
    title.querySelector('small').textContent = `${item.built_in ? '内置' : '用户导入'} · ${item.tags.join(' · ') || '无标签'}`;
    const audio = document.createElement('audio');
    audio.controls = true;
    audio.preload = 'none';
    audio.src = `/api/library/${item.id}/media`;
    card.append(title, audio);
    if (!item.built_in) {
      const remove = document.createElement('button');
      remove.className = 'icon-button';
      remove.textContent = '删除';
      remove.title = '从素材库删除';
      remove.onclick = async () => {
        if (!confirm(`删除「${item.name}」及其本机文件？`)) return;
        try { await api(`/api/library/${item.id}`, { method: 'DELETE' }); await refresh(); }
        catch (error) { status(error.message, true); }
      };
      card.append(remove);
    }
    return card;
  }));
}

function renderProject() {
  const project = state.data.project;
  $('#emptyProject').hidden = !!project;
  $('#projectView').hidden = !project || project.status !== 'ready';
  $('#projectRevision').textContent = project ? `REV ${project.revision} · ${project.status.toUpperCase()}` : 'NO PROJECT';
  $('#operations').replaceChildren(...state.data.operations.slice().reverse().map(operation => {
    const row = document.createElement('div');
    row.className = 'operation';
    row.innerHTML = `<b>R${operation.revision}</b><span></span><span>${operation.actor}</span>`;
    row.querySelector('span').textContent = operation.summary;
    return row;
  }));
  if (!project || project.status !== 'ready') {
    if (project?.status === 'failed') status(`上一次编译失败：${project.error || '未知错误'}`, true);
    return;
  }
  $('#previewVideo').src = `/api/project/artifact/preview_video?v=${project.revision}`;
  const projects = [
    { engine: 'filmcraft', title: '时间线工程', file: 'timeline.fcproj', description: '剪辑、轨道、混音、标记' },
    { engine: 'effectcraft', title: '动效工程', file: 'title.ecproj', description: '文字、关键帧、效果、合成' },
  ];
  $('#nativeProjects').replaceChildren(...projects.map(item => {
    const artifact = project.native[item.engine];
    const card = document.createElement('article');
    card.className = 'native-card';
    card.innerHTML = `<strong>${item.title} · ${item.file}</strong><code></code><div class="native-actions"><button class="button button-ghost">用 ${item.engine === 'filmcraft' ? 'FilmCraft' : 'EffectCraft'} 打开</button><a href="/api/project/artifact/${item.engine}" download="${item.file}">下载工程</a></div>`;
    card.querySelector('code').textContent = artifact?.path || '未生成';
    card.querySelector('code').title = item.description;
    card.querySelector('button').onclick = async () => {
      try { const result = await api(`/api/project/open/${item.engine}`, { method: 'POST' }); status(result.message); }
      catch (error) { status(error.message, true); }
    };
    if (item.engine === 'effectcraft') {
      const sync = document.createElement('button');
      sync.className = 'button button-ghost';
      sync.textContent = '同步动效';
      sync.title = '先保存 .ecproj 并关闭两个桌面编辑器，再重渲透明动效和时间线成片';
      sync.onclick = async () => {
        if (!confirm('请确认已保存 EffectCraft 工程，并关闭两个桌面编辑器。现在重渲并同步？')) return;
        try {
          status('正在从最新 .ecproj 重渲透明动效，并同步时间线…');
          await api('/api/project/sync/effectcraft', { method: 'POST' });
          await refresh();
          status('EffectCraft 修改已同步；旧媒体已保存在项目 history 目录。');
        } catch (error) { status(error.message, true); }
      };
      card.querySelector('.native-actions').append(sync);
    }
    return card;
  }));
}

function renderProviders() {
  const ready = state.providers.filter(provider => provider.configured && provider.adapter_available);
  $('#providerSummary').textContent = `${ready.length} 个已配置 · ${state.providers.length} 个 Provider`;
  $('#providerList').replaceChildren(...state.providers.map(provider => {
    const item = document.createElement('div');
    item.className = 'provider-item';
    const info = document.createElement('div');
    const title = document.createElement('strong');
    title.textContent = provider.id;
    const detail = document.createElement('small');
    detail.textContent = `${provider.protocol} · ${provider.default_model || '调用时指定模型'}`;
    info.append(title, detail);
    const stateLabel = document.createElement('span');
    stateLabel.className = `provider-state ${provider.configured && provider.adapter_available ? 'ready' : ''}`;
    stateLabel.textContent = !provider.adapter_available ? '需 feature' : provider.configured ? '已配置' : '未配置';
    const capabilities = document.createElement('span');
    capabilities.className = 'provider-capabilities';
    capabilities.textContent = [provider.capabilities.tool_calling ? 'TOOLS' : '', provider.capabilities.vision ? 'VISION' : '', provider.capabilities.structured_output ? 'JSON' : ''].filter(Boolean).join(' · ');
    const right = document.createElement('div');
    right.append(stateLabel, capabilities);
    item.append(info, right);
    return item;
  }));
  const selected = $('#modelProvider').value;
  $('#modelProvider').replaceChildren(...ready.map(provider => new Option(provider.id, provider.id)));
  if (ready.some(provider => provider.id === selected)) $('#modelProvider').value = selected;
  $('#generateModel').disabled = ready.length === 0;
}

$('#generateModel').onclick = async () => {
  const output = $('#modelResponse');
  output.textContent = '正在调用 Provider；等待响应…';
  $('#generateModel').disabled = true;
  try {
    const response = await api('/api/model/generate', { method: 'POST', body: JSON.stringify({
      provider: $('#modelProvider').value,
      model: $('#modelName').value,
      messages: [{ role: 'user', content: [{ type: 'text', text: $('#modelPrompt').value }] }],
      max_output_tokens: 1024,
      budget: { max_provider_calls: 1, max_output_tokens: 1024 },
    }) });
    output.textContent = `${response.text || '(无文本响应)'}\n\n${JSON.stringify({ provider: response.provider, model: response.model, tool_calls: response.tool_calls, usage: response.usage, finish_reason: response.finish_reason, request_id: response.request_id }, null, 2)}`;
  } catch (error) {
    output.textContent = `调用失败：${error.message}`;
  } finally {
    $('#generateModel').disabled = false;
  }
};

$('#generate').onclick = async () => {
  if (state.busy) return;
  state.busy = true;
  document.body.classList.add('busy');
  $('#generate').disabled = true;
  status('正在编译 EffectCraft 动效、透明视频与 FilmCraft 时间线…');
  try {
    const request = {
      name: $('#projectName').value,
      title: $('#projectTitle').value,
      brief: $('#projectBrief').value,
      preset_id: state.preset,
      music_id: $('#musicSelect').value || null,
      sfx_id: $('#sfxSelect').value || null,
      use_cutecube: $('#useCutecube').checked,
      cutecube_template_id: Number($('#cutecubeTemplate').value),
    };
    await api('/api/project/demo', { method: 'POST', body: JSON.stringify(request) });
    status('工程与成片已生成。现在可以分别打开两个原生工程继续编辑。');
    await refresh();
  } catch (error) { status(error.message, true); }
  finally {
    state.busy = false;
    document.body.classList.remove('busy');
    $('#generate').disabled = false;
  }
};

$('#addMarker').onclick = async () => {
  try {
    await api('/api/project/marker', { method: 'POST', body: JSON.stringify({
      name: $('#markerName').value,
      comment: $('#markerComment').value,
      ticks: Math.round(Number($('#markerSeconds').value) * TICKS),
    }) });
    status('审阅标记已写入 .fcproj；操作日志已新增一个 revision。');
    await refresh();
  } catch (error) { status(error.message, true); }
};

$('#audioFile').onchange = async event => {
  const file = event.target.files[0];
  if (!file) return;
  try {
    const extension = file.name.includes('.') ? file.name.split('.').pop() : 'wav';
    const query = new URLSearchParams({ kind: $('#uploadKind').value, name: file.name.replace(/\.[^.]+$/, ''), tags: $('#uploadTags').value, extension });
    status(`正在导入 ${file.name}…`);
    await api(`/api/library/upload?${query}`, { method: 'POST', body: new Uint8Array(await file.arrayBuffer()) });
    $('#uploadTags').value = '';
    event.target.value = '';
    await refresh();
    status('音频已加入本机素材库。');
  } catch (error) { status(error.message, true); }
};

$('#searchAnimations').onclick = async () => {
  try {
    const result = await api(`/api/cutecube/animations?query=${encodeURIComponent($('#projectBrief').value.split(/[，。\s]/)[0])}`);
    const container = $('#animationResults');
    container.hidden = false;
    container.replaceChildren(...(result.items || []).map(item => {
      const row = document.createElement('div');
      row.className = 'animation-item';
      row.innerHTML = `<span>#${item.id} ${escapeHtml(item.name)}</span><span>${Number(item.durationSeconds).toFixed(1)}s</span>`;
      row.title = item.description || '';
      row.onclick = () => { $('#cutecubeTemplate').value = item.id; $('#useCutecube').checked = true; };
      return row;
    }));
  } catch (error) { status(error.message, true); }
};

$('#librarySearch').oninput = renderLibrary;
$('#libraryKind').onchange = renderLibrary;
function escapeHtml(value) { const div = document.createElement('div'); div.textContent = String(value); return div.innerHTML; }
refresh().then(() => status('本机引擎与项目数据已加载。')).catch(error => status(error.message, true));
