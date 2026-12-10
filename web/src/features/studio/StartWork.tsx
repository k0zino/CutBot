import { useRef, useState } from 'react';
import { ArrowLeft, AudioLines, Note, Scissors, Upload } from '@/components/icons';
import { Button } from '@/components/ui/Button';
import { Notice } from '@/components/ui/feedback';
import { EmptyTimeline } from '@/features/projects/Artwork';
import { t } from '@/lib/i18n';
import { useApp, useLocked, type MediaItem } from '@/store/app';
import { useAssistant } from '@/store/assistant';
import { useDialogue } from '@/store/dialogue';
import { useRoughCut } from '@/store/roughcut';
import { canSeedDialogue } from './binItems';
import { FootageFinder } from './FootageFinder';
import { importMedia, MEDIA_TYPES } from './importMedia';

/** One drop target replaces the empty bin, monitor and timeline in a new draft. */
export function StartWork() {
  const locked = useLocked();
  const finder = useAssistant(state => state.finderOpen);
  const files = useRef<HTMLInputElement>(null);
  const [dragging, setDragging] = useState(false);

  return (
    <section id="startWork" aria-labelledby="startWorkTitle" data-drag={dragging}
      onDragOver={event => {
        if (!event.dataTransfer.types.includes('Files')) return;
        event.preventDefault();
        event.dataTransfer.dropEffect = locked ? 'none' : 'copy';
        setDragging(!locked);
      }}
      onDragLeave={event => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDragging(false);
      }}
      onDrop={event => {
        event.preventDefault();
        setDragging(false);
        void importMedia([...event.dataTransfer.files]);
      }}>
      <div className="start-body">
        <input id="binFiles" type="file" multiple hidden accept={MEDIA_TYPES} ref={files}
          onChange={event => {
            const batch = Array.from(event.target.files ?? []);
            event.target.value = '';
            void importMedia(batch);
          }} />
        {finder ? (
          <div className="script-start">
            <div className="flex items-center justify-between gap-3">
              <h2 id="startWorkTitle">{t('按稿找画面')}</h2>
              <Button id="importMedia" size="sm" icon={<Upload />} disabled={locked}
                onClick={() => files.current?.click()}>{t('导入素材')}</Button>
            </div>
            <FootageFinder />
            <Button variant="quiet" icon={<ArrowLeft />} onClick={() => useAssistant.getState().setFinderOpen(false)}>
              {t('返回工作台')}
            </Button>
          </div>
        ) : (
          <>
            <button type="button" className="first-import" id="importMedia" disabled={locked}
              onClick={() => files.current?.click()}>
              <EmptyTimeline />
              <strong id="startWorkTitle">{dragging ? t('松开即可导入') : t('拖入素材，开始剪辑')}</strong>
              <span>{t('支持视频、图片和音频，可以一次导入多个文件。')}</span>
              <span className="btn import-label"><Upload size={17} />{t('选择文件')}</span>
            </button>
            <Button id="startScript" variant="quiet" icon={<Note size={17} />}
              onClick={() => useAssistant.getState().setFinderOpen(true)}>
              {t('从口播稿开始')}
            </Button>
          </>
        )}
        <Notice slot="binStatus" className="mt-2" />
      </div>
    </section>
  );
}

/** Offer only actions that the current sources can actually support. */
export function DraftActions({ items }: { items: MediaItem[] }) {
  const locked = useLocked();
  const engine = useApp(state => state.data?.health.filmcraft?.available);
  const videos = items.filter(item => item.kind === 'video' && /\.(mp4|mov)$/i.test(item.name));
  const canCut = videos.some(item => item.eligible);
  const canSpeak = videos.some(canSeedDialogue);
  const single = videos.length === 1 && canSpeak;

  return (
    <section className="draft-next" id="blankTimeline">
      <div id="timelineHint">
        <strong>{videos.length ? t('选择剪法') : t('导入视频，开始剪辑')}</strong>
        <p>{!videos.length ? t('剪辑需要 MP4 或 MOV 视频。')
          : !canCut ? t('粗剪支持每段 5 分钟以内、合计不超过 256 MiB 的视频。')
          : !canSpeak ? t('口播剪辑需要 90 秒以内、最高 1080p 的视频。')
          : single ? t('口播可以先试听停顿，也可以按要求生成粗剪方案。')
          : t('在素材库勾选片段，再填写剪辑要求。')}</p>
      </div>
      <div className="flex flex-wrap gap-2">
        {!canCut && !canSpeak && (
          <Button icon={<Upload />} disabled={locked} onClick={() => document.getElementById('importMedia')?.click()}>
            {t('导入视频')}
          </Button>
        )}
        {canSpeak && (
          <Button id="showDialogue" variant={single || !canCut ? 'primary' : 'default'} disabled={locked || !engine}
            icon={<AudioLines size={16} />} onClick={() => useDialogue.getState().openDialog()}>
            {t('口播改片')}
          </Button>
        )}
        {canCut && (
          <Button id="showRoughCut" variant={single ? 'default' : 'primary'} disabled={locked || !engine}
            icon={<Scissors size={16} />} onClick={() => useRoughCut.getState().openDialog()}>
            {t('AI 粗剪')}
          </Button>
        )}
      </div>
    </section>
  );
}
