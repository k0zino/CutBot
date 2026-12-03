// Read-only projections of native engine receipts. All editing runs through the Rust API.
const TICKS_PER_SECOND = 254016000000;

function rulerInterval(duration) {
  // Choose a 1/2/5 step near six divisions. This is only the display scale.
  const ideal = duration / TICKS_PER_SECOND / 6;
  const unit = 10 ** Math.floor(Math.log10(ideal));
  const scale = [1, 2, 5, 10].find(n => n * unit >= ideal) ?? 10;
  return Math.max(1, Math.round(scale * unit * TICKS_PER_SECOND));
}

export function drawTimeline(mount, sequence, { element, icon, seconds, seek, select, names, thumbnails, agentMarkers, agentTitle }) {
  const duration = sequence.duration;
  if (!Number.isSafeInteger(duration) || duration <= 0) {
    mount.replaceChildren(element('p', 'empty-line', '活动时间线没有可显示的片段。'));
    return null;
  }
  const plot = element('div', 'timeline-chart');
  const headers = element('div', 'track-headers');
  const lanes = element('div', 'track-lanes');
  const ruler = element('div', 'timeline-ruler');
  const playhead = element('div', 'timeline-playhead');
  const position = ticks => `${100 * Math.min(duration, Math.max(0, ticks)) / duration}%`;
  const markerButtons = new Map();
  const clipButtons = new Map();
  let selected;
  let nativeSelected = new Set();

  function selectAt(button, ticks, description) {
    selected?.setAttribute('aria-pressed', 'false');
    button.setAttribute('aria-pressed', 'true');
    selected = button;
    select(description);
    seek(ticks);
  }

  const interval = rulerInterval(duration);
  lanes.style.setProperty('--ruler-step', position(interval));
  function labelTick(ticks, edge) {
    const tick = element('span', `ruler-tick${edge ? ` ${edge}` : ''}`, `${seconds(ticks)}s`);
    tick.style.left = position(ticks);
    ruler.append(tick);
  }
  labelTick(0, 'first');
  for (let ticks = interval; ticks < duration * 0.91; ticks += interval) labelTick(ticks);
  labelTick(duration, 'last');
  ruler.onpointerdown = event => {
    if (event.button !== 0) return;
    const bounds = ruler.getBoundingClientRect();
    const point = Math.min(1, Math.max(0, (event.clientX - bounds.left) / bounds.width));
    seek(Math.round(point * duration));
  };
  headers.append(element('div', 'track-head ruler-head', '轨道'));
  lanes.append(ruler);

  const pins = element('div', 'marker-lane');
  headers.append(element('div', 'track-head marker-head', '标记'));
  for (const marker of sequence.markers || []) {
    if (!Number.isSafeInteger(marker.start) || marker.start < 0) continue;
    const committedByAgent = agentMarkers.some(saved => saved.id === marker.id && saved.name === marker.name && saved.start === marker.start);
    const pin = element('button', `timeline-pin${committedByAgent ? ' agent-pin' : ''}`);
    const description = `${committedByAgent ? 'Agent · ' : ''}${marker.name} · ${seconds(marker.start)} 秒${marker.comment ? ` · ${marker.comment}` : ''}`;
    pin.type = 'button';
    pin.setAttribute('aria-label', description);
    pin.setAttribute('aria-pressed', 'false');
    pin.title = description;
    pin.style.left = `clamp(7px, ${position(marker.start)}, calc(100% - 7px))`;
    pin.onclick = () => selectAt(pin, marker.start, description);
    pins.append(pin);
    markerButtons.set(marker.id, pin);
  }
  if (!pins.childElementCount) pins.append(element('span', 'no-pins', '暂无标记'));
  lanes.append(pins);

  for (const [kind, tracks] of [['video', sequence.video || []], ['audio', sequence.audio || []]]) {
    // Upper video layers sit above the base track; audio tracks follow in native order.
    const indexed = tracks.map((track, i) => [track, i]);
    if (kind === 'video') indexed.reverse();
    for (const [track, i] of indexed) {
      const label = element('div', `track-head ${kind}`);
      const id = `${kind === 'video' ? 'V' : 'A'}${i + 1}`;
      const inactive = track.enabled === false || track.muted === true;
      label.title = `${track.name || id}${track.locked ? ' · 已锁定' : ''}${inactive ? ' · 已停用或静音' : ''}`;
      label.append(icon(kind === 'video' ? 'film' : 'music'), id);
      if (inactive) label.classList.add('track-inactive');
      const lane = element('div', 'timeline-lane ' + kind);
      for (const clip of track.items || []) {
        const start = clip.start;
        const end = clip.end;
        if (!Number.isSafeInteger(start) || !Number.isSafeInteger(end) || end <= start || start >= duration) continue;
        const name = names.get(clip.name) || clip.name || `片段 ${clip.clip}`;
        const titleClip = clip.name === 'title-alpha.mov';
        const description = `${id} · ${name} · ${seconds(Math.max(0, start))}–${seconds(end)} 秒${Number.isSafeInteger(clip.durationFrames) ? ` · ${clip.durationFrames} 帧` : ''}${kind === 'audio' && Number.isFinite(clip.gainDb) ? ` · ${clip.gainDb} dB` : ''}`;
        const clipButton = element('button', `timeline-clip ${kind}${titleClip ? ' motion-clip' : ''}${titleClip && agentTitle ? ' agent-clip' : ''}${inactive || clip.enabled === false ? ' disabled-clip' : ''}`, name);
        const visibleLength = Math.min(end, duration) - Math.max(0, start);
        if (visibleLength <= 0) continue;
        if (kind === 'video' && thumbnails?.has(clip.name)) {
          const thumb = element('img');
          thumb.alt = '';
          thumb.src = thumbnails.get(clip.name);
          thumb.onerror = () => thumb.remove();
          clipButton.prepend(thumb);
        }
        clipButton.type = 'button';
        clipButton.setAttribute('aria-label', description);
        clipButton.setAttribute('aria-pressed', 'false');
        clipButton.title = titleClip && agentTitle ? `${description} · Agent 修改了片头文字` : description;
        clipButton.style.left = position(start);
        clipButton.style.width = position(visibleLength);
        clipButton.onclick = () => selectAt(clipButton, Math.max(0, start), description);
        clipButtons.set(clip.clip, clipButton);
        lane.append(clipButton);
      }
      headers.append(label);
      lanes.append(lane);
    }
  }
  playhead.style.left = '0%';
  lanes.append(playhead);
  plot.append(headers, lanes);
  mount.replaceChildren(plot);
  return {
    play(ticks) { playhead.style.left = position(ticks); },
    nativeSelection(ids = []) {
      const next = new Set(ids);
      for (const id of nativeSelected) if (!next.has(id)) clipButtons.get(id)?.classList.remove('native-selected');
      for (const id of next) if (!nativeSelected.has(id)) clipButtons.get(id)?.classList.add('native-selected');
      nativeSelected = next;
    },
    focusMarker(id) {
      const pin = markerButtons.get(id);
      if (!pin) return false;
      pin.click();
      return true;
    },
  };
}

export function drawLayers(mount, composition, { element }) {
  const layers = composition?.layers || [];
  mount.replaceChildren(...layers.map(layer => {
    const entry = element('div', 'layer-entry');
    const type = layer.type === 'Text' ? '文字' : layer.type;
    entry.title = `图层 ${layer.index} · ${layer.type} · ID ${layer.id}`;
    entry.append(element('code', '', layer.index == null ? '—' : String(layer.index).padStart(2, '0')), element('strong', '', layer.name), element('small', '', type));
    return entry;
  }));
  if (!layers.length) mount.append(element('p', 'empty-line', '活动合成没有图层。'));
}
