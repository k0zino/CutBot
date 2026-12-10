import { useEffect, useState } from 'react';
import { Button } from '@/components/ui/Button';
import { Notice } from '@/components/ui/feedback';
import { Modal } from '@/components/ui/Modal';
import { Field } from '@/components/ui/surfaces';
import { api, projectRootUrl } from '@/lib/api';
import { reloadAfterWrite, showWriteError, useApp, useLocked } from '@/store/app';
import { t } from '@/lib/i18n';

import type { ProjectSummary } from '@/lib/types';

export function RenameDialog({ project, open, onOpenChange }: {
  project: ProjectSummary; open: boolean; onOpenChange: (open: boolean) => void;
}) {
  const busy = useApp(state => state.busy);
  const locked = useLocked();
  const [name, setName] = useState('');

  useEffect(() => {
    if (!open || !project) return;
    setName(project.name);
    useApp.getState().notice('renameStatus');
  }, [open, project]);

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    const trimmed = name.trim();
    if (!project || !trimmed) return;
    const app = useApp.getState();
    await app.work(async () => {
      try {
        await api(projectRootUrl(project), {
          method: 'PATCH',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ expected_revision: project.revision, name: trimmed }),
        });
        onOpenChange(false);
        await reloadAfterWrite(undefined, app.page === 'studio' ? 'studioStatus' : 'projectsStatus', `${t('已重命名为「')}${trimmed}」`);
      } catch (error) {
        await showWriteError('renameStatus', error, app.data?.project ?? undefined);
      }
    }, 'renameDialog');
  }

  return (
    <Modal
      id="renameDialog"
      open={open}
      onOpenChange={onOpenChange}
      locked={busy}
      size="sm"
      title={t('重命名工程')}
      description={project ? `${project.name} · R${project.revision}` : undefined}
      footer={
        <>
          <Button variant="quiet" onClick={() => onOpenChange(false)} disabled={busy}>
            {t('取消')}
          </Button>
          <Button type="submit" form="renameForm" variant="primary" data-lock disabled={locked}>
            {t('保存名称')}
          </Button>
        </>
      }
    >
      <form id="renameForm" className="grid gap-3" onSubmit={submit}>
        <Field label={t('工程名称')} htmlFor="renameValue">
          <input
            id="renameValue"
            value={name}
            maxLength={120}
            required
            autoFocus
            onChange={event => setName(event.target.value)}
          />
        </Field>
        <Notice slot="renameStatus" />
      </form>
    </Modal>
  );
}
