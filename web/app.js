import { drawLayers, drawTimeline } from './native-view.js';
import { mountSubtitles } from './subtitles.js';
import { mountCovers } from './covers.js';

const $ = selector => document.querySelector(selector);
const pages = ['studio', 'subtitles', 'library', 'prompts', 'settings'];
const TICKS = 254016000000n;
const renderKinds = new Set(['project.compile', 'timeline.render', 'effectcraft.sync', 'effectcraft.title.edit']);
const state = { data: null, providers: null, preset: 'minecraft-fast', cube: null, busy: false, busyDialog: null, page: null };
const desk = { engine: 'filmcraft', key: null, request: 0, pending: new Set(), view: null, timeline: null, marker: null };
const activity = { actor: 'all', following: true, polling: false };
const motion = { plan: null, choice: null };
const compile = { job: null, timer: 0, view: 0, loading: false };
const promptBank = { items: null, selected: null, dirty: false, loading: false };
const promptPurposes = { general: '通用', planning: '剪辑方案', subtitles: '字幕校对' };
const assetNames = { gold_ingot: '金锭', diamond: '钻石', iron_ingot: '铁锭' };
const handoffHints = {
  premiere_xml: '在 Premiere Pro 中选择「文件 → 导入」。XML 引用原位置的素材，搬迁时需要重连。',
  after_effects_aep: '在 After Effects 中打开 AEP。导出前会回读合成与图层，并列出转换限制。',
  after_effects_alpha: '把已渲染的片头作为透明素材导入 After Effects。',
  capcut_mp4: '把上次导出的成片导入剪映专业版或 CapCut，作为一个独立视频素材。',
};
const workspace = $('#projectView');
const divider = $('#deskDivider');
const nativeDesk = $('#nativeDesk');
const video = $('#previewVideo');
const program = $('#programFrame');
const seek = $('#seekVideo');
const live = { session: null };
const dateFormat = new Intl.DateTimeFormat('zh-CN', { month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit' });
let toastTimer;
let pendingSeek;

function element(tag, className = '', text = '') {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text) node.textContent = text;
  return node;
}

function icon(name) {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  const use = document.createElementNS(ns, 'use');
  svg.setAttribute('class', 'icon');
  svg.setAttribute('aria-hidden', 'true');
  use.setAttribute('href', `#i-${name}`);
  svg.append(use);
  return svg;
}

function button(label, className, action, glyph) {
  const node = element('button', className);
  node.type = 'button';
  if (glyph) node.append(icon(glyph));
  if (className.startsWith('tool')) {
    node.setAttribute('aria-label', label);
    node.title = label;
  } else { node.append(label); }
  node.onclick = action;
  node.dataset.lock = '';
  return node;
}

async function api(path, options) {
  let response;
  try { response = await fetch(path, options); }
  catch { throw new Error('无法连接本机 CutBot。'); }
  if (response.status === 204) return null;
  const body = await response.json().catch(() => null);
  if (!response.ok) throw Object.assign(new Error(body?.error || `请求失败（HTTP ${response.status}）`), {
    code: body?.code, currentRevision: body?.current_revision,
  });
  return body;
}

const post = (path, body) => api(path, body === undefined ? { method: 'POST' } : {
  method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
});
const projectUrl = (project, path) => `/api/projects/${project.id}/${path}`;

function notice(selector, message = '', error = false) {
  const el = $(selector);
  el.textContent = message;
  el.classList.toggle('error', error);
  el.hidden = !message;
}

function toast(message) {
  $('#toastText').textContent = message;
  $('#toast').hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { $('#toast').hidden = true; }, 4500);
}

function setConnection(kind, label) {
  $('#connectionDot').className = `dot ${kind}`;
  $('#connectionLabel').textContent = label;
  $('#connectionStatus').hidden = kind === 'online';
}

function readyProviders() {
  return (state.providers || []).filter(provider => provider.configured && provider.adapter_available);
}

function updateControls() {
  const locked = state.busy || desk.pending.size > 0;
  for (const control of document.querySelectorAll('[data-lock], [data-compose]')) control.disabled = locked || !state.data;
  for (const tab of document.querySelectorAll('[data-native]')) tab.disabled = state.busy;
  $('#refreshSettings').disabled = locked;
  const required = [['filmcraft', 'FilmCraft CLI'], ['effectcraft', 'EffectCraft CLI'], ['ffmpeg', 'FFmpeg'], ['ffprobe', 'FFprobe']];
  const missing = state.data ? required.filter(([key]) => !state.data.health[key].available).map(([, name]) => name) : [];
  const needsSetup = missing.length > 0 && !state.data.projects.length;
  $('#emptySetup').hidden = !needsSetup;
  $('#emptyProjectHint').hidden = needsSetup;
  $('#emptySetupRequirements').textContent = missing.length ? `生成样片需要先安装 ${missing.join('、')}。` : '';
  $('#composeDependencies').hidden = !missing.length;
  $('#composeRequirements').textContent = missing.length ? `生成样片需要 ${missing.join('、')}。安装后请重新打开 CutBot。` : '';
  $('#generate').disabled = locked || compile.loading || !!compile.job || !state.preset || !!missing.length || (!!$('#motionScene').value && !motion.choice);
  $('#planMotion').disabled = locked || !state.data || !$('#motionScene').value;
  $('#generateModel').disabled = locked || !readyProviders().length;
  $('#showMarker').hidden = !!live.session || desk.engine !== 'filmcraft';
  $('#showMarker').disabled = locked || !desk.view?.sequence;
  $('#liveSource').disabled = locked || !!live.session;
  for (const control of document.querySelectorAll('[data-close]')) control.disabled = state.busyDialog?.id === control.dataset.close;
  const promptLocked = locked || !state.data || promptBank.loading || !promptBank.items;
  for (const id of ['promptTitle', 'promptPurpose', 'promptBody', 'newPrompt', 'deletePrompt']) $(`#${id}`).disabled = promptLocked;
  for (const row of document.querySelectorAll('#promptList button')) row.disabled = promptLocked;
  $('#reloadPrompts').disabled = locked || promptBank.loading;
  $('#savePrompt').disabled = promptLocked || !promptBank.dirty;
  $('#usePrompt').disabled = promptLocked || !$('#promptBody').value.trim();
}

async function work(task, dialog = null) {
  if (state.busy) return;
  state.busy = true;
  state.busyDialog = dialog;
  updateControls();
  try { await task(); }
  finally {
    state.busy = false;
    state.busyDialog = null;
    updateControls();
  }
}

async function loadWorkspace(projectId = state.data?.project?.id, { reloadNative = false } = {}) {
  const query = projectId ? `?project_id=${encodeURIComponent(projectId)}` : '';
  state.data = await api(`/api/bootstrap${query}`);
  setConnection('online', '本机服务在线');
  renderProjects();
  renderPresets();
  renderAudioSelectors();
  renderLibrary();
  renderHealth();
  updateControls();
  if (state.page === 'studio') void loadNativeView(reloadNative);
}

async function loadProviders() {
  try {
    state.providers = await api('/api/providers');
    renderProviders();
  } catch (error) { notice('#settingsStatus', `无法读取 Provider：${error.message}`, true); }
}

const subtitles = mountSubtitles({ api, notice, confirmAction, element, button });
const covers = mountCovers({ api, post, work, notice, timecode, ticksPerSecond: Number(TICKS) });

function readPage() {
  const requested = location.hash.slice(1);
  const page = pages.includes(requested) ? requested : 'studio';
  if (state.page === page) return;
  state.page = page;
  for (const name of pages) $(`#${name}Page`).hidden = name !== page;
  for (const link of document.querySelectorAll('[data-page]')) {
    if (link.dataset.page === page) link.setAttribute('aria-current', 'page');
    else link.removeAttribute('aria-current');
  }
  if (page === 'studio') {
    void loadNativeView();
    if (live.session) scheduleLive(live.session);
  } else {
    video.pause();
    if (live.session) clearTimeout(live.session.timer);
  }
  if (page !== 'library') for (const audio of document.querySelectorAll('#libraryList audio')) audio.pause();
  if (page === 'subtitles') subtitles.enter();
  else subtitles.exit();
  if (page === 'prompts' && !promptBank.items) void loadPromptBank();
  $('.content').scrollTop = 0;
  window.scrollTo(0, 0);
}

function goTo(page) {
  location.hash = page;
  readPage();
}

