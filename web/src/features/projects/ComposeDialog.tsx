import { useEffect, useMemo, useState } from 'react';
import { Search, Sparkles } from '@/components/icons';
import { EngineNotice } from '@/components/EngineNotice';
import { Button } from '@/components/ui/Button';
import { Notice } from '@/components/ui/feedback';
import { Modal } from '@/components/ui/Modal';
import { Field } from '@/components/ui/surfaces';
import { api, errorCode, errorMessage, post } from '@/lib/api';
import { secondsFromTicks } from '@/lib/format';
import { goTo } from '@/lib/router';
import type { MotionPlan, Project } from '@/lib/types';
import { reloadAfterWrite, showWriteError, useApp, useLocked } from '@/store/app';
import { t } from '@/lib/i18n';

const ASSET_NAMES: Record<string, string> = { gold_ingot: '金锭', diamond: '钻石', iron_ingot: '铁锭' };
const DEMO_DEPENDENCIES = ['filmcraft', 'effectcraft', 'ffmpeg', 'ffprobe'] as const;

type MotionChoice = 'cute_cube' | 'effect_craft' | null;

export function ComposeDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (open: boolean) => void }) {
  const data = useApp(state => state.data);
  const busy = useApp(state => state.busy);
  const locked = useLocked();
  const presets = data?.presets ?? [];

  const [name, setName] = useState(t('CutBot 示例工程'));
  const [title, setTitle] = useState('CUTBOT');
  const [brief, setBrief] = useState('');
  const [presetId, setPresetId] = useState('minecraft-fast');
  const [musicId, setMusicId] = useState('');
  const [sfxId, setSfxId] = useState('');
  const [scene, setScene] = useState('');
  const [plan, setPlan] = useState<MotionPlan | null>(null);
  const [choice, setChoice] = useState<MotionChoice>(null);
  const [motionText, setMotionText] = useState('');
  const [motionError, setMotionError] = useState('');

  useEffect(() => {
    if (!open) return;
    useApp.getState().notice('composeStatus');
    if (!presets.some(item => item.id === presetId) && presets[0]) setPresetId(presets[0].id);
  }, [open, presets, presetId]);

  const music = useMemo(() => (data?.library ?? []).filter(item => item.kind === 'music' && !item.built_in), [data]);
  const sfx = useMemo(() => (data?.library ?? []).filter(item => item.kind === 'sfx' && !item.built_in), [data]);
  const demoReady = !!data && DEMO_DEPENDENCIES.every(key => data.health[key]?.available);
  const candidate = plan?.candidate;
  const editable = choice === 'effect_craft';

  function resetMotion() {
    setPlan(null);
    setChoice(null);
    setMotionError('');
  }

  async function planMotion() {
    const app = useApp.getState();
    resetMotion();
    await app.work(async () => {
      app.notice('composeStatus', t('正在检查目录和预设槽位，不会启动渲染…'));
      try {
        const query = new URLSearchParams({ preset_id: presetId, scene });
        setPlan(await api<MotionPlan>(`/api/motion/plan?${query}`));
        app.notice('composeStatus');
      } catch (error) {
        app.notice('composeStatus', errorMessage(error), true);
      }
    }, 'composeDialog');
  }

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    if (scene && (!choice || plan?.scene !== scene)) return;
    const text = motionText.trim();
    if (choice === 'effect_craft' && !text) {
      setMotionError(t('请填写要出现在画面上的提示文字。'));
      return;
    }
    const motion = !scene
      ? null
      : choice === 'cute_cube'
        ? { scene, choice: { engine: 'cute_cube', candidate: plan!.candidate } }
        : { scene, choice: { engine: 'effect_craft', text } };
    const app = useApp.getState();
    await app.work(async () => {
      app.notice('composeStatus', t('正在编译原生工程并验收成片…'));
      try {
        const project = await post<Project>('/api/project/demo', {
          name: name.trim(),
          title,
          brief,
          preset_id: presetId,
          music_id: musicId || null,
          sfx_id: sfxId || null,
          motion,
        });
        onOpenChange(false);
        setScene('');
        resetMotion();
        goTo('studio');
        await reloadAfterWrite(project.id, 'studioStatus', t('工程与成片已生成并通过验收'));
      } catch (error) {
        if (errorCode(error) === 'motion_plan_changed') resetMotion();
        await showWriteError('composeStatus', error);
      }
    }, 'composeDialog');
  }

  const badge = choice === 'cute_cube' ? `${t('已选 CuteCube #')}${candidate?.id}` : editable ? t('已选 EffectCraft') : scene ? t('待确认 · 3–6 秒') : t('不添加 · 预留 3–6 秒');

  return (
    <Modal
      id="composeDialog"
      open={open}
      onOpenChange={onOpenChange}
      locked={busy}
      size="lg"
      title={t('体验示例')}
      description={t('用内置素材和所选风格生成 6 秒短片，保存为可编辑的工程和 MP4。无需配置 AI。')}
      footer={
        <>
          <Button variant="quiet" onClick={() => onOpenChange(false)} disabled={busy}>
            {t('取消')}
          </Button>
          <Button
            id="generate"
            type="submit"
            form="composeForm"
            variant="primary"
            disabled={locked || !presetId || !demoReady || (!!scene && !choice)}
          >
            {t('生成示例工程')}
          </Button>
        </>
      }
    >
      <form id="composeForm" className="grid gap-4" onSubmit={submit}>
        <EngineNotice variant="compose" onGuide={() => onOpenChange(false)} />

        <div className="grid grid-cols-2 gap-3">
          <Field label={t('工程名称')} htmlFor="projectName">
            <input id="projectName" value={name} maxLength={120} required onChange={event => setName(event.target.value)} />
          </Field>
          <Field label={t('片头文字')} htmlFor="projectTitle">
            <input id="projectTitle" value={title} maxLength={160} onChange={event => setTitle(event.target.value)} />
          </Field>
        </div>

        <section aria-labelledby="presetLabel" className="grid gap-1.5">
          <h3 id="presetLabel" className="text-xs font-medium text-fg-2">
            {t('风格预设')}
          </h3>
          <div id="presetList" className="overflow-hidden rounded-lg border border-line bg-inset">
            {presets.map(preset => (
              <button
                key={preset.id}
                type="button"
                data-preset={preset.id}
                aria-pressed={preset.id === presetId}
                onClick={() => {
                  if (preset.id !== presetId) resetMotion();
                  setPresetId(preset.id);
                }}
                className="flex w-full items-start gap-2.5 border-b border-line px-3 py-2 text-left last:border-b-0 hover:bg-hover aria-pressed:bg-accent-soft"
              >
                <span
                  aria-hidden="true"
                  className="mt-1 size-3 flex-none rounded-full border border-line-strong aria-pressed:border-accent"
                  data-pressed={preset.id === presetId}
                />
                <span className="min-w-0">
                  <strong className="block text-[13px] font-medium text-fg">{preset.name}</strong>
                  <small className="block text-xs text-fg-3">{preset.description}</small>
                </span>
              </button>
            ))}
          </div>
        </section>

        <div className="grid grid-cols-2 gap-3">
          <Field label={t('配乐')} htmlFor="musicSelect">
            <select id="musicSelect" value={musicId} onChange={event => setMusicId(event.target.value)}>
              <option value="">{t('使用内置音频')}</option>
              {music.map(item => (
                <option key={item.id} value={item.id}>
                  {item.name}
                </option>
              ))}
            </select>
          </Field>
          <Field label={t('音效')} htmlFor="sfxSelect">
            <select id="sfxSelect" value={sfxId} onChange={event => setSfxId(event.target.value)}>
              <option value="">{t('使用内置音频')}</option>
              {sfx.map(item => (
                <option key={item.id} value={item.id}>
                  {item.name}
                </option>
              ))}
            </select>
          </Field>
        </div>

        <details className="rounded-lg border border-line bg-inset px-3 py-2">
          <summary className="flex cursor-pointer items-center gap-2 text-[13px] text-fg">
            <Sparkles className="size-3.5 text-ai" aria-hidden="true" />
            {t('亮点动效')}
            <span id="motionBadge" className="ml-auto text-xs text-fg-3">
              {badge}
            </span>
          </summary>
          <div className="mt-3 grid gap-3">
            <p className="text-xs text-fg-3">{t('查询不渲染。没有合适的免费模板时，可用 EffectCraft 自制。')}</p>
            <div className="flex items-end gap-2">
              <Field label={t('画面用途')} htmlFor="motionScene" className="flex-1">
                <select
                  id="motionScene"
                  value={scene}
                  onChange={event => {
                    setScene(event.target.value);
                    resetMotion();
                  }}
                >
                  <option value="">{t('不添加亮点')}</option>
                  <option value="resources">{t('依次展示三件资源')}</option>
                  <option value="recipe">{t('讲解九宫格配方')}</option>
                  <option value="custom">{t('自定义文字提示')}</option>
                </select>
              </Field>
              <Button
                id="planMotion"
                variant="default"
                disabled={locked || !data || !scene}
                icon={<Search className="size-3.5" aria-hidden="true" />}
                onClick={() => void planMotion()}
              >
                {t('查看方案')}
              </Button>
            </div>

            {plan && (
              <section id="motionPlan" aria-label={t('亮点动效方案')} className="grid gap-2">
                <p id="motionReason" className="text-xs text-fg-2" role="status">
                  {plan.reason}
                </p>
                <div className="overflow-hidden rounded-lg border border-line">
                  {candidate && (
                    <button
                      id="chooseCubeMotion"
                      type="button"
                      aria-pressed={choice === 'cute_cube'}
                      onClick={() => {
                        setChoice('cute_cube');
                        setMotionError('');
                      }}
                      className="flex w-full flex-col gap-0.5 border-b border-line px-3 py-2 text-left hover:bg-hover aria-pressed:bg-accent-soft"
                    >
                      <strong id="cubeMotionName" className="text-[13px] font-medium">
                        CuteCube #{candidate.id} · {candidate.name}
                      </strong>
                      <span id="cubeMotionAssets" className="text-xs text-fg-3">
                        免费 · {secondsFromTicks(candidate.duration_ticks)} 秒 ·{' '}
                        {candidate.default_assets.map(asset => t(ASSET_NAMES[asset] ?? asset)).join('、')}
                      </span>
                    </button>
                  )}
                  <button
                    id="chooseEffectMotion"
                    type="button"
                    aria-pressed={choice === 'effect_craft'}
                    onClick={() => setChoice('effect_craft')}
                    className="flex w-full flex-col gap-0.5 px-3 py-2 text-left hover:bg-hover aria-pressed:bg-accent-soft"
                  >
                    <strong className="text-[13px] font-medium">{t('EffectCraft · 自制提示')}</strong>
                    <span className="text-xs text-fg-3">{t('原生文字和淡入淡出，可在合成中继续调整')}</span>
                  </button>
                </div>
                {editable && (
                  <Field label={t('亮点文字')} htmlFor="motionText">
                    <input
                      id="motionText"
                      value={motionText}
                      maxLength={28}
                      placeholder={t('例如：准备金锭、钻石和铁锭')}
                      onChange={event => {
                        setMotionText(event.target.value);
                        setMotionError('');
                      }}
                    />
                    {motionError && <span className="text-[11px] text-danger">{motionError}</span>}
                  </Field>
                )}
              </section>
            )}
          </div>
        </details>

        <details className="rounded-lg border border-line bg-inset px-3 py-2">
          <summary className="cursor-pointer text-[13px] text-fg">{t('工程备注')}</summary>
          <Field label={t('备注（只保存，不参与生成）')} htmlFor="projectBrief" className="mt-2">
            <textarea id="projectBrief" rows={2} value={brief} onChange={event => setBrief(event.target.value)} />
          </Field>
        </details>

        <Notice slot="composeStatus" />
      </form>
    </Modal>
  );
}
