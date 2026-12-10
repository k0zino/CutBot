import { projectUrl } from '@/lib/api';
import { TICKS_PER_SECOND } from '@/lib/format';
import type { LibraryItem, Project } from '@/lib/types';
import type { MediaItem } from '@/store/app';

const LEGACY_KINDS: Record<string, 'audio' | 'video'> = {
  music: 'audio',
  sfx: 'audio',
  title_alpha: 'video',
  cutecube_animation: 'video',
  effectcraft_highlight: 'video',
};

export const KIND_LABELS = { video: '视频', image: '图片', audio: '音频' } as const;

/** Media the bin can show: project sources plus generated/linked artifacts. */
export function mediaItems(project: Project, library: LibraryItem[]): MediaItem[] {
  const roles = new Set(project.artifacts.map(artifact => artifact.role));
  return project.artifacts.flatMap(({ role, metadata = {}, path }) => {
    // An uploaded asset and its derived copy share one tile.
    if (metadata.asset_role && roles.has(metadata.asset_role)) return [];
    const kind = role.startsWith('asset_')
      ? (metadata.kind as MediaItem['kind'] | undefined)
      : role.startsWith('source_video')
        ? 'video'
        : role.startsWith('source_audio')
          ? 'audio'
          : LEGACY_KINDS[role];
    if (!kind) return [];
    const name =
      metadata.name || library.find(audio => audio.id === metadata.library_id)?.name || path.split(/[\\/]/).pop() || role;
    const eligible =
      ((kind === 'video' && /\.(mp4|mov)$/i.test(name)) ||
        (kind === 'audio' && /\.(wav|mp3|m4a)$/i.test(name))) &&
      !(Number(metadata.duration_ticks) > 300 * TICKS_PER_SECOND || Number(metadata.size) > 256 * 1024 * 1024);
    return [{ ...metadata, name, kind, role, eligible } as MediaItem];
  });
}

// Native probing still checks for audio, rotation metadata and constant frame rate.
export function canSeedDialogue(item: MediaItem): boolean {
  return item.kind === 'video' && /\.(mp4|mov)$/i.test(item.name) &&
    Number(item.duration_ticks ?? 0) <= 90 * TICKS_PER_SECOND && Math.min(item.width ?? 0, item.height ?? 0) <= 1080;
}

export function thumbUrl(project: { id: string; revision: number }, role: string): string {
  const version = role.startsWith('asset_') ? '' : `?v=${project.revision}`;
  return projectUrl(project, `thumbnail/${role}${version}`);
}

/** Clip name on the native timeline → media role it came from. */
export function timelineRoles(project: Project, items: MediaItem[]): Map<string, string> {
  const sources = new Map(items.filter(item => item.kind === 'video').map(item => [item.role, item]));
  const roles = new Map<string, string>();
  for (const artifact of project.artifacts) {
    const source = sources.get(artifact.role) || sources.get(artifact.metadata?.asset_role ?? '');
    if (!source) continue;
    // Native timelines reference the original file name, while the project stores
    // imported media under a content-addressed path: register both keys.
    roles.set(artifact.path.split(/[\\/]/).pop() ?? artifact.role, source.role);
    if (artifact.metadata?.name) roles.set(artifact.metadata.name, source.role);
  }
  return roles;
}

/** Clip name on the native timeline → thumbnail of the media it came from. */
export function timelineThumbnails(project: Project, items: MediaItem[]): Map<string, string> {
  const sources = new Map(items.filter(item => item.kind === 'video').map(item => [item.role, item]));
  const thumbnails = new Map<string, string>();
  for (const artifact of project.artifacts) {
    const source = sources.get(artifact.role) || sources.get(artifact.metadata?.asset_role ?? '');
    if (!source) continue;
    const url = thumbUrl(project, source.role);
    thumbnails.set(artifact.path.split(/[\\/]/).pop() ?? artifact.role, url);
    if (artifact.metadata?.name) thumbnails.set(artifact.metadata.name, url);
  }
  return thumbnails;
}
