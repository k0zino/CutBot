import { selectModels } from './services.js';

const $ = selector => document.querySelector(selector);
const actionNames = { chat: '剪辑助手', brief: '剪辑要求', skill: '技能草稿', footage: '画面建议' };

export function mountAssistant({ api, post, work, element, button, notice, toast, goTo, confirmAction, openCut, skillSaved }) {
  const panel = $('#assistantPanel');
  const provider = $('#assistantProvider');
  const input = $('#assistantInput');
  const image = $('#assistantImage');
  const script = $('#footageScript');
  const finder = $('#footageFinder');
  const turns = $('#assistantTurns');
  const chosen = new Map();
  const drafts = new Map();
  let project, history, preview, locked, load = 0, skillsLoad = 0;
  let services = [], skills = [];
  const endpoint = () => '/api/projects/' + project.id + '/assistant';
  const service = () => services.find(s => s.id === provider.value);
  const selection = () => [...chosen].map(([id, revision]) => ({ id, revision }));
  const modelId = () => service()?.default_model;

  function controls(value = locked) {
    locked = value;
    const currentModel = modelId();
    $('#finderModel').disabled = locked || !currentModel;
    $('#planFootage').textContent = currentModel ? 'AI 配画面' : '添加服务';
    const unavailable = locked || !currentModel || !history;
    $('#assistantSend').disabled = unavailable || !input.value.trim();
    $('#clearAssistant').disabled = locked || !history?.turns.length;
    $('#assistantBrief').disabled = $('#assistantSkill').disabled = unavailable ||
      !(project?.brief || input.value.trim() || history.turns.length);
    $('#planFootage').disabled = locked || (currentModel && (!script.value.trim() || !history));
    image.disabled = locked || !service()?.capabilities.vision || !preview || preview.kind === 'audio';
    if (!locked && image.disabled) image.checked = false;
    provider.disabled = locked;
    input.readOnly = script.readOnly = locked;
    for (const check of document.querySelectorAll('.skill-list input')) check.disabled = locked;
  }

  function providers(items) {
    services = items;
    selectModels(provider, items, '请添加模型');
    selectModels($('#finderModel'), items, '请添加模型');
    $('#editServices').textContent = items.length ? '管理' : '添加服务';
    provider.onchange();
  }
  provider.onchange = () => {
    $('#finderModel').value = provider.value;
    $('#assistantSettings summary').textContent = service()
      ? '发送给 ' + service().serviceName + ' 的工程信息' : '发送哪些工程信息？';
    image.checked = false;
    controls();
  };
  for (const field of [input, script]) field.oninput = () => controls();
  $('#mediaBin').addEventListener('previewchange', e => {
    preview = e.detail;
    image.checked = false;
    controls();
  });

  function picker() {
    for (const target of [$('#assistantSkills'), $('#roughCutSkills')]) {
      const list = element('div', 'skill-list');
      target.replaceChildren(element('summary', '', chosen.size ? '剪辑技能 · 已选 ' + chosen.size + ' 项' : '剪辑技能 · 未使用'), list);
      list.append(element('p', 'hint', skills.length ? '最多选 4 项。具体要求优先。' : '还没有技能。可让助手总结，或去技能库手写。'));
      for (const item of skills) {
        const row = element('label', 'check-label');
        const check = element('input');
        check.type = 'checkbox';
        check.disabled = locked;
        check.checked = chosen.has(item.id);
        check.onchange = () => {
          if (check.checked && chosen.size >= 4) { check.checked = false; toast('最多选 4 项'); return; }
          if (check.checked) chosen.set(item.id, item.revision);
          else chosen.delete(item.id);
          // Keep focus and scroll position for keyboard and multiple selection.
          const scroll = list.scrollTop;
          picker();
          target.querySelectorAll('input')[skills.indexOf(item)].focus({ preventScroll: true });
          target.querySelector('.skill-list').scrollTop = scroll;
        };
        row.append(check, element('strong', '', item.draft.title));
        const body = element('details');
        body.append(element('summary', '', '查看做法'), element('p', 'verbatim', item.draft.body));
        list.append(row, body);
      }
      list.append(button('管理技能', 'button compact text-button', () => {
        $('#roughCutDialog').close();
        goTo('prompts');
      }));
    }
  }
  async function loadSkills() {
    const generation = ++skillsLoad;
    try {
      const items = await api('/api/prompts', { cache: 'no-store' });
      if (generation !== skillsLoad) return;
      skills = items.filter(s => s.draft.purpose === 'skill');
      for (const [id, rev] of chosen) {
        if (!skills.some(s => s.id === id && s.revision === rev)) {
          chosen.delete(id);
          toast('已取消选择有改动的技能，请重新核对');
        }
      }
      picker();
    } catch (error) { toast(error.message); }
  }
  function resetSkills() { chosen.clear(); picker(); }
  function review(items) {
    $('#appliedSkills').hidden = !items.length;
    $('#appliedSkills').replaceChildren(...items.map(item => {
      const detail = element('details', 'skill-picker');
      detail.append(element('summary', '', '已提供技能 · ' + item.draft.title + ' · R' + item.revision),
        element('p', 'verbatim', item.draft.body));
      return detail;
    }));
  }
  function reviewDraft(reply) {
    const [first, ...lines] = reply.split('\n');
    $('#skillTitle').value = first.replace(/^#+\s*|\*\*/g, '').trim().slice(0, 64);
    $('#skillBody').value = lines.join('\n').trim();
    notice('#skillStatus');
    $('#skillDialog').showModal();
  }
  $('#reviewSkill').onsubmit = e => {
    e.preventDefault();
    void work(async () => {
      try {
        skillSaved(await post('/api/prompts', {
          purpose: 'skill', title: $('#skillTitle').value, body: $('#skillBody').value,
        }));
        $('#skillDialog').close();
        await loadSkills();
        toast('已保存到技能库，使用时请勾选');
      } catch (error) { notice('#skillStatus', error.message, true); }
    }, $('#skillDialog'));
  };

  function useBrief(reply) {
    if ($('#showRoughCut').disabled) { toast('请先安装 FilmCraft CLI，并等当前操作完成'); return; }
    openCut(reply, provider.value);
  }

  function tab(finding) {
    $('#binContents').hidden = finding;
    finder.hidden = !finding;
    $('#binTitle').setAttribute('aria-pressed', String(!finding));
    $('#showFinder').setAttribute('aria-pressed', String(finding));
  }
  function footage(turn) {
    const target = $('#footagePlan');
    target.replaceChildren();
    if (!turn) return;
    target.append(element('h3', '', '画面建议'));
    const source = element('details', 'skill-picker');
    source.append(element('summary', '', '查看这份建议对应的口播稿'), element('p', 'verbatim', turn.text));
    target.append(source);
    for (const line of turn.reply.split('\n').filter(s => s.trim())) {
      const card = element('article', 'shot-card');
      const parts = line.split(/[|｜]/).map(s => s.trim()).filter(Boolean);
      if (parts.length === 3) {
        const [quote, scene, keywords] = parts;
        const search = element('input');
        search.value = keywords;
        search.setAttribute('aria-label', '搜索词');
        const actions = element('div', 'assistant-row');
        actions.append(button('复制搜索词', 'button compact text-button', async () => {
          try { await navigator.clipboard.writeText(search.value); toast('已复制'); }
          catch { search.select(); toast('请复制选中的搜索词'); }
        }), button('查素材库', 'button compact secondary', () => {
          tab(false);
          $('#binFilter').value = '';
          $('#binSearch').value = search.value;
          $('#binSearch').dispatchEvent(new Event('input'));
          $('#binSearch').select();
        }));
        card.append(element('p', 'hint', quote), element('p', '', scene), search, actions);
      } else card.append(element('p', '', line));
      target.append(card);
    }
    target.append(button('把画面建议带入粗剪', 'button secondary', () => useBrief('按口播顺序选择画面\n' + turn.reply)));
  }
  $('#binTitle').onclick = () => tab(false);
  $('#showFinder').onclick = () => { tab(true); void refresh(); };
  $('#finderModel').onchange = () => { provider.value = $('#finderModel').value; provider.onchange(); };
  $('#startScript').onclick = () => { $('#showFinder').click(); script.focus(); };

  function render() {
    turns.replaceChildren();
    const list = history?.turns || [];
    if (!list.length) {
      const empty = element('div', 'assistant-empty');
      empty.append(element('h3', '', '这条视频想怎么剪？'),
        element('p', 'hint', '可以边聊边改要求。确认方案后，才会生成时间线。'));
      for (const example of ['帮我设计一个抓人的开头', '我想把这条片子剪成 30 秒']) {
        empty.append(button(example, 'button secondary', () => { input.value = example; input.focus(); controls(); }));
      }
      empty.append(button('只有口播稿？去找素材', 'button text-button', () => {
        if (matchMedia('(max-width: 1080px)').matches) show(false);
        tab(true); script.focus();
      }));
      turns.append(empty);
    }
    for (const turn of list) {
      if (turn.text) turns.append(element('p', 'chat-user verbatim', turn.text));
      const group = element('article', 'chat-reply');
      const meta = element('p', 'hint', actionNames[turn.action] + ' · ' + turn.model + ' · R' + turn.project_revision +
        (turn.thumbnail ? ' · 1 张图' : '') + (turn.skills.length ? ' · ' + turn.skills.length + ' 项技能' : ''));
      meta.title = turn.provider;
      group.append(meta);
      if (turn.action === 'skill' || turn.action === 'footage') {
        group.append(element('p', 'verbatim', turn.action === 'skill'
          ? turn.reply.split('\n')[0] : '已按稿子写出画面建议，可以逐条查看。'));
      } else {
        const message = element('p', 'verbatim');
        for (const [i, part] of turn.reply.split(/\*\*([^*\n]+)\*\*/g).entries()) {
          message.append(i % 2 ? element('strong', '', part) : part);
        }
        group.append(message);
      }
      if (turn.action === 'skill') group.append(button('审阅并保存', 'button compact secondary', () => reviewDraft(turn.reply)));
      if (turn.action === 'brief') group.append(button('带入粗剪', 'button compact secondary', () => useBrief(turn.reply)));
      if (turn.action === 'footage') group.append(button('查看画面清单', 'button compact secondary', () => {
        tab(true); footage(turn);
        if (matchMedia('(max-width: 1080px)').matches) show(false);
      }));
      turns.append(group);
    }
    turns.scrollTop = turns.scrollHeight;
    const plan = list.findLast(t => t.action === 'footage');
    if (plan && !script.value) script.value = plan.text;
    footage(plan);
    controls();
  }
  async function refresh() {
    if (!project) return;
    void loadSkills();
    const ticket = ++load;
    try {
      const result = await api(endpoint(), { cache: 'no-store' });
      if (ticket !== load || result.revision === history?.revision) return;
      history = result;
      render();
    } catch (error) {
      if (ticket === load) notice(finder.hidden ? '#assistantStatus' : '#footageStatus', error.message, true);
    }
  }
  function current(next) {
    if (next?.id === project?.id) { project = next; return; }
    if (project) drafts.set(project.id, [input.value, script.value]);
    project = next;
    ++load;
    history = null;
    [input.value, script.value] = drafts.get(next?.id) || ['', ''];
    resetSkills();
    image.checked = false;
    tab(false);
    notice('#assistantStatus');
    notice('#footageStatus');
    render();
    if (!panel.hidden) void refresh();
  }
  function show(visible) {
    panel.hidden = !visible;
    $('#projectView').classList.toggle('with-assistant', visible);
    $('#toggleAssistant').setAttribute('aria-expanded', String(visible));
    if (!visible) return;
    $('#projectInspector').hidden = true;
    $('#toggleInspector').setAttribute('aria-expanded', 'false');
    turns.scrollTop = turns.scrollHeight;
    if (service()) input.focus();
    else $('#editServices').focus();
    return refresh();
  }
  $('#toggleAssistant').onclick = () => show(panel.hidden);
  $('#hideAssistant').onclick = () => { show(false); $('#toggleAssistant').focus(); };
  $('#clearAssistant').onclick = async () => {
    const id = project.id, revision = history.revision;
    if (!await confirmAction('清空本工程对话', '本机对话、口播稿、画面建议和未保存的草稿会被删除。已保存的技能、剪辑方案和时间线会保留。', '清空', true)) return;
    if (project.id !== id) return;
    await work(async () => {
      try {
        const result = await api(endpoint(), { method: 'DELETE', headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ expected_revision: revision }) });
        if (project.id !== id) return;
        ++load;
        history = result;
        drafts.delete(id);
        script.value = input.value = '';
        image.checked = false;
        notice('#assistantStatus');
        notice('#footageStatus');
        $('#assistantSettings').open = false;
        resetSkills();
        render();
      } catch (error) { notice('#assistantStatus', error.message, true); }
    });
  };

  async function ask(action, fromExport = false) {
    if (!modelId()) {
      $('#editServices').click(); return;
    }
    if (!history || locked) return;
    const id = project.id;
    const finding = action === 'footage';
    const status = finding ? '#footageStatus' : '#assistantStatus';
    const request = {
      action, expected_revision: project.revision, history_revision: history.revision,
      provider: provider.value, model: modelId(),
      text: fromExport ? '' : (finding ? script : input).value.trim(), skills: fromExport ? [] : selection(),
      thumbnail: action === 'chat' && image.checked ? preview.role : null,
    };
    let reply;
    await work(async () => {
      notice(status, '正在等模型回复…');
      try {
        const result = await post(endpoint(), request);
        if (project?.id !== id) return;
        ++load;
        history = result;
        reply = result.turns.at(-1).reply;
        if (!finding && !fromExport) input.value = '';
        image.checked = false;
        notice(status);
        render();
      } catch (error) {
        if (project?.id !== id) return;
        notice(status, error.message, true);
        if (error.code === 'assistant_stale') void refresh();
      }
    });
    if (reply && project?.id === id && !panel.hidden && !$('#studioPage').hidden) {
      if (action === 'brief') useBrief(reply);
      if (action === 'skill') reviewDraft(reply);
      if (action === 'chat') input.focus();
    }
  }
  $('#assistantForm').onsubmit = e => { e.preventDefault(); void ask('chat'); };
  input.onkeydown = e => {
    if (!e.isComposing && e.key === 'Enter' && (e.ctrlKey || e.metaKey)) $('#assistantSend').click();
  };
  $('#assistantSkill').onclick = () => ask('skill');
  $('#assistantBrief').onclick = () => ask('brief');
  $('#planFootage').onclick = () => ask('footage');
  async function afterCut(verified) {
    if (project?.id !== verified.id) return;
    const original = provider.value, selected = modelId();
    await show(true);
    if (!history || locked || project?.id !== verified.id || project.revision !== verified.revision ||
        provider.value !== original || modelId() !== selected) {
      toast('成片已保存。需要时请在助手里点「总结技能」');
      return;
    }
    await ask('skill', true);
  }
  return { controls, project: current, providers, selection, resetSkills, review, loadSkills, modelId, afterCut,
    hide: () => show(false) };
}