function renderProjects() {
  const { project, projects, presets, operations } = state.data;
  const list = $('#projectList');
  const select = $('#reviewProjectSelect');
  const markerForm = $('#markerForm');
  const mediaLoaded = video.dataset.projectId === project?.id;
  if (!mediaLoaded) {
    $('#markerDialog').close();
    markerForm.reset();
    $('#markerName').setCustomValidity('');
    $('#markerSeconds').setCustomValidity('');
    activityMessage();
    desk.marker = null;
    showExport('', false, false);
  }
  $('#projectCount').textContent = projects.length;
  $('#projectPicker').hidden = projects.length === 0;
  select.replaceChildren(...projects.map(item => new Option(`${item.name} · R${item.revision}`, item.id)));
  select.value = project?.id || '';
  list.replaceChildren(...projects.map(item => {
    const row = button('', 'project-item', () => selectProject(item.id), 'folder');
    const rev = element('code', '', `R${item.revision}`);
    rev.setAttribute('aria-hidden', 'true');
    const copy = element('span', 'project-copy');
    copy.append(element('span', 'project-name', item.name), rev);
    row.append(copy);
    row.title = `${item.name} · R${item.revision}`;
    if (item.id === project?.id) row.setAttribute('aria-current', 'true');
    return row;
  }));
  if (!projects.length) list.append(element('p', 'empty-line', '尚无工程'));

  const ready = project?.status === 'ready';
  $('#activeTitle').textContent = project?.name || '工作台';
  $('#emptyProject').hidden = ready;
  workspace.hidden = !ready;
  const revision = $('#projectRevision');
  revision.hidden = !ready;
  if (!ready) {
    $('#projectDetails').textContent = '';
    $('#emptyProjectHint').textContent = projects.length ? '可切换工程，或新建样片。' : '用标题栏的「新建样片」开始。';
    if (video.hasAttribute('src')) {
      video.removeAttribute('src');
      video.removeAttribute('poster');
      delete video.dataset.projectId;
      video.load();
    }
    if (project?.status === 'failed') notice('#studioStatus', '此工程未能通过成片验收。', true);
    return;
  }

  const motionSource = project.artifacts.some(artifact => artifact.role === 'cutecube_animation') ? 'CuteCube 亮点'
    : project.artifacts.some(artifact => artifact.role === 'effectcraft_highlight') ? 'EffectCraft 亮点' : null;
  const preset = presets.find(item => item.id === project.preset_id);
  const duration = BigInt(project.duration_ticks);
  $('#projectDetails').textContent = [preset?.name, `${decimalSeconds(duration, 3)} 秒`, motionSource].filter(Boolean).join('  ·  ');
  revision.textContent = `R${project.revision}`;
  revision.title = `已提交版本 R${project.revision}`;
  video.dataset.projectId = project.id;
  $('#downloadProjectPackage').href = projectUrl(project, 'package');
  $('#downloadProjectPackage').download = `${project.id}.cutbot.json`;
  const exportRevision = operations.findLast(operation => renderKinds.has(operation.kind))?.revision ?? project.revision;
  video.dataset.exportRevision = exportRevision;
  const file = projectUrl(project, `artifact/preview_video?v=${exportRevision}`);
  video.poster = projectUrl(project, `artifact/preview_image?v=${exportRevision}`);
  $('#effectPreview').src = projectUrl(project, `artifact/title_preview?v=${exportRevision}`);
  if (video.getAttribute('src') !== file) {
    pendingSeek = mediaLoaded ? { seconds: video.currentTime, resume: !video.paused && !video.ended } : null;
    video.src = file;
    $('#mediaFacts').textContent = '';
    seek.disabled = $('#playVideo').disabled = true;
    $('#currentTime').textContent = timecode(0);
    $('#endTime').textContent = timecode(Number(duration) / Number(TICKS));
  }
  $('#downloadVideo').href = file;
  $('#projectNotes').hidden = !project.brief.trim();
  $('#projectBriefText').textContent = project.brief;
  if (!mediaLoaded) $('#projectNotes').open = false;

  updateMonitorSource();
  renderActivity();
  renderNative(project);
}

async function selectProject(id) {
  if (id === state.data?.project?.id) { goTo('studio'); return; }
  await work(async () => {
    goTo('studio');
    notice('#studioStatus', '正在读取工程…');
    try { await loadWorkspace(id); notice('#studioStatus'); }
    catch (error) { notice('#studioStatus', error.message, true); }
  });
}

function setNativeView(engine) {
  desk.engine = engine;
  for (const view of document.querySelectorAll('[data-native]')) view.setAttribute('aria-pressed', String(view.dataset.native === engine));
  $('#filmDesk').hidden = engine !== 'filmcraft';
  $('#effectDesk').hidden = engine !== 'effectcraft';
  if (engine === 'filmcraft') closeTitleEditor();
  updateControls();
  return loadNativeView();
}

function secondsFromTicks(ticks) { return decimalSeconds(BigInt(ticks), 3); }

function seekToTicks(ticks) {
  if (live.session) {
    if (Number.isSafeInteger(ticks)) void driveLive({ action: 'seek', ticks });
    return;
  }
  const seconds = ticks / Number(TICKS);
  if (Number.isFinite(video.duration)) video.currentTime = Math.min(video.duration, seconds);
  else pendingSeek = { seconds, resume: false };
}

async function loadNativeView(force = false) {
  const project = state.data?.project;
  if (state.page !== 'studio' || project?.status !== 'ready') return;
  const engine = desk.engine;
  const session = engine === 'filmcraft' ? live.session : null;
  const key = session ? liveTimelineKey(session.status)
    : `${project.id}/${project.revision}/${engine}/${state.data.native_revisions?.[engine] || ''}`;
  if (!force && desk.key === key) return;
  const ticket = ++desk.request;
  desk.pending.add(ticket);
  desk.key = key;
  desk.view = desk.timeline = null;
  notice('#nativeStatus', '正在读取原生工程…');
  const current = () => ticket === desk.request && desk.engine === engine && state.data?.project?.id === project.id
    && (engine !== 'filmcraft' || live.session === session) && (session || state.data.project.revision === project.revision);
  $('#timeline').replaceChildren();
  $('#timelineMeta').textContent = session ? 'FilmCraft 活动序列' : '已保存的时间线';
  $('#timelineSelection').textContent = '点选片段或标记以定位。';
  $('#layerList').replaceChildren();
  $('#effectMeta').textContent = '已保存的合成';
  $('#showTitle').hidden = $('#titleHint').hidden = true;
  closeTitleEditor();
  updateControls();
  try {
    const view = await api(session ? `${livePath(session)}/timeline` : projectUrl(project, `inspect/${engine}`));
    if (!current()) return;
    if (session) {
      session.sequence = view.sequence;
      desk.key = liveTimelineKey(view.status);
    } else if (view.revision !== project.revision) {
      desk.key = null;
      notice('#nativeStatus', '已有更新的版本，请等待跟踪更新或刷新工作区。');
      return;
    }
    desk.view = view;
    if (engine === 'filmcraft') {
      const seq = view.sequence;
      const rate = seq.settings?.frame_rate;
      const fps = rate?.num ? `${rate.num}${rate.den === 1 ? '' : `/${rate.den}`} fps` : null;
      const count = [...(seq.video || []), ...(seq.audio || [])].reduce((sum, track) => sum + (track.items?.length || 0), 0);
      $('#timelineMeta').textContent = [session && '会话副本', seq.name || '活动序列', fps, `${count} 个片段`].filter(Boolean).join(' · ');
      const names = new Map([['source.mp4', '合成底片'], ['title-alpha.mov', 'EffectCraft 片头'], ['highlight-alpha.mov', 'EffectCraft 亮点']]);
      const cube = project.artifacts.find(artifact => artifact.role === 'cutecube_animation');
      if (cube) names.set(cube.path.split(/[\\/]/).pop(), `CuteCube #${cube.metadata?.template_id || '模板'}`);
      for (const audio of state.data.library) names.set(audio.path.split(/[\\/]/).pop(), audio.name);
      const operations = state.data.operations.filter(operation => operation.actor === 'ai' && (!session || operation.revision <= session.status.base_revision));
      const latest = session ? null : state.data.operations.at(-1);
      desk.timeline = drawTimeline($('#timeline'), seq, {
        element, icon, names, seconds: secondsFromTicks, seek: seekToTicks,
        agentMarkers: operations.flatMap(operation => operationMarkers(operation, seq.id)),
        agentTitle: latest?.actor === 'ai' && latest.kind === 'effectcraft.title.edit',
        select: description => { $('#timelineSelection').textContent = description; },
      });
      updateTransport();
      if (desk.marker !== null) { desk.timeline?.focusMarker(desk.marker); desk.marker = null; }
    } else {
      const comp = view.info.activeComp;
      $('#effectMeta').textContent = comp ? `${comp.name} · ${comp.width} × ${comp.height} · ${comp.duration} 秒` : '没有活动合成';
      drawLayers($('#layerList'), comp, { element });
      $('#showTitle').hidden = typeof view.editable_title !== 'string';
      $('#titleHint').hidden = !$('#showTitle').hidden;
    }
    notice('#nativeStatus');
  } catch (error) {
    if (!current()) return;
    desk.key = null;
    if (session && isDetached(error)) showExport(`${error.message} 已切到导出 MP4。`, true);
    else notice('#nativeStatus', error.code === 'data_busy' ? '工程正在写入，请在提交完成后重新读取。' : error.message, true);
  } finally {
    desk.pending.delete(ticket);
    updateControls();
  }
}

function activityMessage(message = activity.following ? '' : '已暂停自动刷新') { notice('#activityHint', message); }

function operationMarkers(operation, sequenceId) {
  if (operation.kind === 'timeline.marker.add' && operation.payload?.result) return [operation.payload.result];
  if (operation.kind === 'timeline.marker.batch' && Array.isArray(operation.payload?.results)
      && (sequenceId === undefined || sequenceId === operation.payload.request?.sequence_id)) {
    return operation.payload.results;
  }
  return [];
}

