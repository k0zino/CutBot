import { api, errorMessage, projectRootUrl } from '@/lib/api';
import { createBus } from '@/lib/bus';
import { t } from '@/lib/i18n';
import { goTo } from '@/lib/router';
import type { ProjectSummary } from '@/lib/types';
import { showWriteError, useApp } from '@/store/app';
import { confirmAction, toast } from '@/store/ui';

export const STARTS = [
  { id: 'cut', title: '多素材粗剪', detail: '选择镜头，生成剪辑方案' },
  { id: 'dialogue', title: '口播去停顿', detail: '对照波形，试听后再剪' },
  { id: 'script', title: '按稿找画面', detail: '从口播稿整理分镜建议' },
] as const;
export type ProjectStart = 'blank' | (typeof STARTS)[number]['id'];
export type ProjectDialog = { kind: ProjectStart; files?: File[] } | { kind: 'compose' } | { kind: 'rename'; project: ProjectSummary };
export const projectDialogs = createBus<ProjectDialog>();

export function byLastEdit(a: ProjectSummary, b: ProjectSummary) {
  return Date.parse(b.updated_at) - Date.parse(a.updated_at);
}

export async function openProject(id: string) {
  const app = useApp.getState();
  if (app.pending) return;
  await app.work(async () => {
    app.notice('projectsStatus');
    try {
      await app.loadWorkspace(id);
      goTo('studio');
    } catch (error) {
      toast(errorMessage(error));
    }
  });
}

export async function removeProject(project: ProjectSummary) {
  const accepted = await confirmAction(
    t('删除工程'),
    `${t('删除「')}${project.name}${t('」及其全部原生工程、历史版本和导出文件。此操作无法撤销。')}`,
    t('删除工程'), true,
  );
  if (!accepted) return;
  const app = useApp.getState();
  const current = app.data?.project?.id === project.id;
  const slot = app.page === 'studio' ? 'studioStatus' : 'projectsStatus';
  await app.work(async () => {
    try {
      await api(`${projectRootUrl(project)}?expected_revision=${project.revision}`, { method: 'DELETE' });
      toast(`${t('已删除「')}${project.name}${t('」')}`);
      await app.loadWorkspace(current ? null : undefined);
      if (current) goTo('projects');
    } catch (error) {
      await showWriteError(slot, error, app.data?.project ?? undefined);
    }
  });
}
