import { useEffect, useMemo, useRef, useState } from 'react';
import { Button } from '@/components/ui/Button';
import { Notice } from '@/components/ui/feedback';
import { CaretRight } from '@/components/icons';
import { CheckLabel, Field } from '@/components/ui/surfaces';
import { modelLabel } from '@/features/settings/servicesModel';
import { mediaItems, thumbUrl } from '@/features/studio/binItems';
import { SkillPicker } from '@/features/studio/SkillPicker';
import { api, errorMessage, post, projectUrl } from '@/lib/api';
import { secondsAt } from '@/lib/format';
import type { RoughCutRun } from '@/lib/types';
import { useApp, useLocked, visionProviders } from '@/store/app';
import { useSettings } from '@/store/settings';
import { goTo } from '@/lib/router';
import { ServiceDialog } from '@/features/settings/ServiceDialog';
import { useAssistant } from '@/store/assistant';
import { useRoughCut } from '@/store/roughcut';
import { toast } from '@/store/ui';
import { CutSummary } from './CutSummary';
import { CutTaskStatus } from './CutTaskStatus';
import { DeliveryPanel } from './DeliveryPanel';
import { LocalEdit } from './LocalEdit';
import { ReviewEvidence } from './ReviewEvidence';
import { useReviewStage } from './reviewStage';
import { t } from '@/lib/i18n';

/** Stable empty list: a fresh [] in a selector would re-render forever. */
const NO_ITEMS: never[] = [];

function millis(text: string): number {
  if (!/^\d{1,3}(\.\d{1,3})?$/.test(text)) throw new Error(t('请输入秒数，最多 3 位小数。'));
  const [whole, part = ''] = text.split('.');
  const value = Number(whole) * 1000 + Number(part.padEnd(3, '0'));
  if (value < 1 || value > 180000) throw new Error(t('时长必须大于 0 且不超过 180 秒。'));
  return value;
}

