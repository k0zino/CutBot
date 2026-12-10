import { errorMessage, post } from '@/lib/api';
import { useApp } from '@/store/app';
import { useSettings } from '@/store/settings';
import { toast } from '@/store/ui';
import { t } from '@/lib/i18n';

/**
 * One catalog write: `POST /api/services` with the revision this console read,
 * then re-read the catalog. Modal writes report in the dialog's status line,
 * list writes in the page status line.
 */
export async function changeServices(change: unknown, modal: boolean): Promise<boolean> {
  const app = useApp.getState();
  const slot = modal ? 'serviceStatus' : 'settingsStatus';
  const revision = app.catalog?.revision;
  if (revision === undefined) {
    app.notice(slot, t('还没有读到模型服务设置，请先点「刷新状态」。'), true);
    return false;
  }
  let saved = false;
  await app.work(async () => {
    try {
      await post<unknown>('/api/services', { revision, change });
      saved = true;
      if (modal) useSettings.getState().closeServiceDialog();
      toast('模型服务设置已更新');
    } catch (error) {
      useApp.getState().notice(slot, errorMessage(error), true);
    } finally {
      await useApp.getState().loadProviders();
    }
  }, modal ? 'serviceDialog' : null);
  return saved;
}
