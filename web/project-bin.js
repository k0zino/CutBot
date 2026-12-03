const $ = selector => document.querySelector(selector);
const kinds = { video: '视频', image: '图片', audio: '音频' };
const glyph = { video: 'film', image: 'image', audio: 'music' };
const legacy = { music: 'audio', sfx: 'audio', title_alpha: 'video', cutecube_animation: 'video', effectcraft_highlight: 'video' };

function mediaItems(project, library) {
  const roles = new Set(project.artifacts.map(item => item.role));
  return project.artifacts.flatMap(({ role, metadata = {}, path }) => {
    if (roles.has(metadata.asset_role)) return [];
    const kind = role.startsWith('asset_') ? metadata.kind
      : role.startsWith('source_video') ? 'video' : legacy[role];
    if (!kind) return [];
    const name = metadata.name || library.find(audio => audio.id === metadata.library_id)?.name
      || path.split(/[\\/]/).pop();
    const eligible = kind === 'video' && /\.(mp4|mov)$/i.test(name)
      && !(Number(metadata.duration_ticks) > 90 * 254016000000 || Number(metadata.size) > 256 * 1024 * 1024);
    return [{ ...metadata, name, kind, role, eligible }];
  });
}

function duration(ticks) {
  if (!ticks) return '';
  const seconds = Math.ceil(Number(ticks) / 254016000000);
  return [Math.floor(seconds / 60), seconds % 60].map(v => String(v).padStart(2, '0')).join(':');
}

