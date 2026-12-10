import { useEffect, useMemo, useRef, useState } from 'react';
import { Film, Lock, Music } from '@/components/icons';
import { nativeSelectionBus, playheadBus } from '@/lib/bus';
import { secondsFromTicks, TICKS_PER_SECOND } from '@/lib/format';
import type { FilmCraftView, Sequence, TimelineMarker, TimelineTrack } from '@/lib/types';
import { useApp, type MediaItem } from '@/store/app';
import { useDesk } from '@/store/desk';
import { useLive } from '@/store/live';
import { timelineRoles, timelineThumbnails } from './binItems';
import { seekToTicks } from './playback';
import { t } from '@/lib/i18n';

/** Stable empty list: a fresh [] in a selector would re-render forever. */
const NO_ITEMS: never[] = [];

const TICKS = TICKS_PER_SECOND;

/** Display scale only: a 1/2/5 step near six divisions. */
function rulerInterval(duration: number): number {
  const ideal = duration / TICKS / 6;
  const unit = 10 ** Math.floor(Math.log10(ideal));
  const scale = [1, 2, 5, 10].find(n => n * unit >= ideal) ?? 10;
  return Math.max(1, Math.round(scale * unit * TICKS));
}

const basename = (path: string): string => path.split(/[\\/]/).pop() ?? path;

