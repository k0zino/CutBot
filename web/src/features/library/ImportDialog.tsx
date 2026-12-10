import { useEffect, useRef, useState, type FormEvent } from 'react';
import { Upload } from '@/components/icons';
import { Button } from '@/components/ui/Button';
import { Notice } from '@/components/ui/feedback';
import { Modal } from '@/components/ui/Modal';
import { Field } from '@/components/ui/surfaces';
import { api } from '@/lib/api';
import type { LibraryItem } from '@/lib/types';
import { reloadAfterWrite, showWriteError, useApp, useLocked } from '@/store/app';
import { t } from '@/lib/i18n';

const MAX_BYTES = 256 * 1024 * 1024;

export function ImportDialog({
  open,
  onOpenChange,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const busy = useApp(state => state.busy);
  const busyDialog = useApp(state => state.busyDialog);
  const locked = useLocked();
  const [kind, setKind] = useState('music');
  const [tags, setTags] = useState('');
  const [hasFile, setHasFile] = useState(false);
  const formRef = useRef<HTMLFormElement>(null);
  const fileRef = useRef<HTMLInputElement>(null);

  // The body is remounted on every open, so a file picked before a cancel is gone.
  useEffect(() => {
    if (!open) return;
    setHasFile(false);
    useApp.getState().notice('importStatus');
  }, [open]);

  async function submit(event: FormEvent) {
    event.preventDefault();
    const file = fileRef.current?.files?.[0];
    if (!file) return;
    const app = useApp.getState();
    if (file.size > MAX_BYTES) {
      app.notice('importStatus', t('单个音频文件不得超过 256 MiB。'), true);
      return;
    }
    const query = new URLSearchParams({
      kind,
      name: file.name.replace(/\.[^.]+$/, ''),
      tags,
      extension: file.name.includes('.') ? (file.name.split('.').pop() ?? '') : '',
    });
    await app.work(async () => {
      useApp.getState().notice('importStatus', `${t('正在导入 ')}${file.name}…`);
      try {
        // The harness only accepts an explicit binary upload for this route.
        await api<LibraryItem>(`/api/library/upload?${query}`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/octet-stream' },
          body: file,
        });
        onOpenChange(false);
        formRef.current?.reset();
        setHasFile(false);
        setTags('');
        setKind('music');
        await reloadAfterWrite(undefined, 'libraryStatus', t('已加入共享音频库'));
      } catch (error) {
        await showWriteError('importStatus', error);
      }
    }, 'importDialog');
  }

  return (
    <Modal
      id="importDialog"
      open={open}
      onOpenChange={onOpenChange}
      locked={busyDialog === 'importDialog'}
      title={t('导入音频')}
      description={t('文件存入共享音频库，可用作示例工程的配乐或音效。')}
      footer={
        <>
          <span className="mr-auto text-[11px] text-fg-3">{t('单个文件不超过 256 MiB')}</span>
          <Button
            id="uploadAudio"
            type="submit"
            form="importForm"
            variant="primary"
            icon={<Upload className="size-4" aria-hidden="true" />}
            disabled={locked || busy || !hasFile}
          >
            {t('加入音频库')}
          </Button>
        </>
      }
    >
      <form id="importForm" ref={formRef} className="grid gap-3" onSubmit={submit}>
        <Field label={t('音频文件')} htmlFor="audioFile">
          <input
            id="audioFile"
            ref={fileRef}
            type="file"
            accept="audio/*,.wav,.mp3,.ogg,.flac,.aac,.m4a"
            required
            onChange={event => setHasFile(!!event.currentTarget.files?.length)}
          />
        </Field>
        <div className="grid grid-cols-2 gap-3">
          <Field label={t('类型')} htmlFor="uploadKind">
            <select id="uploadKind" value={kind} onChange={event => setKind(event.target.value)}>
              <option value="music">{t('配乐')}</option>
              <option value="sfx">{t('音效')}</option>
            </select>
          </Field>
          <Field label={t('标签')} htmlFor="uploadTags">
            <input
              id="uploadTags"
              value={tags}
              placeholder={t('多个标签用逗号隔开')}
              onChange={event => setTags(event.target.value)}
            />
          </Field>
        </div>
        <Notice slot="importStatus" />
      </form>
    </Modal>
  );
}