function renderActivity() {
  const operations = state.data?.operations || [];
  const rows = operations.slice().reverse().filter(op => activity.actor === 'all' || activity.actor === op.actor).map(operation => {
    const row = element('article', `operation ${operation.actor === 'ai' ? 'agent-operation' : ''}`);
    const heading = element('header', 'operation-head');
    const name = { human: '人工', system: '系统', ai: 'Agent · MCP' }[operation.actor] || operation.actor;
    const time = element('time', '', dateFormat.format(new Date(operation.created_at)));
    time.dateTime = operation.created_at;
    heading.append(element('code', '', `R${operation.revision}`), element('strong', '', name), time);
    row.append(heading, element('p', '', operation.summary));
    const title = operation.payload?.title_change;
    if (title && operation.kind === 'effectcraft.title.edit') {
      const diff = element('div', 'title-diff');
      const before = element('div', 'diff-before');
      const after = element('div', 'diff-after');
      before.append(element('span', '', '之前'), element('del', '', title.before));
      after.append(element('span', '', '之后'), element('ins', '', title.after));
      diff.append(before, after);
      row.append(diff, button('查看当前合成', 'button compact text-button operation-link', async () => {
        await setNativeView('effectcraft');
        $('#effectDesk').scrollIntoView({ block: 'nearest' });
      }, 'motion'));
    }
    for (const marker of operationMarkers(operation)) {
      if (!Number.isSafeInteger(marker.start) || marker.start < 0) continue;
      const locate = button(`定位 ${secondsFromTicks(marker.start)}s`, 'button compact text-button operation-link', async () => {
        const session = live.session;
        if (session && (operation.revision > session.status.base_revision || !session.sequence?.markers?.some(pin => pin.id === marker.id && pin.start === marker.start))) {
          showExport('当前会话副本不含这条已提交的标记，已切到导出 MP4。', false, false);
        }
        desk.marker = marker.id;
        await setNativeView('filmcraft');
        if (desk.marker !== null) {
          if (!desk.timeline?.focusMarker(marker.id)) seekToTicks(marker.start);
          desk.marker = null;
        }
        $('#timeline').scrollIntoView({ block: 'nearest' });
      }, 'marker');
      locate.title = marker.name;
      locate.setAttribute('aria-label', `定位标记 ${marker.name}，${secondsFromTicks(marker.start)} 秒`);
      row.append(locate);
    }
    return row;
  });
  $('#operations').replaceChildren(...(rows.length ? rows : [element('p', 'empty-line', activity.actor === 'ai' ? '尚无 Agent 提交。' : '暂无此类改动。')]));
  updateControls();
}

async function followProject() {
  const project = state.data?.project;
  if (!activity.following || activity.polling || state.busy || desk.pending.size || state.page !== 'studio' || document.hidden
      || project?.status !== 'ready' || document.querySelector('dialog[open]') || !$('#editTitleForm').hidden) return;
  activity.polling = true;
  try {
    const { revision, native_revisions: native } = await api(projectUrl(project, 'revision?native=true'));
    if (!activity.following || state.busy || state.page !== 'studio' || state.data.project !== project
        || !$('#editTitleForm').hidden || document.querySelector('dialog[open]')) return;
    if (revision === null) { activityMessage('本机工程有写入，等待提交…'); return; }
    if (revision !== project.revision) {
      await work(async () => {
        await loadWorkspace(project.id);
        const newOps = state.data.operations.filter(op => op.revision > project.revision);
        const agent = newOps.findLast(op => op.actor === 'ai');
        activityMessage(agent ? `Agent 已提交 R${agent.revision}` : `已读取 R${state.data.project.revision}`);
      });
    } else {
      const previous = state.data.native_revisions;
      state.data.native_revisions = native;
      const changed = previous && native ? ['filmcraft', 'effectcraft']
        .filter(engine => previous[engine] !== native[engine]) : [];
      if (changed.length) {
        const names = changed.map(engine => engine === 'filmcraft' ? 'FilmCraft' : 'EffectCraft').join('、');
        activityMessage(`检测到 ${names} 原件变化`);
        await loadNativeView();
      } else if ($('#activityHint').textContent.includes('等待提交') || $('#activityHint').textContent === '暂无法跟踪，稍后重试') {
        activityMessage();
      }
    }
  } catch { activityMessage('暂无法跟踪，稍后重试'); }
  finally { activity.polling = false; }
}

function closeTitleEditor() { $('#editTitleForm').hidden = true; }

function renderNative(project) {
  $('#nativeProjects').replaceChildren(...[
    ['filmcraft', 'FilmCraft', '.fcproj', 'film'],
    ['effectcraft', 'EffectCraft', '.ecproj', 'motion'],
  ].map(([engine, brand, extension, glyph]) => {
    const artifact = project.native[engine];
    const card = element('article', 'native-card');
    const row = element('div', 'native-main');
    const label = element('div', 'file-label');
    const filename = artifact?.path.split(/[\\/]/).pop();
    const format = element('code', '', filename || '未生成');
    format.title = artifact?.path || '未生成';
    label.append(element('h3', '', brand), format);
    row.append(icon(glyph), label);
    if (artifact) {
      const actions = element('div', 'native-actions');
      const open = button(engine === 'filmcraft' && state.data.live_filmcraft ? '打开原件' : '打开', 'button compact text-button', () => work(async () => {
        notice('#studioStatus');
        try {
          await post(projectUrl(project, `open/${engine}`));
          toast(`已请求 ${brand} 打开此工程`);
        } catch (error) { notice('#studioStatus', error.message, true); }
      }));
      open.title = engine === 'filmcraft' && state.data.live_filmcraft ? '打开已保存原件（不与监视器联动）' : `用 ${brand} 打开`;
      const save = element('a', 'tool');
      save.append(icon('download'));
      save.title = `下载 ${extension} 工程`;
      save.setAttribute('aria-label', save.title);
      save.href = projectUrl(project, `artifact/${engine}`);
      save.download = filename;
      actions.append(open, save);
      row.append(actions);
    }
    card.append(row);
    if (artifact && engine === 'filmcraft') {
      const controls = element('div', 'native-bottom');
      const render = button('重渲成片', 'button compact text-button', () => openJobDialog('render-jobs'), 'refresh');
      render.setAttribute('aria-haspopup', 'dialog');
      render.setAttribute('aria-controls', 'qaDialog');
      controls.append(render);
      card.append(controls);
    }
    if (artifact && engine === 'effectcraft') {
      const controls = element('div', 'native-bottom');
      if (project.artifacts.some(file => file.role === 'effectcraft_highlight')) {
        controls.append(element('p', 'hint', '另含 CutBot Highlight 合成'));
      }
      const sync = button('同步动效', 'button compact text-button', () => openJobDialog('effect-sync-jobs'), 'refresh');
      sync.setAttribute('aria-haspopup', 'dialog');
      sync.setAttribute('aria-controls', 'qaDialog');
      controls.append(sync);
      card.append(controls);
    }
    return card;
  }));
}

async function confirmAction(title, message, label, danger = false) {
  const dialog = $('#confirmDialog');
  if (dialog.open || state.busy) return false;
  $('#confirmTitle').textContent = title;
  $('#confirmMessage').textContent = message;
  $('#confirmAccept').textContent = label;
  $('#confirmAccept').className = `button ${danger ? 'danger' : 'primary'}`;
  dialog.returnValue = 'cancel';
  const closed = new Promise(resolve => dialog.addEventListener('close', resolve, { once: true }));
  dialog.showModal();
  await closed;
  return dialog.returnValue === 'confirm';
}

async function reloadAfterWrite(projectId, selector, message) {
  notice(selector);
  try { await loadWorkspace(projectId); toast(message); }
  catch (error) { notice(selector, `${message}，但界面未能刷新：${error.message} 请重新读取工程。`, true); }
}

async function showWriteError(selector, error, project) {
  const messages = {
    data_busy: '另一个操作占用工程，请等它结束后再试。',
    native_conflict: '原生合成已变化，或该图层不再支持直接编辑。请重新读取合成。',
    audio_in_use: '还有工程使用这段音频，不能删除。',
    revision_conflict: `工程已更新到 R${error.currentRevision}，本次未写入。请重新检查工程后再操作。`,
  };
  if (error.code === 'revision_conflict' && project) {
    try { await loadWorkspace(project.id); } catch { /* Keep the revision error visible. */ }
  }
  notice(selector, Object.hasOwn(messages, error.code) ? messages[error.code] : error.message, true);
}

function timecode(seconds) {
  const total = Number.isFinite(seconds) ? Math.max(0, Math.round(seconds * 1000)) : 0;
  const whole = Math.floor(total / 1000);
  return `${String(Math.floor(whole / 60)).padStart(2, '0')}:${String(whole % 60).padStart(2, '0')}.${String(total % 1000).padStart(3, '0')}`;
}

function decimalSeconds(ticks, places) {
  const fraction = (ticks % TICKS * 10n ** BigInt(places) / TICKS).toString().padStart(places, '0').replace(/0+$/, '');
  return `${ticks / TICKS}${fraction ? `.${fraction}` : ''}`;
}

// Playback uses browser seconds; convert the decimal entered for an edit to integer ticks.
function markerTicks(value) {
  const part = /^(\d+)(?:[.,](\d{1,9}))?$/.exec(value.trim());
  if (!part) return null;
  const fraction = part[2] || '';
  const scale = 10n ** BigInt(fraction.length);
  return BigInt(part[1]) * TICKS + (BigInt(fraction || '0') * TICKS + scale / 2n) / scale;
}

const livePath = ({ status }) => `/api/projects/${status.project_id}/live/${status.session_id}`;
const liveTimelineKey = status => `live/${status.session_id}/${status.active_sequence}/${status.native_revision}`;
const isDetached = error => error.code === 'live_closed' || error.code === 'live_switched';

