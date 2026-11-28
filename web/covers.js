const $ = selector => document.querySelector(selector);

export function mountCovers({ api, post, work, notice, timecode, ticksPerSecond }) {
  const dialog = $('#coverDialog');
  const title = $('#coverTitleText');
  const select = $('#coverSelect');
  let target;
  let covers = [];
  const base = () => `/api/projects/${target.projectId}/covers`;
  const selected = () => covers.find(cover => cover.id === select.value);
  const endpoint = (cover, suffix) => `${base()}/${cover.id}/${suffix}`;
  const say = (text = '', error = false) => notice('#coverStatus', text, error);

  function renderChoices(id = covers[0]?.id) {
    select.replaceChildren(...covers.map(item => new Option(`${item.initial_title} · ${timecode(item.ticks / ticksPerSecond)}`, item.id)));
    select.value = id || '';
    renderPreview();
  }

  function renderPreview() {
    const cover = selected();
    $('#savedCovers').hidden = !cover;
    const img = $('#coverPreview');
    if (!cover) { img.removeAttribute('src'); return; }
    const png = endpoint(cover, `file/image?revision=${cover.revision}`);
    img.src = png;
    $('#downloadCover').href = png;
    $('#downloadCoverProject').href = endpoint(cover, 'file/project');
    const older = cover.source_export_revision !== target.exportRevision ? ' · 取自较早成片' : '';
    $('#coverFacts').textContent = `成片 R${cover.source_export_revision} · ${timecode(cover.ticks / ticksPerSecond)} · PNG R${cover.revision}${older}`;
    $('#openCoverProject').hidden = !target.health.desktop_available;
    $('#exportCover').hidden = !target.health.available;
  }

  function open(context) {
    target = context;
    covers = [];
    renderChoices();
    const canCreate = context.health.available && context.ticks !== null;
    $('#coverCreate').hidden = !canCreate;
    $('#coverSource').textContent = canCreate
      ? `从「${context.projectName}」成片 R${context.exportRevision} 的 ${timecode(context.ticks / ticksPerSecond)} 取帧。`
      : !context.health.available ? '需要 PhotoCraft CLI。安装后重开 CutBot；已有封面仍可查看和下载。'
        : '请切回导出 MP4，等画面加载后暂停在要取的帧，再打开封面。';
    title.value = Array.from(context.projectName.replace(/\s+/g, ' ').trim()).slice(0, 18).join('');
    title.setCustomValidity('');
    say('正在读取封面…');
    dialog.showModal();
    void work(async () => {
      try { covers = await api(base(), { cache: 'no-store' }); renderChoices(); say(); }
      catch (error) { say(error.message, true); }
    }, dialog);
  }

  select.onchange = () => { renderPreview(); say(); };
  title.oninput = () => title.setCustomValidity('');
  $('#coverCreate').onsubmit = event => {
    event.preventDefault();
    if (target.ticks === null || !target.health.available) return;
    const text = title.value.trim();
    if (!text || Array.from(text).length > 18) {
      title.setCustomValidity('请输入 1–18 个字符的单行标题。');
      title.reportValidity();
      return;
    }
    void work(async () => {
      say('正在取帧、建立 PhotoCraft 图层并检查 PNG…');
      try {
        const cover = await post(base(), { expected_revision: target.revision, ticks: target.ticks, title: text });
        covers.unshift(cover);
        renderChoices(cover.id);
        say('已建立可编辑封面，视频和剪辑工程未改动。');
      } catch (error) {
        say(error.code === 'revision_conflict' ? '工程已更新，本次没有取帧。关闭面板，重新读取工程后再选帧。' : error.message, true);
      }
    }, dialog);
  };
  $('#openCoverProject').onclick = () => {
    const cover = selected();
    if (!cover) return;
    void work(async () => {
      try { await post(endpoint(cover, 'open'), null); say('已请求 PhotoCraft 打开此工程。修改后请保存并关闭，再更新 PNG。'); }
      catch (error) { say(error.message, true); }
    }, dialog);
  };
  $('#exportCover').onclick = () => {
    const cover = selected();
    if (!cover) return;
    void work(async () => {
      say('正在读取已保存的 .pcraft 并检查新 PNG…');
      try {
        const updated = await post(endpoint(cover, 'export'), { expected_revision: cover.revision });
        covers = covers.map(item => item.id === updated.id ? updated : item);
        renderChoices(updated.id);
        say(`已验收 PNG R${updated.revision}，之前的 PNG 保留。`);
      } catch (error) { say(error.message, true); }
    }, dialog);
  };
  return { open };
}
