import type { Operation, Project } from '@/lib/types';

const RENDER_KINDS = new Set([
  'dialogue.seed',
  'dialogue.cut',
  'dialogue.undo',
  'project.compile',
  'project.rough_cut',
  'timeline.render',
  'timeline.narration',
  'project.rollback',
  'effectcraft.sync',
  'effectcraft.title.edit',
]);

/** Revision of the last operation that actually re-rendered the exported film. */
export function exportRevisionOf(project: Project | null, operations: Operation[]): number {
  if (!project) return 0;
  const rendered = operations.findLast(
    operation =>
      RENDER_KINDS.has(operation.kind) ||
      (operation.kind === 'timeline.edit_batch' && operation.payload?.receipt?.media_refreshed === true),
  );
  return rendered?.revision ?? project.revision;
}