function updateMonitorSource() {
  const status = live.session?.status;
  $('#monitorSources').hidden = !state.data?.live_filmcraft;
  $('#exportLabel').hidden = !!state.data?.live_filmcraft;
  $('#liveSource').setAttribute('aria-pressed', String(!!status));
  $('#exportSource').setAttribute('aria-pressed', String(!status));
  video.hidden = $('#muteVideo').hidden = $('#downloadVideo').hidden = !!status;
  program.hidden = $('#liveHint').hidden = !status;
  seek.setAttribute('aria-label', status ? 'FilmCraft 播放位置' : '进度');
  $('#mediaRevision').textContent = status ? `副本自 R${status.base_revision}` : (video.dataset.exportRevision ? `导出 R${video.dataset.exportRevision}` : '上次导出');
  $('#mediaFacts').textContent = status?.dirty ? '有未保存修改' : '';
  $('#mediaFacts').classList.toggle('unsaved', !!status?.dirty);
  const revision = state.data?.project?.revision;
  if (status) $('#liveHint').textContent = `Program 定时取帧 · 无音频 · 只保存副本${revision > status.base_revision ? ` · 原件已到 R${revision}` : ''}`;
  updateTransport();
}

function showExport(message = '', error = false, reload = true) {
  const previous = live.session;
  if (previous) {
    live.session = null;
    clearTimeout(previous.timer);
    previous.capture?.abort();
    program.width = program.height = 1;
    if (document.fullscreenElement === program) document.exitFullscreen().catch(() => {});
    if (desk.engine === 'filmcraft') {
      ++desk.request;
      desk.key = desk.view = desk.timeline = null;
    }
  }
  notice('#monitorNotice', message, error);
  updateMonitorSource();
  updateControls();
  if (previous && reload && desk.engine === 'filmcraft') void loadNativeView();
}

function startLive() {
  const project = state.data?.project;
  if (live.session || !state.data?.live_filmcraft || project?.status !== 'ready') return;
  return work(async () => {
    notice('#monitorNotice', '正在 FilmCraft 打开预览副本，原工程不变…');
    try {
      const status = await post(projectUrl(project, 'live'), { expected_revision: project.revision });
      video.pause();
      desk.marker = null;
      const session = { status, capture: null, sequence: null, hasFrame: false, moving: false, scrub: null };
      live.session = session;
      updateMonitorSource();
      notice('#monitorNotice', '已连接 FilmCraft，正在读取 Program 面板…');
      void setNativeView('filmcraft');
      scheduleLive(session);
    } catch (error) { await showWriteError('#monitorNotice', error, project); }
  });
}

function canCapture(session) { return live.session === session && state.page === 'studio' && !document.hidden && !session.moving; }

function scheduleLive(session, delay = 0) {
  clearTimeout(session.timer);
  if (!session.capture && canCapture(session)) session.timer = setTimeout(() => captureLive(session), delay);
}

function applyLiveStatus(session, status) {
  if (status.active_sequence !== session.status.active_sequence) session.sequence = null;
  session.status = status;
  updateMonitorSource();
  if (!desk.pending.size) void loadNativeView();
}

async function captureLive(session) {
  if (!canCapture(session) || session.capture) return;
  session.capture = new AbortController();
  let frame;
  try {
    const response = await fetch(`${livePath(session)}/frame`, { cache: 'no-store', signal: session.capture.signal });
    if (!response.ok) {
      const body = await response.json().catch(() => null);
      throw new Error(body?.error || 'FilmCraft 没有返回 Program 画面。');
    }
    const status = JSON.parse(response.headers.get('x-cutbot-live-state'));
    if (status?.session_id !== session.status.session_id || status.project_id !== session.status.project_id) throw new Error('收到不同会话的画面。');
    frame = await createImageBitmap(await response.blob());
    if (!canCapture(session)) return;
    if (program.width !== frame.width || program.height !== frame.height) {
      program.width = frame.width;
      program.height = frame.height;
    }
    program.getContext('2d').drawImage(frame, 0, 0);
    session.hasFrame = true;
    if (!session.transportError) notice('#monitorNotice');
    applyLiveStatus(session, status);
  } catch (error) {
    if (live.session === session) showExport(`${error.message} 已切到导出 MP4。原生窗口未关闭。`, true);
  } finally {
    frame?.close();
    session.capture = null;
    scheduleLive(session, session.status.playing ? 100 : 600);
  }
}

async function driveLive(action, expectedSequence = live.session?.status.active_sequence) {
  const session = live.session;
  if (!session || session.moving || session.status.active_sequence !== expectedSequence) return;
  session.moving = true;
  session.transportError = false;
  updateTransport();
  try {
    const status = await post(`${livePath(session)}/transport`, { expected_sequence: expectedSequence, transport: action });
    if (live.session === session) {
      notice('#monitorNotice');
      applyLiveStatus(session, status);
    }
  } catch (error) {
    if (live.session === session) {
      if (isDetached(error)) showExport(`${error.message} 已切到导出 MP4。`, true);
      else { session.transportError = true; notice('#monitorNotice', error.message, true); }
    }
  } finally {
    session.moving = false;
    if (live.session === session) updateTransport();
    scheduleLive(session);
  }
}

function seekStep(sequence) {
  const rate = sequence?.settings?.frame_rate;
  if (!Number.isSafeInteger(rate?.num) || rate.num <= 0 || !Number.isSafeInteger(rate?.den) || rate.den <= 0) return '1';
  const dividend = TICKS * BigInt(rate.den);
  return dividend % BigInt(rate.num) === 0n ? String(dividend / BigInt(rate.num)) : '1';
}

function updateSeekTrack() {
  seek.setAttribute('aria-valuetext', $('#currentTime').textContent);
  seek.style.setProperty('--progress', `${seek.disabled ? 0 : seek.valueAsNumber / Number(seek.max) * 100}%`);
}

function updateTransport() {
  const session = live.session;
  if (session) {
    const end = session.sequence?.duration;
    const endValid = Number.isSafeInteger(end) && end > 0;
    const ticks = session.scrub?.sequence === session.status.active_sequence ? session.scrub.ticks : session.status.playhead_ticks;
    seek.step = seekStep(session.sequence);
    seek.max = endValid ? end : 1;
    seek.value = ticks;
    seek.disabled = !endValid || session.moving;
    $('#playVideo').disabled = session.moving;
    $('#fullVideo').disabled = !session.hasFrame || !document.fullscreenEnabled;
    $('#currentTime').textContent = timecode(ticks / Number(TICKS));
    $('#endTime').textContent = endValid ? timecode(end / Number(TICKS)) : '—';
    desk.timeline?.play(ticks);
    desk.timeline?.nativeSelection(session.status.selected_clips);
    updateSeekTrack();
    setPlayButton(session.status.playing);
    return;
  }
  seek.step = '0.001';
  const hasMedia = Number.isFinite(video.duration) && video.duration > 0 && !video.error;
  $('#playVideo').disabled = seek.disabled = !hasMedia;
  $('#fullVideo').disabled = !hasMedia || !document.fullscreenEnabled;
  if (hasMedia) {
    seek.max = video.duration;
    seek.value = video.currentTime;
    $('#endTime').textContent = timecode(video.duration);
    if (video.videoWidth) $('#mediaFacts').textContent = `${video.videoWidth} × ${video.videoHeight}`;
  }
  $('#currentTime').textContent = timecode(video.currentTime);
  desk.timeline?.play(video.currentTime * Number(TICKS));
  updateSeekTrack();
  setPlayButton(!video.paused && !video.ended);
  const mute = $('#muteVideo');
  mute.title = video.muted ? '取消静音' : '静音';
  mute.setAttribute('aria-label', mute.title);
  mute.setAttribute('aria-pressed', String(video.muted));
  mute.querySelector('use').setAttribute('href', video.muted ? '#i-muted' : '#i-volume');
}

function setPlayButton(playing) {
  const toggle = $('#playVideo');
  toggle.title = playing ? '暂停' : '播放';
  toggle.setAttribute('aria-label', toggle.title);
  toggle.querySelector('use').setAttribute('href', playing ? '#i-pause' : '#i-play');
}

function togglePlayback() {
  if (live.session) {
    void driveLive({ action: live.session.status.playing ? 'pause' : 'play' });
    return;
  }
  if ($('#playVideo').disabled) return;
  if (video.paused || video.ended) {
    video.play().catch(error => {
      if (error.name !== 'AbortError') notice('#studioStatus', '无法在此窗口播放 MP4，可以下载到本机播放器查看。', true);
    });
  } else video.pause();
}

function usePlayhead() {
  const project = state.data?.project;
  if (!project) return;
  const exactEnd = BigInt(project.duration_ticks);
  const position = markerTicks(Math.max(0, video.currentTime).toFixed(6));
  $('#markerSeconds').value = decimalSeconds(position < exactEnd ? position : exactEnd, 9);
  $('#markerSeconds').setCustomValidity('');
}

function renderPresets() {
  const presets = state.data.presets;
  if (!presets.some(item => item.id === state.preset)) state.preset = presets[0]?.id;
  $('#presetList').replaceChildren(...presets.map(preset => {
    const item = button('', 'preset-card', () => {
      if (state.preset !== preset.id) resetMotionPlan();
      state.preset = preset.id;
      for (const option of document.querySelectorAll('.preset-card')) option.setAttribute('aria-pressed', String(option.dataset.preset === state.preset));
    });
    item.dataset.preset = preset.id;
    item.setAttribute('aria-pressed', String(preset.id === state.preset));
    item.append(element('strong', '', preset.name), element('small', '', preset.description));
    return item;
  }));
}