export function RoughCutPanel() {
  const open = useRoughCut(state => state.open);
  const editable = useApp(state => state.catalog?.editable);
  const [addingService, setAddingService] = useState(false);
  const review = useRoughCut(state => state.review);
  const local = useRoughCut(state => state.local);
  const external = useRoughCut(state => state.external);
  const run = useRoughCut(state => state.run);
  const building = useRoughCut(state => state.building);
  const unattendedStopped = useRoughCut(state => state.unattendedStopped);
  const task = useRoughCut(state => state.watchingTask ? state.task : null);
  const formKey = useRoughCut(state => state.formKey);
  const request = useRoughCut(state => state.request);

  const project = useApp(state => state.data?.project);
  const library = useApp(state => state.data?.library ?? NO_ITEMS);
  const providers = useApp(state => state.providers);
  const selection = useApp(state => state.binSelection);
  const locked = useLocked();

  const vision = useMemo(() => visionProviders(providers), [providers]);
  const items = useMemo(() => (project ? mediaItems(project, library) : []), [project, library]);
  const eligible = useMemo(() => items.filter(item => item.eligible), [items]);

  const [name, setName] = useState('');
  const [brief, setBrief] = useState('');
  const [target, setTarget] = useState('');
  const [fps, setFps] = useState('');
  const [encoding, setEncoding] = useState('publish');
  const [sizeCap, setSizeCap] = useState(20);
  const [exactDuration, setExactDuration] = useState('');
  const [mustSay, setMustSay] = useState('');
  const [endText, setEndText] = useState('');
  const [endHold, setEndHold] = useState('');
  const [provider, setProvider] = useState('');
  const [executionMode, setExecutionMode] = useState('confirm');
  const [includeDialogue, setIncludeDialogue] = useState(false);
  const [cacheDialogue, setCacheDialogue] = useState(false);
  const [reviewFocus, setReviewFocus] = useState('');
  const [reviewMode, setReviewMode] = useState('model');
  const [learnAfterCut, setLearnAfterCut] = useState(false);
  const [confirmed, setConfirmed] = useState(false);
  const [nativeClosed, setNativeClosed] = useState(false);

  // Every open starts from the project defaults; the assistant may preset a brief.
  useEffect(() => {
    if (!open || !project) return;
    const draft = project.status === 'draft';
    setName(draft ? project.name : `${project.name.slice(0, 115)}${t(' · 粗剪')}`);
    setBrief(review ? '' : request?.brief ?? '');
    setTarget('');
    setFps('');
    setEncoding('publish');
    setSizeCap(20);
    setExactDuration('');
    setMustSay('');
    setEndText('');
    setEndHold('');
    // Prefer the current conversation model if it can inspect frames.
    const assistant = useAssistant.getState().providerId;
    const preferred = [request?.provider, assistant, vision[0]?.id].find(
      id => id && vision.some(item => item.id === id),
    );
    setProvider(preferred ?? '');
    setExecutionMode('confirm');
    setIncludeDialogue(false);
    setCacheDialogue(false);
    setReviewFocus(review ? request?.brief ?? '' : '');
    setReviewMode(external ? 'external' : 'model');
    setLearnAfterCut(false);
    setConfirmed(false);
    setNativeClosed(false);
    useReviewStage.getState().inspect(null);
    if (!review) {
      const videos = eligible.filter(item => item.kind === 'video');
      if (!useApp.getState().binSelection.length && videos.length <= 8) {
        useApp.getState().setBinSelection(videos.map(item => item.role));
      }
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, formKey]);

  // A new plan must be confirmed again.
  useEffect(() => {
    setConfirmed(false);
    setNativeClosed(false);
    setLearnAfterCut(false);
    useReviewStage.getState().inspect(null);
  }, [run?.run_id, run?.status, run?.planner?.key]);

  const unattended = !external && executionMode === 'unattended';
  const pending = run?.status === 'pending_confirmation';
  const canConfirm = !!pending && !unattendedStopped;
  const waiting = !local && run?.status === 'awaiting_proposal';
  const showForm = !local && !building && !run && !task;
  const showReview = !building && !!run && !task;
  const inBuild = review || building || !!pending || !!task?.has_plan;
  const buildGloss = local ? t('局部修改') : review ? t('审片与返修') : t('剪辑与导出');
  const narrated = !!run?.review?.has_narration || run?.review?.comparison?.kind === 'narration';
  const draft = project?.status === 'draft';
  const selectedModel = vision.find(item => item.id === provider);
  const chosen = eligible.filter(item => selection.includes(item.role));
  const selectionHint = review ? '' :
    chosen.length !== selection.length || chosen.length > 8 || !chosen.some(item => item.kind === 'video')
      ? t('请选择 1 至 8 个素材，至少一段视频。')
      : chosen.reduce((sum, item) => sum + Number(item.size ?? 0), 0) > 256 * 1024 ** 2
        ? t('素材合计不能超过 256 MiB。') : '';
  const missingModel = !external && !selectedModel;
  const submitHint = selectionHint || (!review && !brief.trim() ? t('请填写剪辑要求。') : '');

  function manageModels() {
    if (editable && !vision.length) {
      setAddingService(true);
      return;
    }
    useRoughCut.getState().setResume(project?.id ?? null, review ? reviewFocus : brief);
    useRoughCut.getState().close();
    useSettings.getState().openModelConsole();
    goTo('settings');
  }

  const submitLabel = external
    ? review
      ? t('开始本机检查')
      : t('准备剪辑任务')
    : unattended
      ? review
        ? t('审片并自动返修')
        : t('规划并自动剪辑')
      : review
        ? t('调用模型审片')
        : t('生成剪辑方案');

  const disclosure = external
    ? t('创建本机任务。交给 Codex 后，它可读取要求、选用的技能、截图和你同意分享的听写。')
    : review
      ? t('将要求、选用的技能、方案、测量结果、原素材和成片截图发给所选模型，调用一次。模型不会听到声音。')
      : t('将要求、交付条件、技能和样帧发给模型。每段最多 17 张，可补看 12 张高清或局部图，最多调用两次。只选候选的模型不支持条件提取与自由编排。');

  const executionHint = unattended
    ? t('方案通过预检后直接剪辑并验收。遇到需要人工试听的原话会停止并保存方案。')
    : t('先看剪辑方案和交付条件，由你决定是否开始剪辑。');

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    if (!project || locked || missingModel || submitHint) return;
    const rough = useRoughCut.getState();
    if (review) {
      const input = {
        expected_revision: project.revision,
        focus: reviewFocus,
        provider: external ? null : provider,
        transcribe: includeDialogue,
        cache_dialogue: cacheDialogue,
      };
      if (unattended) await rough.startTask({ action: 'review', input }, true);
      else await rough.plan(
          () => post<RoughCutRun>(projectUrl(project, 'cut-review'), input),
          `${t('正在检查实际成片')}${input.provider ? t('并请求模型复审…') : '…'}`,
        );
      return;
    }

    const form = new FormData();
    form.set('name', name);
    form.set('brief', brief);
    form.set('output_size', target);
    form.set('fps', fps);
    form.set('encoding', encoding);
    if (mustSay) form.set('required_quote', mustSay);
    if (!external && provider) form.set('provider', provider);
    if (includeDialogue) form.set('include_dialogue', 'yes');
    if (includeDialogue && cacheDialogue) form.set('cache_dialogue', 'yes');
    try {
      const duration = exactDuration.trim();
      const text = endText.trim();
      const hold = endHold.trim();
      if (!!text !== !!hold) throw new Error(t('片尾文字和最短停留时间需要一起填写。'));
      const lock: Record<string, unknown> = {};
      if (duration) lock.duration_ms = millis(duration);
      if (text) lock.end_title = { text, min_ms: millis(hold) };
      if (text || duration) form.set('required', JSON.stringify(lock));
      if (encoding === 'limit') form.set('encoding', String(sizeCap));
    } catch (error) {
      useApp.getState().notice('roughCutStatus', errorMessage(error), true);
      return;
    }
    form.set('bin', JSON.stringify({ project_id: project.id, expected_revision: project.revision, roles: selection }));
    form.set('skills', JSON.stringify(useAssistant.getState().selection()));
    if (unattended) {
      const fields = Object.fromEntries(Array.from(form.entries(), ([key, value]) => [key, String(value)]));
      await rough.startTask({ action: 'cut', expected_revision: project.revision, fields }, true);
    } else await rough.plan(
      () => api<RoughCutRun>('/api/rough-cuts', { method: 'POST', body: form }),
      form.get('provider') ? t('正在准备素材并生成剪辑方案…') : t('正在准备素材与样帧…'),
    );
  }

  async function apply() {
    if (!run || run.status !== 'pending_confirmation' || unattendedStopped) return;
    if (local && !nativeClosed) return;
    const auditioned = !!run.delivery_check?.voice_starts.length;
    if (run.delivery_check && !confirmed) {
      document.getElementById('deliveryPanel')?.scrollIntoView({ block: 'center' });
      document.getElementById('confirmDelivery')?.focus({ preventScroll: true });
      useApp
        .getState()
        .notice(
          'roughCutStatus',
          auditioned ? t('请试听列出的台词，核对交付条件并勾选确认。') : t('请核对交付条件并勾选确认。'),
          true,
        );
      return;
    }
    const verified = await useApp
      .getState()
      .work(
        () =>
          useRoughCut.getState().build(run, {
            confirmed: true,
            delivery_key: run.delivery_check?.key,
             auditioned,
             manual_key: run.planner?.key,
             confirm_native_closed: local && nativeClosed,
          }),
        'roughCutDialog',
      );
    if (learnAfterCut && verified) await useAssistant.getState().afterCut(verified);
    // A rough cut (not a revision or a partial change) may review itself.
    if (verified && !run.review && !local) await useRoughCut.getState().autoReview(verified);
  }

  async function copyTask() {
    if (!run) return;
    const task =
      `${t('请用 CutBot MCP 剪辑任务 ')}${run.run_id}${t('。用 get_rough_cut 读要求和技能，用 rough_cut_frame 的 frames 批量看样帧和动作前后。')}` +
      (narrated
        ? t('素材 0 是含旁白的最终成片。检查新混音，只用 submit_cut_review 提交报告，edit 写 null。')
        : run.review
        ? t('用素材 0 看实际成片，按原要求和审片重点复查，用 submit_cut_review 提交报告，局部返修只写改动字段。')
        : t('根据用途决定分辨率和构图，按 frame_rate 编排声画，遵守 target、required 和 required_quote，提取交付条件到 delivery。必要时用 detail 复看局部，用 pan 跟随主体，用 propose_rough_cut 提交。')) +
      t('提交成功即可停下。我回 CutBot 确认，软件负责渲染、工程回读和成片解码。');
    try {
      await navigator.clipboard.writeText(task);
      toast('已复制任务说明');
    } catch {
      const field = document.getElementById('roughCutRunId');
      if (field) field.textContent = task;
    }
  }

  const heading = local ? t('局部修改') : review ? t('审片与返修') : external ? t('交给 Codex') : t('AI 粗剪');
  const assistantProviderId = useAssistant(state => state.providerId);
  const model = providers.find(item => item.id === assistantProviderId)?.default_model;
  const reviewTitle = local
    ? pending ? t('修改预览已验收') : t('在当前剪辑上修改')
    : unattendedStopped
    ? t('自动剪辑已停止 · 方案已保存')
    : waiting
      ? run?.review
        ? t('本机检查完成')
        : t('等 Codex 提交剪辑方案')
      : pending
        ? run?.review
          ? t('按这份方案返修并另存？')
          : t('按这份方案开始剪辑？')
        : t('审片完成 · 无返修方案');

  const reviewDetails = local
    ? `${run?.name ?? ''} · R${run?.expected_revision ?? ''}`
    : !waiting
    ? [
        run?.name,
        run?.planner.kind === 'manual' ? t('人工修改') : run?.planner.model || t('外部协作'),
        run ? `${t('成片 ')}${secondsAt(run.duration_frames, run.frame_rate)}` : '',
        run?.planner.usage && (run.planner.usage.input_tokens != null || run.planner.usage.output_tokens != null)
          ? `${t('服务商报告 token · 输入 ')}${run.planner.usage.input_tokens ?? t('未知')}${t(' / 输出 ')}${run.planner.usage.output_tokens ?? t('未知')}`
          : '',
        run?.planner.reviewed_frames?.length ? `${t('模型补看了 ')}${run.planner.reviewed_frames.length}${t(' 帧')}` : '',
      ]
        .filter(Boolean)
        .join(' · ')
    : t('将任务说明复制给已连接的 Codex，提交后点刷新方案。');

  const card = useRef<HTMLElement>(null);

  // Opening the task should bring it into view inside the conversation column.
  useEffect(() => {
    if (open) card.current?.scrollIntoView({ block: 'start' });
  }, [open]);

  if (!open) return null;

  return (
    <section
      id="roughCutDialog"
      ref={card}
      aria-label={heading}
      className="cut-card min-w-0"
    >
      <div className="cut-card-scroll">
      <ol className="cut-stages" aria-label={t('剪辑阶段')}>
        <li
          id="cutPlanStage"
          aria-current={!inBuild ? 'step' : undefined}
          className={!inBuild ? 'active' : ''}
        >
          <span className="cut-stage-index">1</span>
          <strong>{t('规划')}</strong>
        </li>
        <li
          id="cutBuildStage"
          aria-current={inBuild ? 'step' : undefined}
          className={inBuild ? 'active' : ''}
        >
          <span className="cut-stage-index">2</span>
          <strong>{buildGloss}</strong>
        </li>
      </ol>

      <Notice slot="roughCutStatus" className="mb-3" />
      {task && <CutTaskStatus task={task} inDialog />}

      {showForm && (
        <form id="roughCutForm" className="cut-form grid" onSubmit={submit}>
          <fieldset
            id="cutInputs"
            hidden={review}
            disabled={locked || review}
            className="cut-fields grid min-w-0 gap-3"
          >
            <div className="grid content-start gap-2.5">
            <h3 className="cut-section-title">{t('素材')}<small>{selection.length} / 8</small></h3>
            <Field label={<span id="roughCutDestination">{draft ? t('当前工程') : t('另存为新工程')}</span>} htmlFor="roughCutName" className={draft ? 'hidden' : ''}>
              <input
                id="roughCutName"
                name="name"
                value={name}
                maxLength={120}
                required
                readOnly={draft}
                onChange={event => setName(event.target.value)}
              />
            </Field>

            <div
              id="roughCutAssets"
              className="cut-assets grid max-h-[180px] gap-1 overflow-auto"
              role="group"
              aria-label={t('选择视频和音频')}
            >
              {eligible.map(item => {
                const checked = selection.includes(item.role);
                return (
                  <label
                    key={item.role}
                    title={item.name}
                    className="grid cursor-pointer grid-cols-[auto_14px_70px_minmax(0,1fr)] items-center gap-2.5 rounded px-2 py-1 hover:bg-hover"
                  >
                    <input
                      type="checkbox"
                      className="clip-check"
                      checked={checked}
                      aria-label={`${t('选入粗剪 ')}${item.name}`}
                      onChange={() => useApp.getState().toggleBinRole(item.role)}
                    />
                    <b className="cut-index font-mono text-[11px] text-accent">
                      {checked ? selection.indexOf(item.role) + 1 : ''}
                    </b>
                    <span className="thumbnail rounded">
                      {project && <img src={thumbUrl(project, item.role)} alt="" loading="lazy" />}
                    </span>
                    <span className="clip-name truncate text-xs">{item.name}</span>
                  </label>
                );
              })}
              {!eligible.length && (
                <Button
                  variant="default"
                  size="sm"
                  className="justify-self-start"
                  onClick={() => {
                    useRoughCut.getState().close();
                    document.getElementById('binFiles')?.click();
                  }}
                >
                  {t('导入视频')}
                </Button>
              )}
            </div>
            <p className="text-[11px] text-fg-3">
              {t('最多 8 个素材，至少一段视频。支持 MP4 / MOV 和 WAV / MP3 / M4A，每段最多 5 分钟，合计 256 MiB。可用编号指定旁白与配乐。')}
            </p>

            <h3 className="cut-section-title mt-3">{t('要求')}</h3>
            <Field label={t('用途与剪辑要求')} htmlFor="roughCutBrief">
              <textarea
                id="roughCutBrief"
                name="brief"
                rows={3}
                maxLength={4000}
                required
                value={brief}
                placeholder={t('发手机竖屏。保留素材 1 的旁白，中途切到素材 2 的产品特写。音乐用素材 3，说话时压低。')}
                onChange={event => setBrief(event.target.value)}
              />
            </Field>

            <Field label={t('画幅或分辨率')} htmlFor="roughCutTarget">
              <input
                id="roughCutTarget"
                name="output_size"
                list="cutSizes"
                maxLength={32}
                value={target}
                placeholder={t('留空由 AI 判断，填 9:16 或 1080x1920 可锁定')}
                onChange={event => setTarget(event.target.value)}
              />
            </Field>
            <datalist id="cutSizes">
              <option value="9:16" />
              <option value="16:9" />
              <option value="4:5" />
              <option value="1:1" />
              <option value="1080x1920" />
              <option value="1920x1080" />
            </datalist>

            </div>

            <div className="grid content-start gap-2.5">
            <h3 className="cut-section-title mt-3">{t('规格与交付')}<small>{t('可选')}</small></h3>
            <details id="cutSpecs" className="fold border border-line-strong bg-inset">
              <summary className="fold-summary">
                <CaretRight className="fold-caret" aria-hidden="true" />
                <span className="fold-title">{t('帧率与编码')}</span>
                <span className="fold-meta">
                  {fps || t('跟随素材')} · {encoding === 'limit' ? `${t('上限 ')}${sizeCap} MiB` : { publish: t('CRF 18'), compact: t('CRF 24'), master: t('CRF 14') }[encoding]}
                </span>
              </summary>
              <div className="cut-options grid gap-3 px-2.5 pb-2.5 [grid-template-columns:repeat(auto-fit,minmax(min(100%,200px),1fr))]">
                <Field label={t('时间线帧率')} htmlFor="cutFps">
                  <select id="cutFps" name="fps" value={fps} onChange={event => setFps(event.target.value)}>
                    <option value="">{t('跟随首条视频，未知用 30')}</option>
                    <option value="native">{t('跟随首条视频，未知时停止')}</option>
                    <option value="24">24</option>
                    <option value="25">25</option>
                    <option value="30">30</option>
                    <option value="50">50</option>
                    <option value="60">60</option>
                    <option value="120">120</option>
                    <option value="24000/1001">23.976</option>
                    <option value="30000/1001">29.97</option>
                    <option value="60000/1001">59.94</option>
                  </select>
                </Field>
                <Field label="MP4 · H.264" htmlFor="cutEncoding">
                  <select id="cutEncoding" name="encoding" value={encoding} onChange={event => setEncoding(event.target.value)}>
                    <option value="publish">{t('发布 · CRF 18')}</option>
                    <option value="compact">{t('小文件 · CRF 24')}</option>
                    <option value="master">{t('高画质 · CRF 14')}</option>
                    <option value="limit">{t('限制文件大小')}</option>
                  </select>
                </Field>
                <Field label={t('文件上限（MiB）')} htmlFor="sizeCap" className={encoding === 'limit' ? '' : 'hidden'}>
                  <input
                    id="sizeCap"
                    type="number"
                    min={1}
                    max={2048}
                    value={sizeCap}
                    disabled={encoding !== 'limit'}
                    required={encoding === 'limit'}
                    onChange={event => setSizeCap(Number(event.target.value))}
                  />
                </Field>
              </div>
              <p className="mt-2 text-[11px] text-fg-3">
                {t('混用帧率时，所有镜头按同一时间线采样。选择文件上限后按码率编码，超出上限将停止交付。')}
              </p>
            </details>

            <details id="cutLocks" className="fold border border-line-strong bg-inset">
              <summary className="fold-summary">
                <CaretRight className="fold-caret" aria-hidden="true" />
                <span className="fold-title">{t('锁定交付条件')}</span>
                <span className="fold-meta">
                  {[exactDuration && `${t('片长 ')}${exactDuration}s`, endText && `${t('片尾「')}${endText}」`, mustSay && t('原话')].filter(Boolean).join(' · ') || t('未锁定')}
                </span>
              </summary>
              <p className="px-2.5 pb-2 text-[11px] text-fg-3">{t('AI 会从要求中提取条件。这里可预先锁定，留空的项目请在方案中核对。')}</p>
              <div className="cut-options grid gap-3 px-2.5 pb-2.5 [grid-template-columns:repeat(auto-fit,minmax(min(100%,200px),1fr))]">
                <Field label={t('精确片长（秒）')} htmlFor="exactDuration">
                  <input
                    id="exactDuration"
                    inputMode="decimal"
                    value={exactDuration}
                    placeholder={t('例如 30')}
                    onChange={event => setExactDuration(event.target.value)}
                  />
                </Field>
                <Field label={t('必须保留的原话')} htmlFor="mustSay">
                  <input
                    id="mustSay"
                    name="required_quote"
                    maxLength={240}
                    value={mustSay}
                    placeholder={t('建议启用听写定位')}
                    onChange={event => setMustSay(event.target.value)}
                  />
                </Field>
                <Field label={t('片尾文字')} htmlFor="endText">
                  <input id="endText" maxLength={40} value={endText} placeholder={t('例如产品名')} onChange={event => setEndText(event.target.value)} />
                </Field>
                <Field label={t('片尾最短停留（秒）')} htmlFor="endHold">
                  <input id="endHold" inputMode="decimal" value={endHold} placeholder={t('例如 2')} onChange={event => setEndHold(event.target.value)} />
                </Field>
              </div>
            </details>

            </div>
          </fieldset>

          <fieldset id="reviewInputs" hidden={!review} disabled={locked || !review} className="cut-fields grid min-w-0 gap-3">
            <p id="originalBrief" className="verbatim text-xs whitespace-pre-wrap break-words text-fg-2">
              {review ? project?.brief : ''}
            </p>
            <Field label={t('这次重点检查什么')} htmlFor="reviewFocus">
              <textarea
                id="reviewFocus"
                rows={2}
                value={reviewFocus}
                placeholder={t('例如，检查开头能否看懂，旁白是否完整，配乐会不会盖过人声。')}
                onChange={event => setReviewFocus(event.target.value)}
              />
            </Field>
            <Field label={t('审片方式')} htmlFor="reviewMode">
              <select
                id="reviewMode"
                value={reviewMode}
                data-lock
                onChange={event => {
                  const value = event.target.value;
                  setReviewMode(value);
                  setExecutionMode('confirm');
                  useRoughCut.setState({ external: value === 'external' });
                }}
              >
                <option value="external">{t('本机检查，可交给 Codex 复审')}</option>
                <option value="model">{t('本机检查并调用视觉模型')}</option>
              </select>
            </Field>
          </fieldset>

          <div id="cutModelRow" hidden={external || !vision.length} className="flex items-end gap-2">
            <Field label={t('视觉模型')} htmlFor="cutProvider" className="min-w-0 flex-1">
              <select id="cutProvider" value={selectedModel?.id ?? ''} disabled={locked}
                onChange={event => setProvider(event.target.value)}>
                {!selectedModel && <option value="">{t('请选择模型')}</option>}
                {vision.map(item => <option key={item.id} value={item.id}>{modelLabel(item, vision)}</option>)}
              </select>
            </Field>
            <Button variant="quiet" disabled={locked} onClick={manageModels}>{t('管理模型')}</Button>
          </div>

          <details id="cutAdvanced" className="fold border border-line-strong bg-inset">
            <summary className="fold-summary">
              <CaretRight className="fold-caret" aria-hidden="true" />
              <span className="fold-title">{t('更多设置')}</span>
              <span className="fold-meta">
                {external ? t('外部协作') : unattended ? t('直接剪') : t('提问确认（默认）')}
                {includeDialogue ? ` · ${t('听写')}` : ''}
              </span>
            </summary>
            <div className="grid gap-2.5 px-2.5 pb-2.5">
              <div className="cut-skill-row">
                <span className="text-[11px] font-medium text-fg-3">{t('剪辑技能')}</span>
                <SkillPicker id="roughCutSkills" />
              </div>

              <CheckLabel id="roughCutDialogueOption" hidden={!external && !provider} className="text-xs">
                <input
                  id="roughCutDialogue"
                  name="include_dialogue"
                  value="yes"
                  type="checkbox"
                  checked={includeDialogue}
                  disabled={locked || (!external && !provider)}
                  onChange={event => {
                    setIncludeDialogue(event.target.checked);
                    if (!event.target.checked) setCacheDialogue(false);
                  }}
                />
                {t('用本机 Whisper 听写并分享台词。外部任务和审片会将文字保存在本机任务中。')}
              </CheckLabel>

              <CheckLabel id="cacheOption" hidden={!includeDialogue} className="text-xs">
                <input
                  id="cacheDialogue"
                  name="cache_dialogue"
                  value="yes"
                  type="checkbox"
                  checked={cacheDialogue}
                  disabled={locked || !includeDialogue}
                  onChange={event => setCacheDialogue(event.target.checked)}
                />
                {t('在本机额外保存并复用完整听写。索引独立于任务，删除任务后仍保留。')}
              </CheckLabel>

              <div id="cutExecutionRow" hidden={external} className="cut-execution grid gap-2 rounded-lg bg-inset p-3">
                <Field label={t('执行方式')} htmlFor="cutExecutionMode">
                  <select
                    id="cutExecutionMode"
                    value={executionMode}
                    data-lock
                    disabled={locked}
                    onChange={event => setExecutionMode(event.target.value)}
                  >
                    <option value="confirm">{t('提问确认（默认）')}</option>
                    <option value="unattended">{t('不提问')}</option>
                  </select>
                </Field>
                <p id="cutExecutionHint" className="text-[11px] text-fg-3">
                  {executionHint}
                </p>
              </div>

              <p className="text-[11px] leading-relaxed text-fg-3">{t('镜头、样帧和音量索引将在本机跨任务复用。')}</p>
            </div>
          </details>
          <p id="cutDisclosure" className="text-[11px] leading-relaxed text-fg-3">{disclosure}</p>
        </form>
      )}

      {showReview && run && (
        <section id="roughCutReview" className="cut-review grid">
          <h3 id="roughCutReviewTitle" className="text-sm font-semibold">
            {reviewTitle}
          </h3>
          <p id="roughCutDetails" className="text-xs text-fg-2">
            {reviewDetails}
          </p>
          <details className="skill-picker">
            <summary className="cursor-pointer text-xs text-fg-2">{t('查看本次剪辑要求')}</summary>
            <p id="roughCutRequirements" className="verbatim mt-1 text-xs whitespace-pre-wrap break-words">
              {run.brief}
            </p>
          </details>
          <div id="appliedSkills" hidden={!run.skills?.length} className="grid gap-1">
            {(run.skills ?? []).map(skill => (
              <details key={skill.id} className="skill-picker">
                <summary className="cursor-pointer text-xs text-fg-2">
                  已提供技能 · {skill.draft.title} · R{skill.revision}
                </summary>
                <p className="verbatim mt-1 text-xs whitespace-pre-wrap break-words text-fg-2">{skill.draft.body}</p>
              </details>
            ))}
          </div>
          <Button id="copyCutTask" variant="default" size="sm" hidden={!waiting} className="justify-self-start" onClick={() => void copyTask()}>
            {t('复制给 Codex 的任务说明')}
          </Button>
          <code id="roughCutRunId" hidden={!waiting} className="text-[11px] break-words text-fg-3">
            {run.run_id}
          </code>

          <ReviewEvidence key={run.run_id} run={run} local={local} />
          {local && run.review && <LocalEdit run={run} original={run.review.original} disabled={locked} />}
          <CutSummary
            run={run}
            onInspect={next => useReviewStage.getState().inspect({ ...next, nonce: Date.now() })}
          />
          <DeliveryPanel run={run} confirm={canConfirm} confirmed={confirmed} onConfirmedChange={setConfirmed} />
          {local && pending && (
            <CheckLabel className="text-xs">
              <input type="checkbox" id="confirmLocalCut" checked={nativeClosed} disabled={locked}
                onChange={event => setNativeClosed(event.target.checked)} />
              {t('已核对修改预览，并保存、关闭 FilmCraft 中的原工程')}
            </CheckLabel>
          )}

          <CheckLabel id="learnAfterCutOption" hidden={local || !canConfirm || !model} className="text-xs">
            <input
              id="learnAfterCut"
              type="checkbox"
              data-lock
              checked={learnAfterCut}
              onChange={event => setLearnAfterCut(event.target.checked)}
            />
            <span id="learnAfterCutLabel">
              导出后总结剪法 · 助手额外调用一次 {model}，保存前由我审阅
            </span>
          </CheckLabel>
        </section>
      )}
      </div>
      <footer className="cut-footer flex flex-wrap items-center justify-end gap-2">
        {showForm && missingModel && !vision.length ? (
          <>
            <p role="status" className="min-w-0 flex-1 text-xs text-fg-2">{t('没有可看图的模型')}</p>
            <Button id="cutEditServices" variant="primary" disabled={locked} onClick={manageModels}>
              {editable ? t('添加服务') : t('管理模型')}
            </Button>
          </>
        ) : showForm ? (
          <>
            <p className="min-w-0 flex-1 text-[11.5px] text-fg-3">
              {missingModel ? t('请选择模型') : submitHint}
            </p>
            <Button id="generateRoughCut" type="submit" form="roughCutForm" variant="primary"
              disabled={locked || missingModel || !!submitHint} aria-describedby="cutDisclosure">
              {submitLabel}
            </Button>
          </>
          ) : showReview ? (
            <>
              <Button
                id="newRoughCut"
                variant="quiet"
                data-lock
                hidden={local}
                disabled={locked}
                onClick={() => {
                  setExecutionMode('confirm');
                  useRoughCut.getState().setRun(null);
                  useApp.getState().notice('roughCutStatus');
                }}
              >
                {run?.review ? t('重新审片') : t('新方案')}
              </Button>
              <Button
                id="refreshRoughCut"
                variant="default"
                data-lock
                hidden={!waiting}
                disabled={locked}
                onClick={() => {
                  const app = useApp.getState();
                  void app.work(() => useRoughCut.getState().refresh(run?.run_id), 'roughCutDialog');
                }}
              >
                {t('刷新方案')}
              </Button>
              <Button
                id="reviewUnattendedCut"
                variant="default"
                data-lock
                hidden={!unattendedStopped}
                disabled={locked}
                onClick={() => {
                  useRoughCut.getState().setRun(run);
                  useApp.getState().notice('roughCutStatus');
                }}
              >
                {t('改为提问确认')}
              </Button>
              <Button id="applyRoughCut" variant="primary" data-lock hidden={!canConfirm}
                disabled={locked || (local && !nativeClosed)} onClick={() => void apply()}>
                {local ? t('提交局部修改') : run?.review ? t('开始返修并另存') : t('开始剪辑并导出')}
              </Button>
            </>
          ) : null}
      </footer>
      {addingService && <ServiceDialog open editing={null} onOpenChange={setAddingService} />}
    </section>
  );
}
