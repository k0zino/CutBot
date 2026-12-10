import { Button } from '@/components/ui/Button';
import type { CutTask } from '@/lib/types';
import { t } from '@/lib/i18n';
import { goTo } from '@/lib/router';
import { useApp, useLocked } from '@/store/app';
import { taskActive, useRoughCut } from '@/store/roughcut';

const phases: Record<CutTask['phase'], string> = {
  analyzing: '正在准备素材与检查',
  planning: '正在生成方案',
  building: '正在剪辑与导出',
  verifying: '正在验收成片',
  verified: '原生工程和 MP4 已验收',
  reviewed: '审片完成 · 无返修方案',
  stopped: '自动剪辑已停止 · 方案已保存',
  failed: '自动任务未完成',
};

export function CutTaskStatus({ task, inDialog = false }: { task: CutTask; inDialog?: boolean }) {
  const locked = useLocked();
  const active = taskActive(task);

  function openResult() {
    const app = useApp.getState();
    void app.work(async () => {
      try {
        if (!task.result_project) return;
        await app.loadWorkspace(task.result_project);
        useRoughCut.getState().close();
        goTo('studio');
      } catch {
        app.notice(inDialog ? 'roughCutStatus' : 'studioStatus', t('无法打开已验收的工程。'), true);
      }
    });
  }

  return (
    <div id={inDialog ? undefined : 'cutTaskStatus'} className="flex flex-wrap items-center gap-x-3 gap-y-1 rounded-md border border-line bg-raised px-3 py-1.5">
      <p role="status" className="min-w-0 flex-1 text-xs">
        <strong>{t(task.review ? '自动返修' : '自动粗剪')} · {t(phases[task.phase])}</strong>
        {task.error && <span className="ml-2 text-fg-2">{t(task.error)}</span>}
      </p>
      {task.retryable && (
        <Button size="sm" variant="default" disabled={locked} onClick={() => void useRoughCut.getState().startTask({ action: 'retry', run_id: task.run_id }, inDialog)}>
          {t('沿用方案重试')}
        </Button>
      )}
      {!active && task.has_plan && !task.result_project && (
        <Button size="sm" variant="quiet" disabled={locked} onClick={() => void useRoughCut.getState().openTaskPlan(task)}>
          {t(task.phase === 'reviewed' ? '查看审片' : '查看方案')}
        </Button>
      )}
      {task.result_project && (
        <Button size="sm" variant="default" disabled={locked} onClick={openResult}>{t('打开成片')}</Button>
      )}
    </div>
  );
}