export function mountProjectBin({ api, post, work, element, icon, button, notice, toast, loadWorkspace,
  goTo, selectProject, projectUrl, dateFormat }) {
  let projects = [];
  let project;
  let items = [];
  let active;
  const selected = new Set();
  const grid = $('#binGrid');
  const files = $('#binFiles');
  const monitor = $('#sourceMonitor');

  function thumbnail(src, glyphName, caption) {
    const tile = element('span', 'thumbnail');
    tile.append(icon(glyphName));
    if (src) {
      const img = element('img');
      img.alt = '';
      img.loading = 'lazy';
      img.onerror = () => {
        img.remove();
        tile.title = '缩略图不可用';
      };
      img.src = src;
      tile.append(img);
    }
    if (caption) tile.append(element('span', 'tile-caption', caption));
    return tile;
  }

  function renderHome() {
    const query = $('#projectSearch').value.trim().toLowerCase();
    const visible = projects.filter(item => item.name.toLowerCase().includes(query));
    visible.sort($('#projectSort').value === 'date'
      ? (a, b) => Date.parse(b.updated_at) - Date.parse(a.updated_at)
      : (a, b) => a.name.localeCompare(b.name, 'zh-CN', { numeric: true }));
    $('#projectCount').textContent = projects.length;
    const list = $('#projectList');
    list.replaceChildren(...visible.map(item => {
      const row = button('', 'project-item', () => selectProject(item.id));
      const type = item.thumbnail === 'preview_image' ? 'artifact' : 'thumbnail';
      const src = item.thumbnail && projectUrl(item, type + '/' + item.thumbnail + '?v=' + item.revision);
      const picture = thumbnail(src, 'film', duration(item.duration_ticks) || '草稿');
      row.title = item.name;
      row.append(picture, element('strong', 'clip-name', item.name),
        element('span', 'date', dateFormat.format(new Date(item.updated_at)) + ' 修改'));
      return row;
    }));
    if (!visible.length) list.append(element('p', 'empty-line', query ? '没有匹配的工程' : '点击「新建工程」开始剪辑'));
  }
  $('#projectSearch').oninput = $('#projectSort').onchange = renderHome;
  const dialog = $('#newProjectDialog');
  $('#newProject').onclick = () => {
    notice('#newProjectStatus');
    const names = new Set(projects.map(item => item.name));
    let index = 1;
    while (names.has('未命名工程 ' + index)) index++;
    $('#blankName').value = '未命名工程 ' + index;
    dialog.showModal();
    $('#blankName').select();
  };
  $('#newProjectForm').onsubmit = event => {
    event.preventDefault();
    void work(async () => {
      try {
        const created = await post('/api/projects', { name: $('#blankName').value });
        $('#projectSearch').value = '';
        await loadWorkspace(created.id);
        dialog.close();
        goTo('studio');
      } catch (error) { notice('#newProjectStatus', error.message, true); }
    }, dialog);
  };

  function thumbUrl(item) {
    const version = item.role.startsWith('asset_') ? '' : '?v=' + project.revision;
    return projectUrl(project, 'thumbnail/' + item.role + version);
  }

  function pause() { monitor.querySelector('audio,video')?.pause(); }

  function preview(item) {
    pause();
    active = item?.role;
    $('#mediaBin').dispatchEvent(new CustomEvent('previewchange', { detail: item }));
    const ready = project?.status === 'ready';
    const showSource = !!item || !ready;
    $('#timelineViewer').hidden = showSource;
    $('#sourceViewer').hidden = !showSource;
    $('#returnTimeline').hidden = !ready;
    $('#sourceTitle').textContent = item?.name || '素材预览';
    $('#sourceTitle').title = item?.name || '';
    $('#sourceFacts').hidden = !item;
    monitor.replaceChildren();
    for (const card of grid.children) card.classList.toggle('active', !!active && card.dataset.role === active);
    if (!showSource) return;
    $('#previewVideo').pause();
    if (!item) {
      monitor.append(element('span', 'source-placeholder', '点选素材预览'));
      return;
    }
    const { kind, width, height, size } = item;
    const facts = [kinds[kind], width && width + ' × ' + height,
      duration(item.duration_ticks), size && (Number(size) / 1048576).toFixed(2) + ' MiB'].filter(Boolean).join('  ·  ');
    $('#sourceFacts').textContent = facts;
    const player = element(kind === 'image' ? 'img' : kind);
    if (kind === 'image') player.alt = item.name;
    else {
      player.controls = true;
      player.preload = 'metadata';
      if (kind === 'video') player.poster = thumbUrl(item);
      if (kind === 'audio') {
        const wave = element('img', 'audio-wave');
        wave.src = thumbUrl(item);
        wave.alt = '音频波形';
        monitor.append(wave);
      }
    }
    let proxy = false;
    player.onerror = () => {
      if (!monitor.contains(player)) return;
      if (kind === 'video' && !proxy) {
        proxy = true;
        $('#sourceFacts').textContent = '正在本机转换预览格式…';
        player.src = projectUrl(project, 'proxy/' + item.role + '?v=' + project.revision);
      } else $('#sourceFacts').textContent = '无法预览，请检查素材文件或编码。';
    };
    if (kind === 'video') player.onloadedmetadata = () => {
      if (!monitor.contains(player)) return;
      if (!player.videoWidth) player.onerror();
      else if (proxy) $('#sourceFacts').textContent = facts + '  ·  播放副本';
    };
    player.src = projectUrl(project, 'artifact/' + item.role + '?v=' + project.revision);
    monitor.append(player);
  }

  function timeline() { if (active && project?.status === 'ready') preview(null); }
  $('#returnTimeline').onclick = timeline;

  function updateSelection() {
    $('#binSelection').hidden = !selected.size;
    $('#binSelection span').textContent = '已选 ' + selected.size + ' 段用于粗剪';
    for (const input of document.querySelectorAll('.clip-check')) {
      input.checked = selected.has(input.value);
    }
  }
  function checkbox(item) {
    const input = element('input', 'clip-check');
    input.type = 'checkbox';
    input.value = item.role;
    input.checked = selected.has(item.role);
    input.title = '选入 AI 粗剪';
    input.setAttribute('aria-label', '选入粗剪 ' + item.name);
    input.onchange = () => {
      if (input.checked) selected.add(item.role);
      else selected.delete(item.role);
      updateSelection();
    };
    return input;
  }

  function renderGrid() {
    const kind = $('#binFilter').value;
    const query = $('#binSearch').value.trim().toLowerCase();
    const visible = items.filter(item => (!kind || item.kind === kind) && item.name.toLowerCase().includes(query));
    $('#binCount').textContent = visible.length;
    $('#binEmpty').hidden = !!items.length;
    grid.hidden = !items.length;
    grid.replaceChildren(...visible.map(item => {
      const card = element('div', 'media-tile');
      card.dataset.role = item.role;
      card.dataset.kind = item.kind;
      card.classList.toggle('active', active === item.role);
      const show = element('button');
      show.type = 'button';
      show.title = item.name;
      show.onclick = () => preview(item);
      const label = element('span', 'asset-name');
      label.append(icon(glyph[item.kind]), element('span', 'clip-name', item.name));
      show.append(thumbnail(thumbUrl(item), glyph[item.kind], duration(item.duration_ticks)), label);
      card.append(show);
      if (item.eligible) card.append(checkbox(item));
      return card;
    }));
    if (!visible.length && items.length) grid.append(element('span', 'empty-line', '没有匹配的素材'));
    updateSelection();
  }

  $('#clearSelection').onclick = () => { selected.clear(); updateSelection(); };
  $('#binSearch').oninput = $('#binFilter').onchange = renderGrid;

  function render(data) {
    projects = data.projects;
    renderHome();
    const previous = project;
    project = data.project;
    items = project ? mediaItems(project, data.library) : [];
    const hasVideo = items.some(item => item.eligible);
    $('#startCut').hidden = !hasVideo;
    $('#startScript').hidden = hasVideo;
    $('#timelineHint').textContent = hasVideo ? '选好视频后，生成第一版时间线' : '从左侧导入视频，或先按口播稿找素材';
    if (project?.id !== previous?.id || project?.status !== previous?.status) {
      notice('#binStatus');
      notice('#studioStatus');
      selected.clear();
      $('#binSearch').value = $('#binFilter').value = '';
      grid.scrollTop = 0;
      preview(project?.status === 'draft' ? items[0] : null);
    } else if (active && !active.startsWith('asset_') && project.revision !== previous.revision) {
      preview(items.find(item => item.role === active));
    }
    for (const role of selected) {
      if (!items.some(item => item.role === role)) selected.delete(role);
    }
    renderGrid();
  }

  function importFiles(batch) {
    if (!batch.length || $('#importMedia').disabled) return;
    void work(async () => {
      const errors = [];
      const id = project.id;
      let first;
      for (const [index, file] of batch.entries()) {
        notice('#binStatus', '正在导入 ' + (index + 1) + ' / ' + batch.length + '  ·  ' + file.name);
        try {
          if (file.size > 2 * 1024 ** 3) throw new Error('单个文件上限为 2 GiB');
          const form = new FormData();
          form.append('file', file);
          const item = await api('/api/projects/' + id + '/media', { method: 'POST', body: form });
          first ??= item.role;
        } catch (error) { errors.push(file.name + ' · ' + error.message); }
      }
      if (first) {
        const before = items.length;
        $('#binSearch').value = $('#binFilter').value = '';
        try {
          await loadWorkspace(id);
          preview(items.find(item => item.role === first));
          grid.querySelector('.active')?.scrollIntoView({ block: 'nearest' });
          toast(items.length > before ? '已导入 ' + (items.length - before) + ' 项素材' : '素材已在工程中');
        } catch (error) { errors.push(error.message); }
      }
      notice('#binStatus', errors.join('\n'), !!errors.length);
    });
  }

  $('#importMedia').onclick = $('#binEmpty').onclick = () => files.click();
  files.onchange = () => {
    importFiles(Array.from(files.files));
    files.value = '';
  };
  const bin = $('#mediaBin');
  bin.ondragover = event => {
    if (!event.dataTransfer.types.includes('Files')) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = $('#importMedia').disabled ? 'none' : 'copy';
    bin.classList.add('dragging');
  };
  bin.ondragleave = event => {
    if (!bin.contains(event.relatedTarget)) bin.classList.remove('dragging');
  };
  bin.ondrop = event => {
    event.preventDefault();
    bin.classList.remove('dragging');
    importFiles(Array.from(event.dataTransfer.files));
  };

  function prepareCut() {
    const eligible = items.filter(item => item.eligible);
    if (!selected.size && eligible.length <= 4) eligible.forEach(item => selected.add(item.role));
    $('#roughCutAssets').replaceChildren(...eligible.map(item => {
      const row = element('label');
      row.title = item.name;
      row.append(checkbox(item), thumbnail(thumbUrl(item), 'film'), element('span', 'clip-name', item.name));
      return row;
    }));
    if (!eligible.length) {
      $('#roughCutAssets').append(button('导入视频', 'button secondary', () => {
        $('#roughCutDialog').close();
        files.click();
      }, 'plus'));
    }
    updateSelection();
    const draft = project.status === 'draft';
    $('#roughCutDestination').textContent = draft ? '当前工程' : '另存为新工程';
    $('#roughCutName').readOnly = draft;
    $('#roughCutName').value = draft ? project.name : project.name.slice(0, 115) + ' · 粗剪';
  }

  function selection() {
    return { project_id: project.id, expected_revision: project.revision, roles: [...selected] };
  }

  function timelineThumbnails() {
    const sources = new Map(items.filter(item => item.kind === 'video').map(item => [item.role, item]));
    const thumbnails = new Map();
    for (const artifact of project.artifacts) {
      const source = sources.get(artifact.role) || sources.get(artifact.metadata?.asset_role);
      if (source) thumbnails.set(artifact.path.split(/[\\/]/).pop(), thumbUrl(source));
    }
    return thumbnails;
  }

  return { render, pause, timeline, prepareCut, selection, timelineThumbnails };
}