export function Timeline({ items }: { items: MediaItem[] }) {
  const project = useApp(state => state.data?.project);
  const operations = useApp(state => state.data?.operations ?? NO_ITEMS);
  const library = useApp(state => state.data?.library ?? NO_ITEMS);
  const view = useDesk(state => state.view) as FilmCraftView | null;
  const selectionNote = useDesk(state => state.selection) || t('点选片段或标记以定位。');
  const pendingMarker = useDesk(state => state.pendingMarker);
  const session = useLive(state => state.session);
  const [selected, setSelected] = useState<string | null>(null);

  const sequence: Sequence | null = view?.sequence ?? null;
  const duration = sequence?.duration ?? 0;
  const valid = Number.isSafeInteger(duration) && duration > 0;
  const position = (ticks: number) => `${(100 * Math.min(duration, Math.max(0, ticks))) / duration}%`;

  const names = useMemo(() => {
    const map = new Map<string, string>([
      ['source.mp4', t('合成底片')],
      ['title-alpha.mov', t('EffectCraft 片头')],
      ['highlight-alpha.mov', t('EffectCraft 亮点')],
    ]);
    const cube = project?.artifacts.find(artifact => artifact.role === 'cutecube_animation');
    if (cube) map.set(basename(cube.path), `CuteCube #${cube.metadata?.template_id || t('模板')}`);
    for (const artifact of project?.artifacts ?? []) {
      if ((artifact.provider === 'upload' || artifact.provider === 'import') && artifact.metadata?.name) {
        map.set(basename(artifact.path), artifact.metadata.name);
      }
    }
    for (const audio of library) map.set(basename(audio.path), audio.name);
    return map;
  }, [project, library]);

  const thumbnails = useMemo(() => (project ? timelineThumbnails(project, items) : new Map<string, string>()), [project, items]);
  const roles = useMemo(() => (project ? timelineRoles(project, items) : new Map<string, string>()), [project, items]);
  // The bin and the timeline are one instrument: previewing media lights up its
  // clips, and selecting a clip lights up the media it came from.
  const previewRole = useApp(state => state.preview?.role);

  const agentMarkers = useMemo(() => {
    const visible = operations.filter(
      operation => operation.actor === 'ai' && (!session || operation.revision <= session.status.base_revision),
    );
    return visible
      .filter(operation => operation.kind === 'timeline.marker.add' && operation.payload?.result)
      .map(operation => operation.payload!.result as TimelineMarker);
  }, [operations, session]);

  const latest = session ? null : operations.at(-1);
  const agentTitle = latest?.actor === 'ai' && latest.kind === 'effectcraft.title.edit';

  const playhead = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!valid) return;
    return playheadBus.on(ticks => {
      if (playhead.current) playhead.current.style.left = position(ticks);
    });
  }, [valid, duration]);

  const clipRefs = useRef(new Map<number, HTMLButtonElement>());
  useEffect(
    () =>
      nativeSelectionBus.on(ids => {
        const next = new Set(ids);
        for (const [id, element] of clipRefs.current) element.classList.toggle('native-selected', next.has(id));
      }),
    [],
  );

  function select(key: string, ticks: number, description: string, role?: string) {
    setSelected(key);
    useDesk.getState().setSelection(description);
    useApp.getState().setHighlightRole(role ?? null);
    seekToTicks(ticks);
  }

  const markerDescription = (marker: TimelineMarker, committedByAgent: boolean) =>
    `${committedByAgent ? 'Agent · ' : ''}${marker.name} · ${secondsFromTicks(marker.start)}${t(' 秒')}${
      marker.comment ? ` · ${marker.comment}` : ''
    }`;

  // An activity row asked to locate a marker: focus the pin, or seek if it is gone.
  useEffect(() => {
    if (!pendingMarker || !sequence) return;
    useDesk.getState().setPendingMarker(null);
    const marker = (sequence.markers ?? []).find(item => item.id === pendingMarker.id);
    if (marker) {
      const committed = agentMarkers.some(
        saved => saved.id === marker.id && saved.name === marker.name && saved.start === marker.start,
      );
      select(`pin-${marker.id}`, marker.start, markerDescription(marker, committed));
    } else {
      seekToTicks(pendingMarker.start);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pendingMarker, sequence]);

  if (!sequence) {
    return (
      <>
        <p id="timelineMeta" className="desk-meta">
          {t('已保存的时间线')}
        </p>
        <div id="timeline" className="timeline-scroll" role="group" aria-label={t('FilmCraft 原生轨道与标记')} />
        <p id="timelineSelection" className="selection-note" role="status">
          {selectionNote}
        </p>
      </>
    );
  }

  const rate = sequence.settings?.frame_rate;
  const fps = rate?.num ? `${rate.num}${rate.den === 1 ? '' : `/${rate.den}`} fps` : null;
  const clipCount = [...(sequence.video ?? []), ...(sequence.audio ?? [])].reduce(
    (sum, track) => sum + (track.items?.length ?? 0),
    0,
  );
  const meta = [session && t('会话副本'), sequence.name || t('活动序列'), fps, `${clipCount}${t(' 个片段')}`]
    .filter(Boolean)
    .join(' · ');
  const interval = valid ? rulerInterval(duration) : 1;
  const ticks: number[] = [];
  if (valid) for (let value = interval; value < duration * 0.91; value += interval) ticks.push(value);

  const tracks: { kind: 'video' | 'audio'; track: TimelineTrack; id: string; index: number }[] = [];
  (sequence.video ?? []).forEach((track, index) => tracks.push({ kind: 'video', track, id: `V${index + 1}`, index }));
  (sequence.audio ?? []).forEach((track, index) => tracks.push({ kind: 'audio', track, id: `A${index + 1}`, index }));
  // Upper video layers sit above the base track; audio tracks follow in native order.
  const ordered = [...tracks.filter(item => item.kind === 'video').reverse(), ...tracks.filter(item => item.kind === 'audio')];

  return (
    <>
      <p id="timelineMeta" className="desk-meta">
        {meta}
      </p>
      <div id="timeline" className="timeline-scroll" role="group" aria-label={t('FilmCraft 原生轨道与标记')}>
        {!valid ? (
          <p className="empty-line px-3 py-3 text-xs text-fg-3">{t('活动时间线没有可显示的片段。')}</p>
        ) : (
          <div className="tl-chart" style={{ '--ruler-step': position(interval) } as React.CSSProperties}>
            <div className="track-headers">
              <div className="tl-head ruler-head">{t('轨道')}</div>
              <div className="tl-head marker-head">{t('标记')}</div>
              {ordered.map(({ kind, track, id }) => {
                const inactive = track.enabled === false || track.muted === true;
                return (
                  <div
                    key={id}
                    className={`tl-head ${kind} ${inactive ? 'text-fg-disabled' : ''}`}
                    title={`${track.name || id}${track.locked ? t(' · 已锁定') : ''}${inactive ? t(' · 已停用或静音') : ''}`}
                  >
                    {kind === 'video' ? <Film className="size-3.5" /> : <Music className="size-3.5" />}
                    {id}
                    {track.locked && <Lock className="size-3" />}
                  </div>
                );
              })}
            </div>

            <div className="track-lanes">
              <div
                className="tl-ruler"
                onPointerDown={event => {
                  if (event.button !== 0) return;
                  const bounds = event.currentTarget.getBoundingClientRect();
                  const point = Math.min(1, Math.max(0, (event.clientX - bounds.left) / bounds.width));
                  seekToTicks(Math.round(point * duration));
                }}
              >
                <span className="tl-tick first" style={{ left: position(0) }}>
                  {secondsFromTicks(0)}s
                </span>
                {ticks.map(value => (
                  <span key={value} className="tl-tick" style={{ left: position(value) }}>
                    {secondsFromTicks(value)}s
                  </span>
                ))}
                <span className="tl-tick last" style={{ left: position(duration) }}>
                  {secondsFromTicks(duration)}s
                </span>
              </div>

              <div className="tl-pins">
                {(sequence.markers ?? []).map(marker => {
                  if (!Number.isSafeInteger(marker.start) || marker.start < 0) return null;
                  const committedByAgent = agentMarkers.some(
                    saved => saved.id === marker.id && saved.name === marker.name && saved.start === marker.start,
                  );
                  const description = markerDescription(marker, committedByAgent);
                  const key = `pin-${marker.id}`;
                  return (
                    <button
                      key={key}
                      type="button"
                      className={`tl-pin ${committedByAgent ? 'agent-pin' : ''}`}
                      aria-label={description}
                      aria-pressed={selected === key}
                      title={description}
                      style={{ left: `clamp(7px, ${position(marker.start)}, calc(100% - 7px))` }}
                      onClick={() => select(key, marker.start, description)}
                    />
                  );
                })}
                {!(sequence.markers ?? []).length && <span className="ml-2 text-[10px] text-fg-3">{t('暂无标记')}</span>}
              </div>

              {ordered.map(({ kind, track, id }) => {
                const inactive = track.enabled === false || track.muted === true;
                return (
                  <div key={id} className={`tl-lane ${kind}`}>
                    {(track.items ?? []).map(clip => {
                      const { start, end } = clip;
                      if (!Number.isSafeInteger(start) || !Number.isSafeInteger(end) || end <= start || start >= duration) {
                        return null;
                      }
                      const visibleLength = Math.min(end, duration) - Math.max(0, start);
                      if (visibleLength <= 0) return null;
                      const name = names.get(clip.name ?? '') || clip.name || `${t('片段 ')}${clip.clip}`;
                      const titleClip = clip.name === 'title-alpha.mov';
                      const description = `${id} · ${name} · ${secondsFromTicks(Math.max(0, start))}–${secondsFromTicks(end)}${t(' 秒')}${
                        Number.isSafeInteger(clip.durationFrames) ? ` · ${clip.durationFrames}${t(' 帧')}` : ''
                      }${kind === 'audio' && Number.isFinite(clip.gainDb) ? ` · ${clip.gainDb} dB` : ''}`;
                      const key = `clip-${clip.clip}`;
                      const thumb = kind === 'video' ? thumbnails.get(clip.name ?? '') : undefined;
                      const role = roles.get(clip.name ?? '');
                      const linked = !!role && role === previewRole;
                      return (
                        <button
                          key={key}
                          ref={element => {
                            if (element) clipRefs.current.set(clip.clip, element);
                            else clipRefs.current.delete(clip.clip);
                          }}
                          type="button"
                          className={`tl-clip ${kind} ${titleClip ? 'motion' : ''} ${
                            inactive || clip.enabled === false ? 'disabled-clip' : ''
                          } ${linked ? 'linked' : ''} ${titleClip && agentTitle ? 'agent-clip' : ''}`}
                          aria-label={description}
                          aria-pressed={selected === key}
                          title={titleClip && agentTitle ? `${description}${t(' · Agent 修改了片头文字')}` : description}
                          style={{ left: position(start), width: position(visibleLength) }}
                          onClick={() => select(key, Math.max(0, start), description, role)}
                        >
                          <span className="tl-clip-strip">
                            <span className="truncate">{name}</span>
                          </span>
                          <span className="tl-clip-body">
                            {thumb && <img src={thumb} alt="" onError={event => event.currentTarget.remove()} />}
                            {kind === 'audio' && Number.isFinite(clip.gainDb) && (
                              <span className="text-[10px] opacity-70">{clip.gainDb} dB</span>
                            )}
                          </span>
                        </button>
                      );
                    })}
                  </div>
                );
              })}

              <div ref={playhead} className="tl-playhead" style={{ left: '0%' }} />
            </div>
          </div>
        )}
      </div>
      <p id="timelineSelection" className="selection-note" role="status">
        {selectionNote}
      </p>
    </>
  );
}