function renderAudioSelectors() {
  for (const [kind, selector] of [['music', '#musicSelect'], ['sfx', '#sfxSelect']]) {
    const select = $(selector);
    const previous = select.value;
    const items = state.data.library.filter(item => item.kind === kind && !item.built_in);
    select.replaceChildren(new Option('使用内置音频', ''), ...items.map(item => new Option(item.name, item.id)));
    if (items.some(item => item.id === previous)) select.value = previous;
  }
}

function renderLibrary() {
  if (!state.data) return;
  const { library } = state.data;
  const search = $('#librarySearch').value.trim().toLowerCase();
  const kind = $('#libraryKind').value;
  const items = library.filter(item => (kind === 'all' || item.kind === kind) && `${item.name} ${item.tags.join(' ')}`.toLowerCase().includes(search));
  $('#libraryCount').textContent = `${items.length} 项`;
  $('#libraryList').replaceChildren(...items.map(item => {
    const card = element('article', 'audio-item');
    const info = element('div', 'audio-info');
    const glyph = element('span', `audio-glyph ${item.kind}`);
    glyph.append(icon(item.kind === 'music' ? 'music' : 'sound'));
    const label = element('div', 'audio-label');
    label.append(element('h3', '', item.name), element('p', '', [item.kind === 'music' ? '配乐' : '音效', item.built_in ? '内置' : '已导入', ...item.tags].join(' · ')));
    info.append(glyph, label);
    const audio = element('audio');
    audio.controls = true;
    audio.preload = 'none';
    audio.src = `/api/library/${item.id}/media`;
    audio.setAttribute('aria-label', `试听 ${item.name}`);
    audio.onplay = () => {
      for (const other of document.querySelectorAll('#libraryList audio')) if (audio !== other) other.pause();
    };
    card.append(info, audio);
    if (!item.built_in) card.append(button(`删除 ${item.name}`, 'tool remove-audio', () => removeAudio(item), 'trash'));
    return card;
  }));
  if (!items.length) $('#libraryList').append(element('p', 'empty-line', library.length ? '没有匹配的音频。' : '还没有音频。'));
  updateControls();
}

async function removeAudio(item) {
  if (!await confirmAction('删除音频', `删除「${item.name}」及其本机副本？正在被工程引用的文件不会被删除。`, '删除', true)) return;
  await work(async () => {
    notice('#libraryStatus');
    try {
      await api(`/api/library/${item.id}`, { method: 'DELETE' });
      await reloadAfterWrite(undefined, '#libraryStatus', '已从本机素材库删除');
    } catch (error) { await showWriteError('#libraryStatus', error); }
  });
}

function renderPromptBank() {
  const items = promptBank.items || [];
  const query = $('#promptSearch').value.trim().toLowerCase();
  const filtered = items.filter(entry => `${entry.draft.title} ${promptPurposes[entry.draft.purpose]}`.toLowerCase().includes(query))
    .sort((a, b) => b.updated_at.localeCompare(a.updated_at));
  $('#promptCount').textContent = `· ${items.length}`;
  const rows = filtered.map(entry => {
    const row = button('', 'prompt-row', () => switchPrompt(entry));
    if (entry.id === promptBank.selected?.id) row.setAttribute('aria-current', 'true');
    row.append(element('strong', '', entry.draft.title), element('span', 'hint', `${promptPurposes[entry.draft.purpose]} · R${entry.revision}`));
    return row;
  });
  $('#promptList').replaceChildren(...(rows.length ? rows : [element('p', 'empty-line', promptBank.loading ? '正在读取…' : items.length ? '未找到匹配提示词。' : '暂无提示词。可在右侧写下第一条。')]));
  updateControls();
}

function editPrompt(entry) {
  promptBank.selected = entry;
  promptBank.dirty = false;
  $('#promptEditorTitle').textContent = entry ? '编辑提示词' : '新建提示词';
  $('#promptVersion').textContent = entry ? `R${entry.revision} · 本机` : '未保存';
  $('#promptTitle').value = entry?.draft.title ?? '';
  $('#promptPurpose').value = entry?.draft.purpose ?? 'general';
  $('#promptBody').value = entry?.draft.body ?? '';
  $('#deletePrompt').hidden = !entry;
  renderPromptBank();
}

const discardPrompt = () => !promptBank.dirty || confirmAction('放弃未保存修改？', '已保存的提示词不受影响。', '放弃草稿');

async function switchPrompt(entry) {
  if (state.busy || (entry && entry.id === promptBank.selected?.id) || !await discardPrompt()) return;
  notice('#promptStatus');
  editPrompt(entry);
  $('#promptTitle').focus();
}

async function loadPromptBank() {
  if (promptBank.loading) return;
  promptBank.loading = true;
  notice('#promptStatus');
  renderPromptBank();
  try {
    promptBank.items = await api('/api/prompts', { cache: 'no-store' });
    editPrompt(promptBank.items.find(entry => entry.id === promptBank.selected?.id) ?? null);
  } catch (error) { notice('#promptStatus', error.message, true); }
  finally { promptBank.loading = false; renderPromptBank(); }
}

const promptRequest = (path, method, data) => api(path, { method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(data) });

function renderHealth() {
  const health = state.data.health;
  const cube = health.cutecube.configured ? state.cube || health.cutecube : health.cutecube;
  const labels = { not_configured: '未配置', unchecked: '未检查连接', reachable: '已连通', unreachable: '未连通',
    missing: '未找到 CLI', not_runnable: 'CLI 无法运行', flatpak_only: '仅 Flatpak' };
  const sources = { override: '手动指定', path: 'PATH', native_install: '系统安装目录', snap: 'Snap', workspace: '工作区' };
  $('#health').replaceChildren(...[
    ['FilmCraft', '原生时间线', health.filmcraft],
    ['EffectCraft', '动效合成', health.effectcraft],
    ['PhotoCraft', '图层封面', health.photocraft],
    ['FFmpeg', '媒体编解码', health.ffmpeg],
    ['FFprobe', '成片校验', health.ffprobe],
    ['CuteCube', '动效模板', cube],
  ].map(([name, purpose, item]) => {
    const row = element('div', 'engine settings-row');
    const copy = element('div', 'engine-copy');
    const install = item.available ? sources[item.source] : item.desktop_available ? '桌面版已找到' : null;
    copy.append(element('strong', '', name), element('small', '', [purpose, install].filter(Boolean).join(' · ')));
    const status = element('span', 'engine-state');
    const dot = item.available ? 'online' : ['unreachable', 'not_runnable'].includes(item.status) ? 'problem' : '';
    const label = item.version ? `CLI ${item.version}` : labels[item.status] || (item.available ? '已找到' : '未找到');
    status.append(element('i', `dot ${dot}`), label);
    row.title = [item.path, item.detail].filter(Boolean).join('\n');
    row.append(copy, status);
    if (name === 'CuteCube' && item.configured) row.append(button('检查连接', 'button compact secondary', () => work(async () => {
      notice('#settingsStatus', '正在检查 CuteCube MCP…');
      try {
        state.cube = await api('/api/cutecube/health');
        renderHealth();
        notice('#settingsStatus', state.cube.available ? 'CuteCube MCP 已完成认证检查。' : '未能确认 CuteCube MCP 连通，请检查服务与本机配置。', !state.cube.available);
      } catch (error) { notice('#settingsStatus', error.message, true); }
    })));
    return row;
  }));
}

function renderProviders() {
  const ready = readyProviders();
  $('#providerSummary').textContent = `${ready.length} 个已配置 / ${state.providers.length} 个`;
  $('#providerList').replaceChildren(...state.providers.map(provider => {
    const item = element('article', 'provider-item');
    const head = element('header');
    const ready = provider.configured && provider.adapter_available;
    const status = !provider.adapter_available ? '适配器未启用' : !provider.enabled ? '停用' : ready ? '已配置' : '未配置';
    head.append(element('strong', '', provider.id), element('span', `provider-state ${ready ? 'ready' : ''}`, status));
    const capabilities = [['tool_calling', '工具'], ['vision', '视觉'], ['structured_output', '结构化输出']]
      .filter(([key]) => provider.capabilities[key]).map(([, label]) => label);
    item.append(head, element('small', '', `${provider.protocol} · ${provider.default_model || '调用时指定模型'}`),
      element('small', '', `声明能力：${capabilities.join(' / ') || '文本'} · 未在此验证模型`));
    return item;
  }));
  const selected = $('#modelProvider').value;
  $('#modelProvider').replaceChildren(...(ready.length ? ready.map(provider => new Option(provider.id, provider.id)) : [new Option('没有已配置的 Provider', '')]));
  if (ready.some(provider => provider.id === selected)) $('#modelProvider').value = selected;
}

// Desktop splitter only changes the visible panel sizes, never the project.
function dividerLimits() {
  const styles = getComputedStyle(workspace);
  const size = name => parseFloat(styles.getPropertyValue(name));
  const min = size('--desk-min');
  return { min, max: Math.max(min, workspace.clientHeight - size('--viewer-min') - size('--split-size')) };
}

function describeDivider() {
  if (!divider.offsetHeight) return;
  const { min, max } = dividerLimits();
  const height = nativeDesk.offsetHeight;
  divider.setAttribute('aria-valuemin', min);
  divider.setAttribute('aria-valuemax', max);
  divider.setAttribute('aria-valuenow', height);
  divider.setAttribute('aria-valuetext', `${height} 像素`);
}

function resizeDesk(height) {
  const { min, max } = dividerLimits();
  workspace.style.setProperty('--desk-height', `${Math.max(min, Math.min(max, height))}px`);
}

