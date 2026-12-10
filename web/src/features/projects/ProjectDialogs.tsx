import { useEffect, useState } from 'react';
import { goTo } from '@/lib/router';
import { useApp } from '@/store/app';
import { RenameDialog } from '@/features/studio/RenameDialog';
import { projectDialogs, type ProjectDialog } from './actions';
import { ComposeDialog } from './ComposeDialog';
import { NewProjectDialog } from './NewProjectDialog';

/** Project commands must work even when the gallery is not mounted. */
export function ProjectDialogs() {
  const [dialog, setDialog] = useState<ProjectDialog | null>(null);
  useEffect(() => projectDialogs.on(setDialog), []);
  useEffect(() => {
    function shortcut(event: KeyboardEvent) {
      if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey || event.repeat || event.isComposing) return;
      if (document.querySelector('[role="dialog"]')) return;
      const app = useApp.getState();
      if (app.busy || app.pending || !app.data) return;
      if (event.key.toLowerCase() === 'n') {
        event.preventDefault();
        setDialog({ kind: 'blank' });
      } else if (event.key === ',') {
        event.preventDefault();
        goTo('settings');
      }
    }
    document.addEventListener('keydown', shortcut);
    return () => document.removeEventListener('keydown', shortcut);
  }, []);

  const close = () => setDialog(null);
  if (!dialog) return null;
  if (dialog.kind === 'compose') return <ComposeDialog open onOpenChange={close} />;
  if (dialog.kind === 'rename') return <RenameDialog project={dialog.project} open onOpenChange={close} />;
  return <NewProjectDialog mode={dialog.kind} initialFiles={dialog.files} onClose={close} />;
}
