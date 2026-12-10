import { useEffect, useRef, useState, type FormEvent } from 'react';
import { Download, ExternalLink, Image, RefreshCw } from '@/components/icons';
import { api, errorCode, errorMessage, post, projectUrl } from '@/lib/api';
import { TICKS_PER_SECOND, timecode } from '@/lib/format';
import type { Cover, CoverTarget, HealthItem } from '@/lib/types';
import { useApp, useLocked } from '@/store/app';
import { useCovers } from '@/store/covers';
import { Button } from '@/components/ui/Button';
import { Notice } from '@/components/ui/feedback';
import { Modal } from '@/components/ui/Modal';
import { Field } from '@/components/ui/surfaces';
import { t } from '@/lib/i18n';

/** The two editors the harness can drive; the extension names the native document. */
const EDITORS = {
  photocraft: { name: 'PhotoCraft', extension: '.pcraft' },
  gimp: { name: 'GIMP', extension: '.xcf' },
} as const;

type EditorId = keyof typeof EDITORS;
type SourceId = 'frame' | 'generated';

const EDITOR_IDS = Object.keys(EDITORS) as EditorId[];

const TITLE_MESSAGE = '请输入 1–18 个字符的单行标题。';
const PROMPT_MESSAGE = '请输入图片描述。';
const CONFLICT_MESSAGE = '工程已更新。关闭面板，重新读取工程后再制作封面。';

const LINK =
  'btn inline-flex h-[var(--control-lg)] flex-none items-center gap-1.5 rounded-md px-3 text-[13px] font-medium whitespace-nowrap text-fg-2 hover:bg-hover hover:text-fg';

/** Covers are receipts on disk; an unknown editor must not take the panel down. */
function editorInfo(id: string): { name: string; extension: string } {
  return (EDITORS as Record<string, { name: string; extension: string }>)[id] ?? { name: id, extension: '' };
}

const coverTimecode = (ticks: number | undefined): string => timecode((ticks ?? 0) / TICKS_PER_SECOND);

/** The project name is a starting point, never a title the operator has to trim first. */
const initialTitle = (name: string): string =>
  Array.from(name.replace(/\s+/g, ' ').trim())
    .slice(0, 18)
    .join('');

/** 1–18 characters on one line; the harness also rejects control and separator characters. */
function validTitle(text: string): boolean {
  const length = Array.from(text).length;
  return length >= 1 && length <= 18 && !/[\u0000-\u001f\u2028\u2029]/.test(text);
}

/** One status line for the whole panel, written through the shared notice store. */
const say = (text = '', error = false): void => useApp.getState().notice('coverStatus', text, error);

/**
 * Cover panel: build a new cover from the current export frame or an AI background,
 * then review, reopen and re-export the saved ones. Mounted once at app level and
 * shown while `useCovers` holds a target.
 */
export function CoverDialog() {
  const target = useCovers(state => state.target);
  const locked = useLocked();

  return (
    <Modal
      id="coverDialog"
      open={!!target}
      onOpenChange={next => {
        if (!next) useCovers.getState().close();
      }}
      locked={locked}
      size="lg"
      icon={<Image className="size-4" />}
      title={<span id="coverHeading">{t('视频封面')}</span>}
      description="1280 × 720"
    >
      {target && <CoverPanel target={target} />}
    </Modal>
  );
}