const deskResize = new ResizeObserver(describeDivider);
deskResize.observe(workspace);
deskResize.observe(nativeDesk);
let splitDrag;
divider.onpointerdown = event => {
  if (event.button !== 0 || !event.isPrimary) return;
  divider.focus({ preventScroll: true });
  divider.setPointerCapture(event.pointerId);
  splitDrag = { id: event.pointerId, start: event.clientY, height: nativeDesk.offsetHeight };
};
divider.onpointermove = event => {
  if (splitDrag?.id === event.pointerId) resizeDesk(splitDrag.height + splitDrag.start - event.clientY);
};
divider.onlostpointercapture = () => { splitDrag = null; };
function resetDeskSize() { workspace.style.removeProperty('--desk-height'); }

divider.ondblclick = resetDeskSize;
divider.onkeydown = event => {
  if (event.key === 'Enter') { event.preventDefault(); resetDeskSize(); return; }
  const { min, max } = dividerLimits();
  const height = { ArrowUp: nativeDesk.offsetHeight + 20, ArrowDown: nativeDesk.offsetHeight - 20, Home: min, End: max }[event.key];
  if (typeof height !== 'number') return;
  event.preventDefault();
  resizeDesk(height);
};

// Project navigation and playback.
window.addEventListener('hashchange', readPage);
$('#reviewProjectSelect').onchange = event => {
  const requested = event.target.value;
  event.target.value = state.data?.project?.id || '';
  void selectProject(requested);
};
for (const event of ['durationchange', 'emptied', 'timeupdate', 'play', 'pause', 'ended', 'volumechange']) video.addEventListener(event, updateTransport);
video.addEventListener('loadedmetadata', () => {
  const previous = pendingSeek;
  pendingSeek = null;
  if (previous) {
    video.currentTime = Math.min(video.duration, previous.seconds);
    if (previous.resume && state.page === 'studio' && !live.session) video.play().catch(() => {});
  }
  updateTransport();
});
video.addEventListener('error', () => {
  updateTransport();
  if (!live.session) notice('#studioStatus', '无法读取此工程的预览视频。可以尝试下载，或在原生编辑器中打开。', true);
});
$('#playVideo').onclick = video.onclick = togglePlayback;
window.addEventListener('keydown', event => {
  if (event.code === 'Space' && !event.repeat && event.target === document.body && state.page === 'studio'
      && !$('#playVideo').disabled && !document.querySelector('dialog[open]')) {
    event.preventDefault();
    togglePlayback();
  }
});
seek.oninput = () => {
  if (seek.disabled) return;
  const session = live.session;
  if (!session) video.currentTime = seek.valueAsNumber;
  else {
    const sequence = session.scrub?.sequence ?? session.status.active_sequence;
    session.scrub = { sequence, ticks: seek.valueAsNumber };
    updateTransport();
  }
};
seek.onchange = () => {
  const session = live.session;
  if (!session) return;
  const scrub = session.scrub;
  session.scrub = null;
  if (scrub?.sequence === session.status.active_sequence && Number.isSafeInteger(scrub.ticks)) {
    void driveLive({ action: 'seek', ticks: scrub.ticks }, scrub.sequence);
  } else updateTransport();
};
seek.onpointercancel = () => { if (live.session) { live.session.scrub = null; updateTransport(); } };
$('#muteVideo').onclick = () => { video.muted = !video.muted; };
$('#fullVideo').onclick = () => (live.session ? program : video).requestFullscreen().catch(() => toast('无法进入全屏'));
$('#showCovers').onclick = () => {
  const project = state.data?.project;
  if (project?.status !== 'ready') return;
  video.pause();
  const ticks = !live.session && !video.seeking && Number.isFinite(video.duration) && video.duration > 0 && !video.error
    ? markerTicks(video.currentTime.toFixed(9)) : null;
  covers.open({ projectId: project.id, projectName: project.name, revision: project.revision,
    exportRevision: Number(video.dataset.exportRevision),
    ticks: ticks === null ? null : Number(ticks < BigInt(project.duration_ticks) ? ticks : BigInt(project.duration_ticks)),
    health: state.data.health.photocraft });
};
$('#liveSource').onclick = startLive;
$('#exportSource').onclick = () => showExport();
document.addEventListener('visibilitychange', () => { if (live.session) scheduleLive(live.session); });
$('#showMarker').onclick = () => {
  if (live.session) return;
  usePlayhead();
  notice('#markerStatus');
  $('#markerDialog').showModal();
};
$('#usePlayhead').onclick = usePlayhead;
$('#markerSeconds').oninput = event => event.target.setCustomValidity('');
$('#markerName').oninput = event => event.target.setCustomValidity('');
for (const tab of document.querySelectorAll('[data-native]')) tab.onclick = () => setNativeView(tab.dataset.native);
$('#reloadNative').onclick = () => work(async () => {
  const project = state.data?.project;
  if (!project) return;
  try { await loadWorkspace(project.id, { reloadNative: true }); }
  catch (error) { notice('#nativeStatus', error.message, true); }
});
$('#showTitle').onclick = () => {
  if (typeof desk.view?.editable_title !== 'string') return;
  const field = $('#editTitleText');
  field.value = desk.view.editable_title;
  field.setCustomValidity('');
  $('#editTitleForm').hidden = false;
  field.select();
};
$('#cancelTitle').onclick = closeTitleEditor;
$('#editTitleText').oninput = event => event.target.setCustomValidity('');
$('#editTitleForm').onsubmit = async event => {
  event.preventDefault();
  const project = state.data?.project;
  const before = desk.view?.editable_title;
  if (!project || typeof before !== 'string') return;
  const field = $('#editTitleText');
  const title = field.value.trim();
  if (!title || title === before || new TextEncoder().encode(title).length > 160) {
    field.setCustomValidity('请输入不同的片头文字（最多 160 字节）。');
    field.reportValidity();
    return;
  }
  if (!await confirmAction('应用片头文字', '请先保存并关闭 FilmCraft 和 EffectCraft 中的此工程。确认后会写入原生文字、重渲片头并验收成片。', '应用并重渲')) return;
  await work(async () => {
    notice('#nativeStatus', '正在修改 .ecproj、重渲并检查成片…');
    try {
      const updated = await post(projectUrl(project, 'effectcraft/title'), { expected_revision: project.revision, expected_title: before, title });
      closeTitleEditor();
      await reloadAfterWrite(project.id, '#studioStatus', `片头已写入 .ecproj · R${updated.revision}`);
    } catch (error) { await showWriteError('#studioStatus', error, project); }
    finally { if (desk.view) notice('#nativeStatus'); }
  });
};
for (const filter of document.querySelectorAll('[data-actor]')) filter.onclick = () => {
  activity.actor = filter.dataset.actor;
  for (const option of document.querySelectorAll('[data-actor]')) option.setAttribute('aria-pressed', String(option === filter));
  renderActivity();
};
$('#followChanges').onclick = event => {
  activity.following = !activity.following;
  event.currentTarget.setAttribute('aria-checked', String(activity.following));
  activityMessage();
  if (activity.following) void followProject();
};
setInterval(followProject, 2200);
$('#markerForm').onsubmit = event => {
  event.preventDefault();
  const project = state.data?.project;
  if (!project || live.session) return;
  const field = $('#markerSeconds');
  const name = $('#markerName').value.trim();
  const ticks = markerTicks(field.value);
  if (!name) {
    $('#markerName').setCustomValidity('请输入标记名称。');
    $('#markerName').reportValidity();
    return;
  }
  if (ticks === null || ticks > BigInt(project.duration_ticks) || ticks > BigInt(Number.MAX_SAFE_INTEGER)) {
    field.setCustomValidity(`请输入 0 到 ${decimalSeconds(BigInt(project.duration_ticks), 9)} 之间的秒数（最多 9 位小数）。`);
    field.reportValidity();
    return;
  }
  void work(async () => {
    notice('#markerStatus', '正在写入原生时间线…');
    try {
      const result = await post(projectUrl(project, 'marker'), { expected_revision: project.revision, name, comment: $('#markerComment').value.trim(), ticks: Number(ticks) });
      $('#markerForm').reset();
      $('#markerDialog').close();
      await reloadAfterWrite(project.id, '#studioStatus', `标记已写入 .fcproj · R${result.revision}`);
    } catch (error) { await showWriteError('#markerStatus', error, project); }
  }, $('#markerDialog'));
};

$('#promptSearch').oninput = renderPromptBank;
$('#newPrompt').onclick = () => switchPrompt(null);
$('#reloadPrompts').onclick = async () => { if (await discardPrompt()) await loadPromptBank(); };
$('#promptForm').oninput = () => {
  promptBank.dirty = true;
  $('#promptVersion').textContent = '有未保存修改';
  updateControls();
};
$('#promptForm').onsubmit = event => {
  event.preventDefault();
  if (!promptBank.items || !promptBank.dirty) return;
  const entry = promptBank.selected;
  const draft = { title: $('#promptTitle').value, purpose: $('#promptPurpose').value, body: $('#promptBody').value };
  void work(async () => {
    try {
      const saved = entry ? await promptRequest(`/api/prompts/${entry.id}`, 'PUT', { expected_revision: entry.revision, draft }) : await post('/api/prompts', draft);
      promptBank.items = [...promptBank.items.filter(item => item.id !== saved.id), saved];
      editPrompt(saved);
      notice('#promptStatus');
      toast('提示词已保存在本机');
    } catch (error) { notice('#promptStatus', error.message, true); }
  });
};
$('#deletePrompt').onclick = async () => {
  const entry = promptBank.selected;
  if (!entry || !await confirmAction('删除提示词', `删除「${entry.draft.title}」并放弃当前表单内容？`, '删除', true)) return;
  await work(async () => {
    try {
      await promptRequest(`/api/prompts/${entry.id}`, 'DELETE', { expected_revision: entry.revision });
      promptBank.items = promptBank.items.filter(item => item.id !== entry.id);
      editPrompt(null);
      notice('#promptStatus');
    } catch (error) { notice('#promptStatus', error.message, true); }
  });
};
$('#usePrompt').onclick = () => {
  $('#modelPrompt').value = $('#promptBody').value;
  $('#modelConsole').open = true;
  goTo('settings');
  $('#modelPrompt').focus();
  toast('已填入测试表单，未调用模型');
};

