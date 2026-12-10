import { api, errorMessage, projectUrl } from '@/lib/api';
import { t } from '@/lib/i18n';
import type { Artifact } from '@/lib/types';
import { useApp } from '@/store/app';
import { useBin } from '@/store/bin';
import { toast } from '@/store/ui';
import { mediaItems } from './binItems';

export const MEDIA_TYPES = '.jpg,.jpeg,.png,.webp,.mp4,.mov,.m4v,.webm,.mkv,.mp3,.wav,.flac,.m4a,.ogg,.aac,.opus';

/** Caller holds the write lock. One invalid file must not hide earlier successes. */
export async function uploadBatch(id: string, batch: File[], slot: string) {
  const errors: string[] = [];
  const roles: string[] = [];
  for (const [index, file] of batch.entries()) {
    useApp.getState().notice(slot, `${t('正在导入 ')}${index + 1} / ${batch.length}  ·  ${file.name}`);
    try {
      if (file.size > 16 * 1024 ** 3) throw new Error(t('单个文件上限为 16 GiB'));
      const body = new FormData();
      body.append('file', file);
      const item = await api<Artifact>(projectUrl({ id }, 'media'), { method: 'POST', body });
      roles.push(item.role);
    } catch (error) {
      errors.push(`${file.name} · ${errorMessage(error)}`);
    }
  }
  return { roles, errors };
}

export async function importMedia(batch: File[]) {
  const app = useApp.getState();
  const current = app.data?.project;
  if (!batch.length || !current || app.busy || app.pending) return;
  const before = mediaItems(current, app.data!.library).length;
  await app.work(async () => {
    const { roles, errors } = await uploadBatch(current.id, batch, 'binStatus');
    if (roles.length) {
      useBin.setState({ query: '', kind: '' });
      try {
        await app.loadWorkspace(current.id);
        const fresh = useApp.getState().data;
        const next = fresh?.project ? mediaItems(fresh.project, fresh.library) : [];
        const added = next.find(item => item.role === roles[0]);
        if (added) app.setPreview(added);
        toast(next.length > before ? `${t('已导入 ')}${next.length - before}${t(' 项素材')}` : t('素材已在工程中'));
      } catch (error) {
        errors.push(errorMessage(error));
      }
    }
    app.notice('binStatus', errors.join('\n'), !!errors.length);
  });
}
