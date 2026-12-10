import { useEffect, useRef, useState } from 'react';
import { Button, IconButton } from '@/components/ui/Button';
import { FileVideo, FolderOpen, Upload, X } from '@/components/icons';
import { Notice } from '@/components/ui/feedback';
import { Modal } from '@/components/ui/Modal';
import { Field } from '@/components/ui/surfaces';
import { canSeedDialogue, mediaItems } from '@/features/studio/binItems';
import { MEDIA_TYPES, uploadBatch } from '@/features/studio/importMedia';
import { errorMessage, post } from '@/lib/api';
import { t } from '@/lib/i18n';
import { goTo } from '@/lib/router';
import type { Project } from '@/lib/types';
import { useApp, useLocked } from '@/store/app';
import { useAssistant } from '@/store/assistant';
import { useDialogue } from '@/store/dialogue';
import { useRoughCut } from '@/store/roughcut';
import { STARTS, type ProjectStart } from './actions';

function nextName() {
  const names = new Set(useApp.getState().data?.projects.map(item => item.name));
  let index = 1;
  while (names.has(`${t('未命名工程 ')}${index}`)) index++;
  return `${t('未命名工程 ')}${index}`;
}

export function NewProjectDialog({ mode, initialFiles = [], onClose }: {
  mode: ProjectStart;
  initialFiles?: File[];
  onClose: () => void;
}) {
  const locked = useLocked();
  const [name, setName] = useState(() =>
    initialFiles.length === 1 ? initialFiles[0].name.replace(/\.[^.]+$/, '').slice(0, 120) || nextName() : nextName(),
  );
  const [files, setFiles] = useState<File[]>(initialFiles);
  const [script, setScript] = useState('');
  const [drag, setDrag] = useState(false);
  const [createdId, setCreatedId] = useState('');
  const [errors, setErrors] = useState<string[]>([]);
  const input = useRef<HTMLInputElement>(null);
  const picker = useRef<HTMLInputElement>(null);
  const start = STARTS.find(item => item.id === mode);
  const needsVideo = mode === 'cut' || mode === 'dialogue';
  const accepted = needsVideo ? '.mp4,.mov' : MEDIA_TYPES;
  const canCreate = name.trim() && (!needsVideo || files.length) && (mode !== 'script' || script.trim());

  useEffect(() => {
    useApp.getState().notice('newProjectStatus');
    const frame = requestAnimationFrame(() => input.current?.select());
    return () => cancelAnimationFrame(frame);
  }, []);

  function choose(batch: FileList | null) {
    if (locked || !batch?.length) return;
    const next = [...batch];
    const app = useApp.getState();
    if (needsVideo && next.some(file => !/\.(mp4|mov)$/i.test(file.name))) {
      app.notice('newProjectStatus', t('请选择 MP4 或 MOV 视频。'), true);
      return;
    }
    if (mode === 'dialogue' && next.length !== 1) {
      app.notice('newProjectStatus', t('请选择一段口播视频。'), true);
      return;
    }
    const combined = mode === 'dialogue' ? next : [...files, ...next];
    if (mode === 'cut' && (combined.length > 8 || combined.reduce((sum, file) => sum + file.size, 0) > 256 * 1024 ** 2)) {
      app.notice('newProjectStatus', t('粗剪最多选 8 段视频，合计不超过 256 MiB。'), true);
      return;
    }
    app.notice('newProjectStatus');
    setFiles(combined);
  }

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    if (locked || !canCreate) return;
    const app = useApp.getState();
    const result = await app.work(async () => {
      let id = createdId;
      let issues = errors;
      try {
        if (!id) {
          const project = await post<Project>('/api/projects', { name: name.trim() });
          id = project.id;
          // Reopening a project after a read error must not create a second copy.
          setCreatedId(id);
          issues = (await uploadBatch(id, files, 'newProjectStatus')).errors;
          setErrors(issues);
        }
        await app.loadWorkspace(id);
        return { issues };
      } catch (error) {
        app.notice('newProjectStatus', errorMessage(error), true);
      }
    }, 'newProjectDialog');
    if (!result) return;
    const fresh = useApp.getState();
    const data = fresh.data!;
    const videos = mediaItems(data.project!, data.library).filter(item => item.kind === 'video');
    if (!fresh.panels.bin) fresh.togglePanel('bin');
    if (!fresh.panels.viewer) fresh.togglePanel('viewer');
    onClose();
    goTo('studio');
    if (result.issues.length) {
      fresh.notice('binStatus', result.issues.join('\n'), true);
    } else if (mode === 'script') {
      useAssistant.getState().setScript(script.trim());
      useAssistant.getState().setFinderOpen(true);
    } else if (data.health.filmcraft?.available && videos.length) {
      if (mode === 'dialogue' && videos.some(canSeedDialogue)) useDialogue.getState().openDialog();
      if (mode === 'cut' && videos.every(item => item.eligible)) useRoughCut.getState().openDialog({ fresh: true });
    }
  }

  return (
    <Modal id="newProjectDialog" open onOpenChange={onClose} locked={locked} size="md"
      title={start ? t(start.title) : t('新建工程')} icon={<FolderOpen size={22} />}
      description={mode === 'script' ? t('文稿暂存在当前窗口，点击「AI 配画面」后才会发送。')
        : mode === 'cut' ? t('新建工程并导入素材，下一步填写剪辑要求。')
        : mode === 'dialogue' ? t('导入一段原片，在新工程里检查停顿并试听。') : undefined}
      footer={
        <>
          <Button variant="quiet" disabled={locked} onClick={onClose}>{t('取消')}</Button>
          <Button type="submit" form="newProjectForm" variant="primary" disabled={locked || !canCreate}>
            {createdId && !locked ? t('重新打开工程') : t('创建并打开')}
          </Button>
        </>
      }>
      <form id="newProjectForm" className="grid gap-4" onSubmit={submit}>
        <Field label={t('工程名称')} htmlFor="blankName">
          <input id="blankName" ref={input} value={name} maxLength={120} required autoFocus
            disabled={locked || !!createdId} onChange={event => setName(event.target.value)} />
        </Field>
        {mode === 'script' ? (
          <Field label={t('口播稿')} htmlFor="newScript">
            <textarea id="newScript" required rows={6} maxLength={8000} value={script} disabled={locked || !!createdId}
              placeholder={t('粘贴或输入口播稿…')} onChange={event => setScript(event.target.value)} />
          </Field>
        ) : (
          <fieldset disabled={locked || !!createdId} className="grid min-w-0 gap-2">
            <input ref={picker} type="file" id="newMedia" hidden multiple={mode !== 'dialogue'} accept={accepted}
              onChange={event => { choose(event.target.files); event.target.value = ''; }} />
            <button type="button" className="import-drop" data-drag={drag} onClick={() => picker.current?.click()}
              onDragOver={event => { event.preventDefault(); setDrag(true); }}
              onDragLeave={() => setDrag(false)}
              onDrop={event => { event.preventDefault(); setDrag(false); choose(event.dataTransfer.files); }}>
              <Upload size={24} />
              <strong>{t('点击选择文件或拖到这里')}</strong>
              <span>{mode === 'cut' ? t('MP4 / MOV · 最多 8 段，每段 5 分钟以内，合计 256 MiB')
                : mode === 'dialogue' ? t('一段带原声的 MP4 / MOV · 最长 90 秒，最高 1080p') : t('视频、图片、音频，也可以稍后导入')}</span>
            </button>
            {files.length > 0 && <ul className="max-h-40 overflow-auto">
              {files.map((file, index) => (
                <li key={index} className="flex items-center gap-2 py-1 text-xs">
                  <FileVideo size={16} className="shrink-0 text-fg-3" />
                  <span className="min-w-0 flex-1 truncate">{file.name}</span>
                  <span className="text-fg-3">{(file.size / 1048576).toFixed(1)} MiB</span>
                  <IconButton size="sm" label={`${t('移除')} ${file.name}`}
                    onClick={() => { setFiles(files.filter((_, i) => i !== index)); useApp.getState().notice('newProjectStatus'); }}>
                    <X />
                  </IconButton>
                </li>
              ))}
            </ul>}
          </fieldset>
        )}
        <Notice slot="newProjectStatus" />
      </form>
    </Modal>
  );
}