// Modal actions keep project and write context unchanged until the request finishes.
const qaDialog = $('#qaDialog');
const qaSubtitle = $('#qaSubtitle');
const qaStart = $('#startQa');
const qaCancel = $('#cancelQa');
const qaLabels = {
  native_timeline: '原生时间线', offline_media: '离线素材', video_export: '成片规格',
  alpha: '透明通道', loudness: '响度', subtitle_boundaries: '字幕边界', export_warnings: '导出警告',
};
const qaOutcomes = { pass: '通过', warning: '有警告', error: '有问题', skipped: '已跳过' };
const jobLabels = {
  qa: { heading: '技术验收', start: '开始验收', queued: '等待验收', running: '正在验收', failed: '验收任务失败' },
  'render-jobs': { heading: '重渲成片', start: '开始重渲', queued: '等待重渲', running: '正在重渲并验收成片', failed: '重渲失败' },
  'effect-sync-jobs': { heading: '同步动效', start: '开始同步', queued: '等待同步', running: '正在重渲动效并验收成片', failed: '同步失败' },
};
let qaProject = null, qaJob = null, qaTimer;

function showQaJob(project, job) {
  if (!qaDialog.open || qaProject !== project) return;
  clearTimeout(qaTimer);
  qaJob = job;
  const running = job && ['queued', 'running'].includes(job.state);
  const report = job?.report;
  const render = project.route !== 'qa';
  qaStart.disabled = !!running;
  qaSubtitle.disabled = !!running;
  qaCancel.hidden = !running || job?.publishing === true;
  qaCancel.disabled = job?.cancel_requested === true;
  const statuses = {
    ...jobLabels[project.route],
    running: job?.publishing ? '正在发布成片' : jobLabels[project.route].running,
    cancelled: '任务已取消', timed_out: '任务超时',
  };
  const status = report ? (render ? `已发布 R${report.revision}` : report.passed ? '验收通过' : '验收发现问题') : statuses[job?.state];
  notice('#qaStatus', job ? `R${job.request.expected_revision} · ${job.cancel_requested && running ? '正在取消' : status || '正在读取'}${job.error ? ` · ${job.error}` : ''}` : '',
    job?.state === 'failed' || job?.state === 'timed_out' || report?.passed === false);
  $('#qaChecks').replaceChildren(...(report?.checks || []).map(check => {
    const details = element('details', 'advanced');
    details.append(element('summary', '', `${qaLabels[check.code]} · ${qaOutcomes[check.outcome]}`), element('pre', '', JSON.stringify(check.details, null, 2)));
    return details;
  }));
  if (running) qaTimer = setTimeout(() => pollQa(project, job.id), 750);
  if (render && report && report.revision > project.revision && state.data?.project?.id === project.id) {
    qaStart.disabled = true;
    void work(async () => {
      try {
        await loadWorkspace(project.id);
        if (qaDialog.open && qaProject === project) {
          project.revision = state.data.project.revision;
          $('#qaProject').textContent = `${project.name} · R${project.revision}`;
        }
      } catch (error) {
        if (qaDialog.open && qaProject === project) notice('#qaStatus', error.message, true);
      } finally {
        if (qaDialog.open && qaProject === project) qaStart.disabled = false;
      }
    });
  }
}

async function pollQa(project, id) {
  if (!qaDialog.open || qaProject !== project) return;
  try { showQaJob(project, await api(projectUrl(project, `${project.route}/${id}`))); }
  catch (error) {
    if (qaDialog.open && qaProject === project) {
      notice('#qaStatus', error.message, true);
      qaTimer = setTimeout(() => pollQa(project, id), 1500);
    }
  }
}

async function openJobDialog(route) {
  const active = state.data?.project;
  if (!active || state.busy || qaDialog.open) return;
  const project = { id: active.id, name: active.name, revision: active.revision, route };
  const render = route !== 'qa';
  qaProject = project;
  $('#qaHeading').textContent = jobLabels[route].heading;
  qaStart.textContent = jobLabels[route].start;
  $('#qaSubtitleField').hidden = render;
  $('#effectSyncHint').hidden = route !== 'effect-sync-jobs';
  qaSubtitle.replaceChildren(new Option('本次跳过字幕检查', ''));
  $('#qaProject').textContent = `${project.name} · R${project.revision}`;
  qaDialog.showModal();
  showQaJob(project, null);
  qaStart.disabled = true;
  const [latest, reviews] = await Promise.allSettled([
    api(projectUrl(project, route)),
    render ? Promise.resolve({ reviews: [] }) : api('/api/subtitles'),
  ]);
  if (!qaDialog.open || qaProject !== project) return;
  if (reviews.status === 'fulfilled') for (const review of reviews.value.reviews) {
    qaSubtitle.add(new Option(review.name, review.id));
  }
  showQaJob(project, latest.status === 'fulfilled' ? latest.value : null);
  if (latest.status === 'rejected') notice('#qaStatus', latest.reason.message, true);
}

$('#showQa').onclick = () => openJobDialog('qa');

qaStart.onclick = async () => {
  const project = qaProject;
  qaStart.disabled = true;
  const request = { expected_revision: project.revision };
  if (project.route === 'qa') request.subtitle_id = qaSubtitle.value || null;
  try { showQaJob(project, await post(projectUrl(project, project.route), request)); } catch (error) {
    if (qaDialog.open && qaProject === project) {
      qaStart.disabled = false;
      notice('#qaStatus', error.message, true);
    }
  }
};

qaCancel.onclick = async () => {
  const [project, job] = [qaProject, qaJob];
  if (!job) return;
  qaCancel.disabled = true;
  try { showQaJob(project, await post(projectUrl(project, `${project.route}/${job.id}/cancel`))); }
  catch (error) {
    if (qaDialog.open && qaProject === project) {
      qaCancel.disabled = false;
      notice('#qaStatus', error.message, true);
    }
  }
};

qaDialog.addEventListener('close', () => { clearTimeout(qaTimer); qaProject = qaJob = null; });

const handoffDialog = $('#handoffDialog');
const handoffFormat = $('#handoffFormat');
const downloadHandoff = $('#downloadHandoff');
const handoffReport = $('#handoffReport');

function resetHandoff() {
  downloadHandoff.hidden = handoffReport.hidden = true;
  downloadHandoff.removeAttribute('href');
  handoffReport.open = false;
  $('#handoffWarnings').replaceChildren();
  $('#handoffHint').textContent = handoffHints[handoffFormat.value];
  notice('#handoffStatus');
}

$('#showHandoff').onclick = () => {
  const project = state.data?.project;
  if (project?.status !== 'ready') return;
  $('#handoffProject').textContent = `${project.name} · R${project.revision}`;
  resetHandoff();
  handoffDialog.showModal();
};
handoffFormat.onchange = resetHandoff;
$('#handoffForm').onsubmit = async event => {
  event.preventDefault();
  const project = state.data?.project;
  if (project?.status !== 'ready') return;
  const path = projectUrl(project, `handoff/${handoffFormat.value}`);
  await work(async () => {
    resetHandoff();
    notice('#handoffStatus', '正在准备并验收交接文件…');
    try {
      const result = await post(path, { expected_revision: project.revision });
      const warnings = $('#handoffWarnings');
      warnings.replaceChildren(...result.warnings.map(warning => element('li', '', warning)));
      handoffReport.hidden = !result.warnings.length;
      downloadHandoff.href = `${path}?expected_revision=${project.revision}`;
      downloadHandoff.download = result.filename;
      downloadHandoff.hidden = false;
      notice('#handoffStatus', `可以下载 ${result.filename}`);
    } catch (error) {
      notice('#handoffStatus', error.message, true);
    }
  }, handoffDialog);
};

