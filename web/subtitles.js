const MS = 254016000;
const seconds = ticks => (Math.floor(ticks / MS) / 1000).toFixed(3);
const time = ticks => {
  const ms = Math.floor(Math.abs(ticks) / MS);
  return `${ticks < 0 ? '−' : ''}${String(Math.floor(ms / 60000)).padStart(2, '0')}:${(ms % 60000 / 1000).toFixed(3).padStart(6, '0')}`;
};
const path = id => `/api/subtitles/${id}`;

function parseTime(value) {
  const match = /^(\d{1,3})(?:\.(\d{1,3}))?$/.exec(value.trim());
  return match ? (+match[1] * 1000 + +(match[2] || '').padEnd(3, '0')) * MS : -1;
}

function flags(cue, raw) {
  const duration = (cue.end_ticks - cue.start_ticks) / (1000 * MS);
  const text = cue.text.replace(/\s/g, '');
  return [raw?.low_confidence && '低置信', /\d/.test(text) && '含数字',
    (duration < .5 || duration > 7) && '时长',
    (text.length / duration > 17 || cue.text.split('\n').length > 2) && '阅读速度或行数'].filter(Boolean);
}

export function mountSubtitles({ api, notice, confirmAction, element, button }) {
  const $ = id => document.getElementById(id);
  const select = $('subtitleSelect');
  const audio = $('subtitleAudio');
  const file = $('subtitleFile');
  const form = $('subtitleCueForm');
  const download = $('downloadSubtitles');
  let catalog, review, editing, stopAt;
  let busy = false;
  let dirty = false;
  let lastSelection = null;
  const say = (message = '', error = false) => notice('#subtitleStatus', message, error);
  const json = (method, body) => ({ method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });

  function controls() {
    const ready = catalog?.engine.state === 'configured';
    file.disabled = $('subtitleLanguage').disabled = busy || !ready;
    $('transcribe').disabled = busy || !ready || !file.files.length;
    for (const id of ['reloadSubtitles', 'deleteSubtitleReview', 'addSubtitleCue', 'subtitleSelect', 'subtitleFlagsOnly']) $(id).disabled = busy;
    for (const control of document.querySelectorAll('#subtitleCueForm input, #subtitleCueForm textarea, #subtitleCueForm button, #subtitleCueList button, #subtitleGapList button')) control.disabled = busy;
    $('saveSubtitleCue').disabled = busy || !dirty;
    const canDownload = !busy && !dirty && review?.cues.length;
    if (canDownload) download.href = `${path(review.id)}/srt?expected_revision=${review.revision}`;
    else download.removeAttribute('href');
    download.setAttribute('aria-disabled', String(!canDownload));
    download.title = dirty ? '请先保存这一段。' : '';
  }

  async function work(task, message = '') {
    if (busy) return;
    busy = true;
    say(message);
    controls();
    try { await task(); }
    catch (error) {
      say(error.code === 'subtitle_conflict' ? `${error.message} 可用右上的刷新按钮读取新版。` : error.message, true);
    } finally { busy = false; controls(); }
  }

  const discard = () => !dirty || confirmAction('放弃这段未保存的修改？', '已保存的字幕和原始听写不会改变。', '放弃修改');

  function showCatalog() {
    const { engine, reviews } = catalog;
    $('subtitleEngine').textContent = engine.state === 'configured' ? `Whisper · ${engine.model} · 本机运行，未自动调用`
      : engine.state === 'cli_missing' ? '未找到 whisper-cli；可设置 CUTBOT_WHISPER_CLI。已有字幕仍可审阅。'
      : '未配置本机模型文件；请设置 CUTBOT_WHISPER_MODEL，重启 CutBot。';
    select.replaceChildren(...reviews.map(info => new Option(`${info.name} · R${info.revision}`, info.id)));
    select.value = review?.id || '';
  }

  async function reload() {
    catalog = await api('/api/subtitles');
    showCatalog();
    const id = catalog.reviews.find(item => item.id === (review?.id || lastSelection))?.id ?? catalog.reviews[0]?.id;
    setReview(id ? await api(path(id)) : null);
  }

  function setReview(next, selected = 0) {
    if (review?.id !== next?.id) {
      stop();
      if (next) audio.src = `${path(next.id)}/audio`;
      else { audio.removeAttribute('src'); audio.load(); }
      $('subtitleFlagsOnly').checked = false;
      $('subtitleGaps').open = false;
    }
    review = next;
    $('subtitleReview').hidden = !next;
    if (!next) { editing = null; dirty = false; return; }
    lastSelection = next.id;
    const summary = { id: next.id, name: next.name, revision: next.revision };
    const at = catalog.reviews.findIndex(item => item.id === next.id);
    if (at < 0) catalog.reviews.unshift(summary); else catalog.reviews[at] = summary;
    showCatalog();
    $('subtitleMeta').textContent = `${time(next.duration_ticks)} · ${next.language} · ${next.model} · R${next.revision} · 未写入剪辑工程`;
    $('subtitleRawList').textContent = next.raw.map(row => `${time(row.source_start_ms * MS)} – ${time(row.source_end_ms * MS)}\n${row.text}`).join('\n\n') || '引擎没有返回听写；可试听并手动补写。';
    const gaps = $('subtitleGaps');
    gaps.hidden = !next.gaps.length;
    $('subtitleGapCount').textContent = `未覆盖的声音 · ${next.gaps.length} 处`;
    $('subtitleGapList').replaceChildren(...next.gaps.map(gap => {
      const row = button(`${time(gap.start_ticks)} – ${time(gap.end_ticks)}`, 'subtitle-row', async () => {
        if (!await discard()) return;
        selectCue(-1, { start_ticks: gap.start_ticks, end_ticks: Math.min(gap.end_ticks, gap.start_ticks + 3000 * MS) });
        void listen(gap.start_ticks, Math.min(gap.end_ticks, gap.start_ticks + 8000 * MS));
      }, 'play');
      row.title = '试听这里，也可补写一条字幕';
      return row;
    }));
    selectCue(next.cues.length ? Math.min(selected, next.cues.length - 1) : -1);
  }

  function renderCues() {
    if (!review) return;
    const list = $('subtitleCueList');
    const filtered = $('subtitleFlagsOnly').checked;
    let pending = 0;
    const rows = [];
    for (const [index, cue] of review.cues.entries()) {
      const reasons = flags(cue, review.raw[cue.raw_index]);
      const needsReview = reasons.length > 0 && !cue.reviewed;
      if (needsReview) pending++;
      if (filtered && !needsReview) continue;
      const row = button('', 'subtitle-row', async () => {
        if (editing?.index === index || !await discard()) return;
        selectCue(index);
        stop();
        audio.currentTime = cue.start_ticks / (1000 * MS);
      });
      row.append(element('code', 'quiet-label', time(cue.start_ticks)), element('span', '', cue.text.replace(/\n/g, ' ')));
      if (cue.reviewed || needsReview) row.append(element('small', needsReview ? 'subtitle-flag' : 'muted', needsReview ? reasons.join(' · ') : '已听审'));
      if (editing?.index === index) row.setAttribute('aria-current', 'true');
      rows.push(row);
    }
    if (!rows.length) rows.push(element('p', 'empty-line', filtered ? '没有标记为待复核的字幕段。' : '没有识别出字幕。可以试听音轨并补写。'));
    list.replaceChildren(...rows);
    $('subtitleCount').textContent = `${review.cues.length} 段 · ${pending} 待复核`;
  }

  function selectCue(index, bounds) {
    dirty = false;
    const cue = review.cues[index];
    const active = cue || bounds;
    editing = active ? { index, raw: cue?.raw_index ?? null } : null;
    form.hidden = !active;
    $('subtitleEditorEmpty').hidden = !!active;
    $('subtitleEditorTitle').textContent = bounds ? '补写字幕' : '修正字幕';
    if (active) {
      $('subtitleStart').value = seconds(active.start_ticks);
      $('subtitleEnd').value = seconds(active.end_ticks);
      $('subtitleText').value = cue?.text ?? '';
      $('subtitleChecked').checked = cue?.reviewed ?? false;
      const raw = review.raw[editing.raw];
      $('subtitleOriginal').hidden = !raw;
      $('subtitleRawText').textContent = raw?.text ?? '';
      $('removeSubtitleCue').hidden = !cue;
    }
    renderCues();
    controls();
  }

  function stop() { stopAt = null; audio.pause(); }
  async function listen(start, end) {
    if (start < 0 || end <= start || end > review.duration_ticks) {
      say('请输入音轨内的有效开始和结束时间，最多三位小数。', true);
      return;
    }
    audio.currentTime = start / (MS * 1000);
    stopAt = end / (MS * 1000);
    try { await audio.play(); }
    catch (error) { if (error.name !== 'AbortError') say('无法播放听审音轨，请尝试音频控件。', true); }
  }
  audio.addEventListener('timeupdate', () => {
    if (stopAt != null && audio.currentTime >= stopAt) {
      const end = stopAt;
      stop();
      audio.currentTime = end;
    }
  });
  audio.addEventListener('pause', () => { if (audio.paused) stopAt = null; });
  $('listenSubtitleCue').onclick = () => listen(parseTime($('subtitleStart').value), parseTime($('subtitleEnd').value));
  $('subtitleFlagsOnly').onchange = renderCues;
  file.onchange = controls;
  form.oninput = () => { dirty = true; controls(); };
  $('reloadSubtitles').onclick = async () => { if (await discard()) void work(reload); };
  select.onchange = async () => {
    const id = select.value;
    select.value = review.id;
    if (id === review.id || !await discard()) return;
    await work(async () => setReview(await api(path(id))));
  };
  $('transcribeForm').onsubmit = async event => {
    event.preventDefault();
    const source = file.files[0];
    if (!source || busy || !await discard()) return;
    if (!source.size || source.size > 64 * 1024 * 1024) { say('请选择非空且不超过 64 MiB 的文件。', true); return; }
    const query = new URLSearchParams({ name: source.name, language: $('subtitleLanguage').value });
    await work(async () => {
      const next = await api(`/api/subtitles?${query}`, { method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body: source });
      file.value = '';
      setReview(next);
      say(next.cues.length ? '听写已完成。请在下载前核对字幕。' : '没有识别到可用字幕。可试听音轨、手动补写。');
    }, '正在提取音轨并在本机转写…');
  };
  $('addSubtitleCue').onclick = async () => {
    if (!await discard()) return;
    stop();
    const limit = Math.floor(review.duration_ticks / MS) * MS;
    const start = Math.min(Math.floor(audio.currentTime * 1000) * MS, limit - MS);
    selectCue(-1, { start_ticks: start, end_ticks: Math.min(limit, start + 1500 * MS) });
    $('subtitleText').focus();
  };
  async function save(cues, focus) {
    await work(async () => {
      const saved = await api(path(review.id), json('PUT', { expected_revision: review.revision, cues }));
      const match = saved.cues.findIndex(cue => cue.start_ticks === focus);
      setReview(saved, Math.max(0, match));
      say('已保存。原始听写未改动。');
    });
  }
  form.onsubmit = async event => {
    event.preventDefault();
    if (!dirty || !editing || busy) return;
    const cue = { start_ticks: parseTime($('subtitleStart').value), end_ticks: parseTime($('subtitleEnd').value), text: $('subtitleText').value,
      raw_index: editing.raw, reviewed: $('subtitleChecked').checked };
    if (cue.start_ticks < 0 || cue.end_ticks <= cue.start_ticks || cue.end_ticks > review.duration_ticks || !cue.text.trim()) {
      say('请填写正文并检查起止时间（秒，最多三位小数）。', true);
      return;
    }
    const cues = review.cues.slice();
    if (editing.index < 0) cues.push(cue); else cues[editing.index] = cue;
    await save(cues, cue.start_ticks);
  };
  $('removeSubtitleCue').onclick = async () => {
    if (!await confirmAction('移除此字幕段？', '此段不会出现在 SRT 中，仍保留原始听写。', '移除', true)) return;
    const cues = review.cues.filter((_, index) => index !== editing.index);
    await save(cues, cues[editing.index]?.start_ticks ?? cues.at(-1)?.start_ticks);
  };
  $('deleteSubtitleReview').onclick = async () => {
    if (!await confirmAction('删除这份字幕审阅？', '删除本机听审音轨、原始听写及修改。不会删除导入的源文件或已下载的 SRT。', '删除', true)) return;
    await work(async () => {
      await api(path(review.id), json('DELETE', { expected_revision: review.revision }));
      setReview(null);
      await reload();
      say('已删除本机审阅。');
    });
  };
  return { enter: () => { if (!catalog) void work(reload); }, exit: stop };
}