function CoverPanel({ target }: { target: CoverTarget }) {
  const health = useApp(state => state.data?.health);
  const imageProviders = useApp(state => state.imageProviders);
  const locked = useLocked();

  const [covers, setCovers] = useState<Cover[]>([]);
  const [selectedId, setSelectedId] = useState('');
  const [editorChoice, setEditorChoice] = useState('');
  const [sourceChoice, setSourceChoice] = useState<SourceId>(target.ticks !== null ? 'frame' : 'generated');
  const [providerChoice, setProviderChoice] = useState('');
  const [title, setTitle] = useState(() => initialTitle(target.projectName));
  const [prompt, setPrompt] = useState('');

  const titleRef = useRef<HTMLInputElement>(null);
  const promptRef = useRef<HTMLTextAreaElement>(null);

  const base = projectUrl({ id: target.projectId }, 'covers');
  const endpoint = (cover: Cover, suffix: string): string => `${base}/${cover.id}/${suffix}`;

  const canUseFrame = target.ticks !== null;
  const canGenerate = imageProviders.length > 0;
  const availableEditor = EDITOR_IDS.find(id => health?.[id]?.available);
  const canCreate = !!availableEditor && (canUseFrame || canGenerate);

  // A control may only hold a value the harness can serve: fall back when health or
  // the provider list arrives after the panel opened, or when an option is disabled.
  const editor = editorChoice && health?.[editorChoice]?.available ? editorChoice : (availableEditor ?? '');
  const source: SourceId =
    sourceChoice === 'frame' ? (canUseFrame ? 'frame' : 'generated') : canGenerate ? 'generated' : 'frame';
  const model = imageProviders.find(item => item.id === providerChoice) ?? imageProviders[0] ?? null;
  const generate = source === 'generated';

  const cover = covers.find(item => item.id === selectedId) ?? null;
  const info = cover ? editorInfo(cover.editor) : null;
  const coverHealth: HealthItem | undefined = cover ? health?.[cover.editor] : undefined;
  const png = cover ? endpoint(cover, `file/image?revision=${cover.revision}`) : undefined;
  const older = cover && cover.source_export_revision !== target.exportRevision ? t(' · 取自较早成片') : '';
  const facts = cover
    ? `${
        cover.generation
          ? `${t('AI 底图 · ')}${cover.generation.provider} / ${cover.generation.model}`
          : `${t('成片 R')}${cover.source_export_revision} · ${coverTimecode(cover.ticks)}${older}`
      } · PNG R${cover.revision}`
    : '';
  const sourceHint = generate
    ? t('图片描述会发送到所选生图服务，生成一次，可能计费。标题在本机排版。')
    : target.ticks === null
      ? ''
      : `${t('从成片 R')}${target.exportRevision}${t(' 的 ')}${timecode(target.ticks / TICKS_PER_SECOND)}${t(' 取帧。')}`;

  useEffect(() => {
    let cancelled = false;
    say(t('正在读取封面…'));
    void useApp.getState().work(async () => {
      try {
        const list = await api<Cover[]>(base, { cache: 'no-store' });
        if (cancelled) return;
        setCovers(list);
        setSelectedId(list[0]?.id ?? '');
        say();
      } catch (error) {
        if (!cancelled) say(errorMessage(error), true);
      }
    }, 'coverDialog');
    return () => {
      cancelled = true;
    };
  }, [base]);

  function handleCreate(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    // Nothing to send when the chosen combination cannot be served; the options that
    // lead here are disabled, so this only guards a panel opened before health arrived.
    if (!health?.[editor]?.available) return;
    if (generate ? !model : target.ticks === null) return;

    const text = title.trim();
    if (!validTitle(text)) {
      titleRef.current?.setCustomValidity(t(TITLE_MESSAGE));
      titleRef.current?.reportValidity();
      return;
    }
    const description = prompt.trim();
    if (generate && !description) {
      promptRef.current?.setCustomValidity(t(PROMPT_MESSAGE));
      promptRef.current?.reportValidity();
      return;
    }

    const body = { expected_revision: target.revision, title: text, editor };
    const request =
      generate && model
        ? { ...body, provider: model.id, model: model.image_generation_model ?? '', prompt: description }
        : !generate && target.ticks !== null
          ? { ...body, ticks: target.ticks }
          : null;
    if (!request) return;

    void useApp.getState().work(async () => {
      say(generate ? t('正在生成底图，随后建立图层并检查 PNG…') : t('正在取帧、建立图层并检查 PNG…'));
      try {
        const created = await post<Cover>(generate ? `${base}/generate` : base, request);
        setCovers(previous => [created, ...previous]);
        setSelectedId(created.id);
        say(`${t('已建立 ')}${editorInfo(created.editor).name}${t(' 封面，PNG R')}${created.revision}${t(' 已验收。')}`);
      } catch (error) {
        say(errorCode(error) === 'revision_conflict' ? t(CONFLICT_MESSAGE) : errorMessage(error), true);
      }
    }, 'coverDialog');
  }

  function handleOpen() {
    if (!cover) return;
    const name = editorInfo(cover.editor).name;
    void useApp.getState().work(async () => {
      try {
        // The route takes `Json<()>`: the body must be the literal JSON null.
        await post(endpoint(cover, 'open'), null);
        say(`${t('已请求 ')}${name}${t(' 打开封面。')}`);
      } catch (error) {
        say(errorMessage(error), true);
      }
    }, 'coverDialog');
  }

  function handleExport() {
    if (!cover) return;
    const extension = editorInfo(cover.editor).extension;
    void useApp.getState().work(async () => {
      say(`${t('正在读取已保存的 ')}${extension}${t(' 并检查新 PNG…')}`);
      try {
        const updated = await post<Cover>(endpoint(cover, 'export'), { expected_revision: cover.revision });
        setCovers(previous => previous.map(item => (item.id === updated.id ? updated : item)));
        setSelectedId(updated.id);
        say(`PNG R${updated.revision}${t(' 已验收。')}`);
      } catch (error) {
        say(errorMessage(error), true);
      }
    }, 'coverDialog');
  }

  return (
    <div className="flex flex-col gap-3">
      <p id="coverUnavailable" hidden={canCreate} className="text-xs leading-relaxed text-fg-2">
        {availableEditor
          ? t('切回导出 MP4，暂停在要取的画面后再打开封面。')
          : t('安装 PhotoCraft CLI 或带 Python-Fu 的 GIMP 3 后，重新打开 CutBot。')}
      </p>

      <form id="coverCreate" hidden={!canCreate} onSubmit={handleCreate} className="flex flex-col gap-3">
        <div className="grid grid-cols-3 items-end gap-2">
          <Field label={t('编辑器')} htmlFor="coverEditor">
            <select
              id="coverEditor"
              value={editor}
              disabled={locked}
              onChange={event => setEditorChoice(event.target.value)}
            >
              {EDITOR_IDS.map(id => {
                const available = !!health?.[id]?.available;
                return (
                  <option key={id} value={id} disabled={!available}>
                    {available ? EDITORS[id].name : `${EDITORS[id].name}${t('（未就绪）')}`}
                  </option>
                );
              })}
            </select>
          </Field>
          <Field label={t('底图来源')} htmlFor="coverSource">
            <select
              id="coverSource"
              aria-describedby="coverSourceHint"
              value={source}
              disabled={locked}
              onChange={event => {
                setSourceChoice(event.target.value as SourceId);
                say();
              }}
            >
              <option value="frame" disabled={!canUseFrame}>
                {canUseFrame ? t('成片当前帧') : t('成片当前帧（无可用画面）')}
              </option>
              <option value="generated" disabled={!canGenerate}>
                {canGenerate ? t('AI 生成底图') : t('AI 生成底图（未配置生图模型）')}
              </option>
            </select>
          </Field>
          <Field label={t('封面标题')} htmlFor="coverTitleText">
            <input
              id="coverTitleText"
              ref={titleRef}
              value={title}
              maxLength={36}
              placeholder={t('1–18 个字符')}
              required
              disabled={locked}
              onChange={event => {
                setTitle(event.target.value);
                event.currentTarget.setCustomValidity('');
              }}
            />
          </Field>
        </div>

        <p id="coverSourceHint" className="text-[11px] leading-relaxed text-fg-3">
          {sourceHint}
        </p>

        <div id="coverGeneration" hidden={!generate} className="flex flex-col gap-2">
          <Field label={t('生图模型')} htmlFor="coverImageModel">
            <select
              id="coverImageModel"
              value={model?.id ?? ''}
              disabled={locked}
              onChange={event => setProviderChoice(event.target.value)}
            >
              {imageProviders.map(item => (
                <option key={item.id} value={item.id}>
                  {`${item.id} · ${item.image_generation_model}`}
                </option>
              ))}
            </select>
          </Field>
          <Field label={t('图片描述')} htmlFor="coverPrompt">
            <textarea
              id="coverPrompt"
              ref={promptRef}
              value={prompt}
              rows={3}
              maxLength={1000}
              placeholder={t('描述主体、背景和色调')}
              required={generate}
              disabled={locked}
              onChange={event => {
                setPrompt(event.target.value);
                event.currentTarget.setCustomValidity('');
              }}
            />
          </Field>
        </div>

        <div>
          <Button id="createCover" type="submit" variant="primary" disabled={locked}>
            {generate ? t('生成底图并建立封面') : t('建立图层封面')}
          </Button>
        </div>
      </form>

      <Notice slot="coverStatus" />

      <section
        id="savedCovers"
        hidden={!cover}
        aria-label={t('已保存的封面')}
        className="flex flex-col gap-3 border-t border-line pt-3"
      >
        <Field label={t('封面草稿')} htmlFor="coverSelect">
          <select
            id="coverSelect"
            value={selectedId}
            disabled={locked}
            onChange={event => {
              setSelectedId(event.target.value);
              say();
            }}
          >
            {covers.map(item => (
              <option key={item.id} value={item.id}>
                {`${item.initial_title} · ${editorInfo(item.editor).name} · ${
                  item.generation ? t('AI 底图') : coverTimecode(item.ticks)
                }`}
              </option>
            ))}
          </select>
        </Field>

        <figure className="m-0">
          <div className="flex items-center justify-center overflow-hidden rounded-md border border-line bg-inset">
            <img
              id="coverPreview"
              src={png}
              alt={t('最近验收的封面 PNG')}
              className="aspect-video max-h-[38dvh] w-full object-contain"
            />
          </div>
          <figcaption id="coverFacts" className="mt-1.5 font-mono text-[11px] leading-relaxed text-fg-3">
            {facts}
          </figcaption>
        </figure>

        <div className="flex flex-wrap items-center gap-2">
          <Button
            id="openCoverProject"
            variant="default"
            icon={<ExternalLink className="size-3.5" />}
            hidden={!coverHealth?.desktop_available}
            disabled={locked}
            onClick={handleOpen}
          >
            {info ? `${t('在 ')}${info.name}${t(' 编辑')}` : t('打开编辑器')}
          </Button>
          <Button
            id="exportCover"
            variant="default"
            icon={<RefreshCw className="size-3.5" />}
            hidden={!coverHealth?.available}
            disabled={locked}
            onClick={handleExport}
          >
            {t('更新 PNG')}
          </Button>
          <a
            id="downloadCoverProject"
            className={LINK}
            href={cover ? endpoint(cover, 'file/project') : undefined}
            download={info ? `cover${info.extension}` : undefined}
          >
            {info ? `${t('下载 ')}${info.extension}` : t('下载文档')}
          </a>
          <a
            id="downloadCoverBackground"
            className={LINK}
            hidden={!cover?.generation}
            href={cover?.generation ? endpoint(cover, 'file/background') : undefined}
            download="background.png"
          >
            {t('下载底图')}
          </a>
          <a id="downloadCover" className={LINK} href={png} download="cover.png">
            <Download className="size-3.5" />
            {t('下载 PNG')}
          </a>
        </div>

        <p id="coverEditHint" className="text-[11px] leading-relaxed text-fg-3">
          {info ? `${t('在 ')}${info.name}${t(' 修改图层。保存并关闭文档后，点「更新 PNG」。')}` : ''}
        </p>
      </section>
    </div>
  );
}