for (const opener of document.querySelectorAll('[data-compose]')) opener.onclick = () => {
  notice('#composeStatus');
  $('#composeDialog').showModal();
  compile.loading = true;
  updateControls();
  void pollCompile(compile.view);
};
$('#composeDialog').addEventListener('close', () => {
  compile.view += 1;
  clearTimeout(compile.timer);
  compile.loading = false;
  compile.job = null;
  $('#cancelCompile').hidden = true;
  updateControls();
});
function showEngineOptions() {
  goTo('settings');
  $('#enginesHeading').focus();
}
$('#showInitialSetup').onclick = showEngineOptions;
$('#showEngineDownloads').onclick = () => {
  $('#composeDialog').close();
  showEngineOptions();
};
for (const closer of document.querySelectorAll('[data-close]')) closer.onclick = () => $(`#${closer.dataset.close}`).close();
for (const dialog of [$('#composeDialog'), $('#importDialog'), $('#markerDialog'), $('#coverDialog'), handoffDialog]) dialog.addEventListener('cancel', event => {
  if (state.busyDialog === dialog) event.preventDefault();
});
function renderMotionPlan() {
  const plan = motion.plan;
  $('#motionPlan').hidden = !plan;
  const candidate = plan?.candidate;
  $('#chooseCubeMotion').hidden = !candidate;
  $('#chooseCubeMotion').setAttribute('aria-pressed', String(motion.choice === 'cute_cube'));
  $('#chooseEffectMotion').setAttribute('aria-pressed', String(motion.choice === 'effect_craft'));
  const editable = motion.choice === 'effect_craft';
  $('#motionCopyField').hidden = !editable;
  $('#motionText').required = editable;
  if (plan) $('#motionReason').textContent = plan.reason;
  if (candidate) {
    $('#cubeMotionName').textContent = `CuteCube #${candidate.id} · ${candidate.name}`;
    const assets = candidate.default_assets.map(asset => Object.hasOwn(assetNames, asset) ? assetNames[asset] : asset);
    $('#cubeMotionAssets').textContent = `免费 · ${secondsFromTicks(candidate.duration_ticks)} 秒 · ${assets.join('、')}`;
  }
  $('#motionBadge').textContent = motion.choice === 'cute_cube' ? `已选 CuteCube #${candidate.id}`
    : editable ? '已选 EffectCraft' : $('#motionScene').value ? '待确认 · 3–6 秒' : '不添加 · 预留 3–6 秒';
  updateControls();
}

function resetMotionPlan() {
  motion.plan = motion.choice = null;
  $('#motionText').setCustomValidity('');
  renderMotionPlan();
}

$('#motionScene').onchange = resetMotionPlan;
$('#motionText').oninput = () => $('#motionText').setCustomValidity('');
$('#chooseCubeMotion').onclick = () => {
  if (!motion.plan?.candidate) return;
  motion.choice = 'cute_cube';
  $('#motionText').setCustomValidity('');
  renderMotionPlan();
};
$('#chooseEffectMotion').onclick = () => {
  if (!motion.plan) return;
  motion.choice = 'effect_craft';
  renderMotionPlan();
  $('#motionText').focus();
};
$('#planMotion').onclick = () => work(async () => {
  resetMotionPlan();
  notice('#composeStatus', '正在检查目录和预设槽位，不会启动渲染…');
  try {
    const query = new URLSearchParams({ preset_id: state.preset, scene: $('#motionScene').value });
    motion.plan = await api(`/api/motion/plan?${query}`);
    renderMotionPlan();
    notice('#composeStatus');
  } catch (error) { notice('#composeStatus', error.message, true); }
}, $('#composeDialog'));

const compileRoute = '/api/project/demo-jobs';
function showCompileJob(job, watched) {
  clearTimeout(compile.timer);
  const active = job && ['queued', 'running'].includes(job.state);
  compile.job = active ? job : null;
  $('#cancelCompile').hidden = !active || job.publishing;
  $('#cancelCompile').disabled = !!job?.cancel_requested;
  updateControls();
  if (active) {
    const label = job.cancel_requested ? '正在取消' : job.publishing ? '正在发布工程' : job.state === 'queued' ? '等待生成' : '正在生成并验收样片';
    notice('#composeStatus', label);
    const view = compile.view;
    compile.timer = setTimeout(() => pollCompile(view, job.id), 850);
  } else if (watched && job?.state === 'succeeded') {
    void work(() => openCompiledProject(job.report.project_id));
  } else if (watched || job?.state === 'failed' || job?.state === 'timed_out') {
    const labels = { cancelled: '任务已取消', timed_out: '生成超时', failed: '样片生成失败' };
    notice('#composeStatus', labels[job?.state] || '', job?.state === 'failed' || job?.state === 'timed_out');
  }
}

async function pollCompile(view, id) {
  try {
    const job = await api(id ? `${compileRoute}/${id}` : compileRoute);
    if (view !== compile.view || !$('#composeDialog').open) return;
    compile.loading = false;
    showCompileJob(job, !!id);
  } catch (error) {
    if (view !== compile.view || !$('#composeDialog').open) return;
    compile.loading = false;
    updateControls();
    notice('#composeStatus', error.message, true);
    if (id) compile.timer = setTimeout(() => pollCompile(view, id), 1250);
  }
}

$('#cancelCompile').onclick = async () => {
  const { job, view } = compile;
  if (!job) return;
  $('#cancelCompile').disabled = true;
  try {
    const updated = await post(`${compileRoute}/${job.id}/cancel`);
    if (view === compile.view && $('#composeDialog').open) showCompileJob(updated, true);
  } catch (error) {
    if (view !== compile.view || !$('#composeDialog').open) return;
    $('#cancelCompile').disabled = false;
    notice('#composeStatus', error.message, true);
  }
};

async function openCompiledProject(id) {
  $('#composeDialog').close();
  $('#motionScene').value = '';
  resetMotionPlan();
  goTo('studio');
  await reloadAfterWrite(id, '#studioStatus', '样片已生成并通过验收');
}

$('#composeForm').onsubmit = event => {
  event.preventDefault();
  const scene = $('#motionScene').value;
  if (scene && (!motion.choice || motion.plan?.scene !== scene)) return;
  const text = $('#motionText').value.trim();
  if (motion.choice === 'effect_craft' && !text) {
    $('#motionText').setCustomValidity('请填写要出现在画面上的提示文字。');
    $('#motionText').reportValidity();
    return;
  }
  const choice = motion.choice === 'cute_cube' ? { engine: 'cute_cube', candidate: motion.plan.candidate }
    : motion.choice === 'effect_craft' ? { engine: 'effect_craft', text } : null;
  void work(async () => {
    notice('#composeStatus', '正在编译原生工程并验收成片…');
    try {
      const request = {
        name: $('#projectName').value.trim(), title: $('#projectTitle').value, brief: $('#projectBrief').value,
        preset_id: state.preset, music_id: $('#musicSelect').value || null, sfx_id: $('#sfxSelect').value || null,
        motion: scene ? { scene, choice } : null,
      };
      if (choice?.engine === 'cute_cube') {
        const project = await post('/api/project/demo', request);
        await openCompiledProject(project.id);
      } else {
        showCompileJob(await post(compileRoute, request), true);
      }
    } catch (error) {
      if (error.code === 'motion_plan_changed') resetMotionPlan();
      await showWriteError('#composeStatus', error);
    }
  }, $('#composeDialog'));
};

$('#librarySearch').oninput = $('#libraryKind').onchange = renderLibrary;
$('#openImport').onclick = () => { notice('#importStatus'); $('#importDialog').showModal(); };
$('#importForm').onsubmit = event => {
  event.preventDefault();
  const file = $('#audioFile').files[0];
  if (!file) return;
  if (file.size > 256 * 1024 * 1024) { notice('#importStatus', '单个音频文件不得超过 256 MiB。', true); return; }
  const query = new URLSearchParams({
    kind: $('#uploadKind').value, name: file.name.replace(/\.[^.]+$/, ''), tags: $('#uploadTags').value,
    extension: file.name.includes('.') ? file.name.split('.').pop() : '',
  });
  void work(async () => {
    notice('#importStatus', `正在导入 ${file.name}…`);
    try {
      await api(`/api/library/upload?${query}`, { method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body: file });
      $('#importDialog').close();
      $('#importForm').reset();
      await reloadAfterWrite(undefined, '#libraryStatus', '已加入本机素材库');
    } catch (error) { await showWriteError('#importStatus', error); }
  }, $('#importDialog'));
};

$('#modelForm').onsubmit = event => {
  event.preventDefault();
  const provider = $('#modelProvider').value;
  if (!provider) return;
  void work(async () => {
    const output = $('#modelResponse');
    output.hidden = false;
    output.textContent = '正在等待 Provider 响应…';
    try {
      const response = await post('/api/model/generate', {
        provider, model: $('#modelName').value.trim() || null,
        messages: [{ role: 'user', content: [{ type: 'text', text: $('#modelPrompt').value }] }],
        max_output_tokens: 1024, budget: { max_provider_calls: 1, max_output_tokens: 1024 },
      });
      const { model, provider: used, usage, finish_reason, request_id } = response;
      output.textContent = `${response.text || '（无文本响应）'}\n\n${JSON.stringify({ provider: used, model, usage, finish_reason, request_id }, null, 2)}`;
    } catch (error) { output.textContent = `调用失败：${error.message}`; }
  });
};

function refreshSettings(startup = false) {
  return work(async () => {
    notice('#settingsStatus');
    if (!startup) state.cube = null;
    try {
      const hadWorkspace = !!state.data;
      await loadWorkspace();
      if (!hadWorkspace) notice('#studioStatus');
      await loadProviders();
    } catch (error) {
      setConnection('problem', '无法读取工程');
      const message = `未能读取工作区：${error.message}`;
      notice('#settingsStatus', message, true);
      if (startup) {
        notice('#studioStatus', `${message} 可以到「设置」刷新状态。`, true);
        $('#projectDetails').textContent = '未能加载本机工程。';
      }
    }
  });
}

$('#refreshSettings').onclick = () => refreshSettings();

// Ordinary browser tabs have no title bar overlay. Let the shell report its own button area.
const overlay = navigator.windowControlsOverlay;
function syncWindowControls() {
  document.documentElement.classList.toggle('window-controls', !!overlay?.visible);
}
overlay?.addEventListener('geometrychange', syncWindowControls);
syncWindowControls();
readPage();
updateTransport();
void refreshSettings(true);
