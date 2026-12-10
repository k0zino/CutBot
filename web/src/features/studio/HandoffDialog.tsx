import { useEffect, useState } from 'react';
import { Download } from '@/components/icons';
import { Button } from '@/components/ui/Button';
import { Modal } from '@/components/ui/Modal';
import { Field } from '@/components/ui/surfaces';
import { errorMessage, post, projectUrl } from '@/lib/api';
import { useApp, useLocked } from '@/store/app';
import { t } from '@/lib/i18n';

const HINTS: Record<string, string> = {
  premiere_xml: '在 Premiere Pro 中选择「文件 → 导入」。XML 引用原位置的素材，搬迁时需要重连。',
  after_effects_aep: '在 After Effects 中打开 AEP。导出前会回读合成与图层，并列出转换限制。',
  after_effects_alpha: '把已渲染的片头作为透明素材导入 After Effects。',
  capcut_mp4: '把上次导出的成片导入剪映专业版或 CapCut，作为一个独立视频素材。',
};

export function HandoffDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
  const project = useApp(state => state.data?.project);
  const busy = useApp(state => state.busy);
  const locked = useLocked();
  const [format, setFormat] = useState('premiere_xml');
  const [status, setStatus] = useState('');
  const [error, setError] = useState(false);
  const [warnings, setWarnings] = useState<string[]>([]);
  const [download, setDownload] = useState<{ href: string; filename: string } | null>(null);

  useEffect(() => {
    if (!open) return;
    setStatus('');
    setError(false);
    setWarnings([]);
    setDownload(null);
  }, [open, format]);

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    if (!project || project.status !== 'ready') return;
    const path = projectUrl(project, `handoff/${format}`);
    const app = useApp.getState();
    await app.work(async () => {
      setWarnings([]);
      setDownload(null);
      setError(false);
      setStatus(t('正在准备并验收交接文件…'));
      try {
        const result = await post<{ filename: string; warnings: string[] }>(path, { expected_revision: project.revision });
        setWarnings(result.warnings);
        setDownload({ href: `${path}?expected_revision=${project.revision}`, filename: result.filename });
        setStatus(`${t('可以下载 ')}${result.filename}`);
      } catch (writeError) {
        setError(true);
        setStatus(errorMessage(writeError));
      }
    }, 'handoffDialog');
  }

  return (
    <Modal
      id="handoffDialog"
      open={open}
      onOpenChange={onOpenChange}
      locked={busy}
      size="md"
      title={t('编辑器交接')}
      description={project ? `${project.name} · R${project.revision}` : undefined}
      footer={
        <>
          <Button id="prepareHandoff" type="submit" form="handoffForm" variant="default" data-lock disabled={locked}>
            {t('准备文件')}
          </Button>
          {download && (
            <a
              id="downloadHandoff"
              href={download.href}
              download={download.filename}
              className="btn inline-flex h-[var(--control-lg)] items-center gap-1.5 rounded-md bg-accent px-3 text-[13px] font-medium text-on-accent hover:bg-accent-hover"
            >
              <Download className="size-4" aria-hidden="true" />
              {t('下载')}
            </a>
          )}
        </>
      }
    >
      <form id="handoffForm" className="grid gap-3" onSubmit={submit}>
        <Field label={t('目标与格式')} htmlFor="handoffFormat">
          <select
            id="handoffFormat"
            value={format}
            data-lock
            disabled={locked}
            onChange={event => setFormat(event.target.value)}
          >
            <option value="premiere_xml">Premiere Pro · FCP 7 XML</option>
            <option value="after_effects_aep">{t('After Effects · 可编辑 AEP')}</option>
            <option value="after_effects_alpha">{t('After Effects · 透明 ProRes MOV')}</option>
            <option value="capcut_mp4">{t('剪映专业版 / CapCut · MP4')}</option>
          </select>
        </Field>
        <p id="handoffHint" className="text-[11px] text-fg-3">
          {t(HINTS[format])}
        </p>
        {status && (
          <p id="handoffStatus" role="status" className={`text-xs ${error ? 'text-danger' : 'text-fg-2'}`}>
            {status}
          </p>
        )}
        <details id="handoffReport" hidden={!warnings.length} className="advanced">
          <summary className="cursor-pointer text-xs text-fg-2">{t('转换报告')}</summary>
          <ul id="handoffWarnings" className="mt-1.5 grid gap-1.5 pl-5 text-xs break-words">
            {warnings.map(warning => (
              <li key={warning}>{warning}</li>
            ))}
          </ul>
        </details>
      </form>
    </Modal>
  );
}
