import { BrandMark } from '@/components/BrandMark';
import { ArrowRight, Check, ChevronRight, Play, Plus } from '@/components/icons';
import { Button } from '@/components/ui/Button';
import { Modal } from '@/components/ui/Modal';
import { projectDialogs } from '@/features/projects/actions';
import { t } from '@/lib/i18n';
import { goTo } from '@/lib/router';
import { useApp, useLocked } from '@/store/app';
import { useGuide, markGuideSeen } from '@/store/guide';
import { useSettings } from '@/store/settings';

export function GuideDialog() {
  const open = useGuide(state => state.open);
  const data = useApp(state => state.data);
  const locked = useLocked();
  const model = useApp(state => state.providers.some(item => item.configured && item.adapter_available && item.default_model));
  const project = data?.project;
  const canResume = project?.status === 'ready' || (project?.status === 'draft' && project.preset_id === 'blank');
  const engine = !!data?.health.filmcraft?.available;
  const steps = [
    [t('准备素材'), t('新建工程，导入视频或粘贴口播稿。')],
    [t('选择剪法'), t('单条口播可以对照波形去停顿，多段视频可以先生成粗剪方案。')],
    [t('检查成片'), t('在工作台预览，确认后保存 MP4 或交给其他编辑器。')],
  ];

  function close() {
    markGuideSeen();
    useGuide.getState().closeGuide();
  }

  function setup(target: 'engines' | 'models') {
    close();
    goTo('settings');
    if (target === 'engines') useSettings.getState().focusEngines();
    else useSettings.getState().openModelConsole();
  }

  return (
    <Modal
      id="guideDialog" open={open} onOpenChange={close} className="welcome" size="md"
      title={t('欢迎使用 CutBot')} icon={<BrandMark size={30} />}
      description={t('从第一段素材到第一版成片')}
      footer={
        <>
          <Button variant="quiet" disabled={locked || !data} icon={<Play size={15} />}
            onClick={() => { close(); projectDialogs.emit({ kind: 'compose' }); }}>
            {t('体验示例')}
          </Button>
          <Button variant="primary" disabled={locked || !data} icon={canResume ? <ArrowRight /> : <Plus />}
            onClick={() => {
              close();
              if (canResume) goTo('studio');
              else projectDialogs.emit({ kind: 'blank' });
            }}>
            {canResume ? t('继续剪辑') : t('新建工程')}
          </Button>
        </>
      }>
      <ol className="welcome-steps">
        {steps.map(([title, detail], index) => (
          <li key={title}>
            <span>{index + 1}</span>
            <div><strong>{title}</strong><p>{detail}</p></div>
          </li>
        ))}
      </ol>
      <div className="welcome-checks">
        <button type="button" onClick={() => setup('engines')}>
          {engine && <Check size={15} weight="bold" className="text-ok" />}
          {engine ? t('剪辑引擎已就绪') : t('设置剪辑引擎')}
          <ChevronRight />
        </button>
        <button type="button" onClick={() => setup('models')}>
          {model && <Check size={15} weight="bold" className="text-ok" />}
          {model ? t('已配置模型') : t('配置模型（可选）')}
          <ChevronRight />
        </button>
      </div>
    </Modal>
  );
}
