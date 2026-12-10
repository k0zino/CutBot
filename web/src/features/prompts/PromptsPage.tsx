import { useEffect, useMemo, useRef, useState, type FormEvent } from 'react';
import { Plus, RefreshCw, Search, Trash2 } from '@/components/icons';
import { Button, IconButton } from '@/components/ui/Button';
import { Notice } from '@/components/ui/feedback';
import { PageHeader } from '@/components/PageHeader';
import { Field, Panel, PanelHeader, SearchField } from '@/components/ui/surfaces';
import { api, errorMessage, jsonRequest, post } from '@/lib/api';
import { cn } from '@/lib/cn';
import { goTo } from '@/lib/router';
import type { PromptEntry, PromptPurpose } from '@/lib/types';
import { useApp, useLocked } from '@/store/app';
import { useAssistant } from '@/store/assistant';
import { useSettings } from '@/store/settings';
import { confirmAction, toast } from '@/store/ui';
import { t } from '@/lib/i18n';

const PURPOSES: Record<PromptPurpose, string> = {
  skill: '剪辑技能',
  general: '通用',
  planning: '剪辑方案',
  subtitles: '字幕校对',
};

const PURPOSE_OPTIONS = Object.entries(PURPOSES) as [PromptPurpose, string][];

export function PromptsPage() {
  const data = useApp(state => state.data);
  const locked = useLocked();
  const [items, setItems] = useState<PromptEntry[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [selected, setSelected] = useState<PromptEntry | null>(null);
  const [dirty, setDirty] = useState(false);
  const [query, setQuery] = useState('');
  const [title, setTitle] = useState('');
  const [purpose, setPurpose] = useState<PromptPurpose>('skill');
  const [body, setBody] = useState('');
  const [focusToken, setFocusToken] = useState(0);

  const loadingRef = useRef(false);
  const selectedRef = useRef<PromptEntry | null>(null);
  const titleRef = useRef<HTMLInputElement>(null);

  /** Point the editor at one saved entry (or at a blank draft) and drop the dirty flag. */
  function show(entry: PromptEntry | null) {
    selectedRef.current = entry;
    setSelected(entry);
    setDirty(false);
    setTitle(entry?.draft.title ?? '');
    setPurpose(entry?.draft.purpose ?? 'skill');
    setBody(entry?.draft.body ?? '');
  }

  const visible = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return (items ?? [])
      .filter(entry => `${entry.draft.title} ${t(PURPOSES[entry.draft.purpose])}`.toLowerCase().includes(needle))
      .sort((a, b) => b.updated_at.localeCompare(a.updated_at));
  }, [items, query]);

  async function load() {
    if (loadingRef.current) return;
    loadingRef.current = true;
    setLoading(true);
    useApp.getState().notice('promptStatus');
    try {
      const list = await api<PromptEntry[]>('/api/prompts', { cache: 'no-store' });
      setItems(list);
      show(list.find(entry => entry.id === selectedRef.current?.id) ?? null);
    } catch (error) {
      useApp.getState().notice('promptStatus', errorMessage(error), true);
    } finally {
      loadingRef.current = false;
      setLoading(false);
    }
  }

  // The bank is read on first visit, exactly like the legacy page switch did.
  useEffect(() => {
    void load();
  }, []);

  useEffect(() => {
    if (focusToken) titleRef.current?.focus();
  }, [focusToken]);

  const discard = () =>
    !dirty || confirmAction(t('放弃未保存修改？'), t('已保存的提示词不受影响。'), t('放弃草稿'));

  async function select(entry: PromptEntry | null) {
    if (useApp.getState().busy || (entry && entry.id === selected?.id) || !(await discard())) return;
    useApp.getState().notice('promptStatus');
    show(entry);
    setFocusToken(token => token + 1);
  }

  async function reloadClick() {
    if (await discard()) await load();
  }

  async function save(event: FormEvent) {
    event.preventDefault();
    if (!items || !dirty) return;
    const entry = selected;
    const draft = { title, purpose, body };
    await useApp.getState().work(async () => {
      try {
        const saved = entry
          ? await jsonRequest<PromptEntry>(`/api/prompts/${entry.id}`, 'PUT', {
              expected_revision: entry.revision,
              draft,
            })
          : await post<PromptEntry>('/api/prompts', draft);
        setItems(current => [...(current ?? []).filter(item => item.id !== saved.id), saved]);
        show(saved);
        void useAssistant.getState().loadSkills();
        useApp.getState().notice('promptStatus');
        toast('已保存在本机');
      } catch (error) {
        useApp.getState().notice('promptStatus', errorMessage(error), true);
      }
    });
  }

  async function remove() {
    const entry = selected;
    if (!entry) return;
    const message = `${t('删除「')}${entry.draft.title}${t('」并放弃当前表单内容？')}`;
    if (!(await confirmAction(t('删除条目'), message, t('删除'), true))) return;
    await useApp.getState().work(async () => {
      try {
        await jsonRequest<unknown>(`/api/prompts/${entry.id}`, 'DELETE', {
          expected_revision: entry.revision,
        });
        setItems(current => (current ?? []).filter(item => item.id !== entry.id));
        show(null);
        void useAssistant.getState().loadSkills();
        useApp.getState().notice('promptStatus');
      } catch (error) {
        useApp.getState().notice('promptStatus', errorMessage(error), true);
      }
    });
  }

  /** Only fills the settings test form: no model call is made here. */
  function useInConsole() {
    useSettings.getState().fillModelPrompt(body);
    goTo('settings');
    toast('已填入测试表单，未调用模型');
  }

  const promptLocked = locked || !data || loading || !items;
  const editorTitle = selected
    ? `${t('编辑')}${selected.draft.purpose === 'skill' ? t('技能') : t('提示词')}`
    : t('新建技能或提示词');
  const version = dirty ? t('有未保存修改') : selected ? `R${selected.revision}${t(' · 本机')}` : t('未保存');

  return (
    <section
      id="promptsPage"
      aria-label={t('提示词库')}
      className="page-shell"
    >
      <PageHeader
        title={t('剪辑技能与提示词')}
        description={t('可在右侧手写，也可以请剪辑助手总结技能。')}
        actions={
          <Button
            id="newPrompt"
            variant="primary"
            size="lg"
            icon={<Plus className="size-4" aria-hidden="true" />}
            disabled={promptLocked}
            onClick={() => void select(null)}
          >
            {t('新建技能或提示词')}
          </Button>
        }
      />

      <Notice slot="promptStatus" />

      <div className="prompt-workspace grid min-w-0 items-stretch gap-4 md:grid-cols-[minmax(260px,.34fr)_minmax(0,1fr)]">
        <Panel className="surface min-w-0 overflow-hidden">
          <PanelHeader
            title={
              <>
                {t('已保存')}{' '}
                <span id="promptCount" className="font-normal text-fg-3 tabular-nums">
                  · {items?.length ?? 0}
                </span>
              </>
            }
            actions={
              <IconButton
                id="reloadPrompts"
                label={t('重新读取提示词')}
                disabled={locked || loading}
                onClick={() => void reloadClick()}
              >
                <RefreshCw className="size-4" aria-hidden="true" />
              </IconButton>
            }
          />
          <div className="border-b border-line p-2" hidden={!items?.length}>
            <SearchField
              id="promptSearch"
              value={query}
              onChange={setQuery}
              placeholder={t('搜索名称或用途')}
              label={t('搜索名称或用途')}
              icon={<Search className="size-3.5" aria-hidden="true" />}
            />
          </div>
          <div id="promptList" className="flex min-h-0 flex-1 flex-col divide-y divide-line overflow-auto">
            {visible.map(entry => (
              <button
                key={entry.id}
                type="button"
                aria-current={entry.id === selected?.id ? 'true' : undefined}
                disabled={promptLocked}
                onClick={() => void select(entry)}
                className={cn(
                  'flex w-full flex-col items-start gap-1 px-3.5 py-3 text-left hover:bg-hover',
                  entry.id === selected?.id && 'bg-accent-soft',
                )}
              >
                <strong className="w-full truncate text-[13px] font-medium text-fg">{entry.draft.title}</strong>
                <span className="text-[11px] text-fg-3 tabular-nums">
                  {`${t(PURPOSES[entry.draft.purpose])} · R${entry.revision}`}
                </span>
              </button>
            ))}
            {!visible.length && (
              <p className="px-3 py-8 text-center text-xs text-fg-3">
                {loading
                  ? t('正在读取…')
                  : items?.length
                    ? t('没有匹配的条目。')
                    : t('还没有保存的模板')}
              </p>
            )}
          </div>
        </Panel>

        <Panel className="surface min-w-0 overflow-hidden">
          <PanelHeader
            title={<span id="promptEditorTitle">{editorTitle}</span>}
            actions={
              <span id="promptVersion" className="font-mono text-xs text-fg-3 tabular-nums">
                {version}
              </span>
            }
          />
          <form
            id="promptForm"
            className="flex min-h-0 flex-1 flex-col gap-4 p-5"
            onSubmit={save}
            onInput={() => setDirty(true)}
          >
            <div className="grid gap-3 sm:grid-cols-[minmax(0,1fr)_170px]">
              <Field label={t('标题')} htmlFor="promptTitle">
                <input
                  id="promptTitle"
                  ref={titleRef}
                  value={title}
                  maxLength={64}
                  placeholder={t('例如：发布前字幕校对')}
                  required
                  disabled={promptLocked}
                  onChange={event => {
                    setTitle(event.target.value);
                    setDirty(true);
                  }}
                />
              </Field>
              <Field label={t('用途')} htmlFor="promptPurpose">
                <select
                  id="promptPurpose"
                  value={purpose}
                  disabled={promptLocked}
                  onChange={event => {
                    setPurpose(event.target.value as PromptPurpose);
                    setDirty(true);
                  }}
                >
                  {PURPOSE_OPTIONS.map(([value, label]) => (
                    <option key={value} value={value}>
                      {t(label)}
                    </option>
                  ))}
                </select>
              </Field>
            </div>
            <Field label={t('正文')} htmlFor="promptBody" className="prompt-body-field">
              <textarea
                id="promptBody"
                rows={10}
                value={body}
                maxLength={12288}
                placeholder={t('写下要复用的指令或术语；不要填入任何 API 密钥。')}
                required
                disabled={promptLocked}
                onChange={event => {
                  setBody(event.target.value);
                  setDirty(true);
                }}
              />
            </Field>
            <div className="mt-auto flex flex-wrap items-center gap-2 border-t border-line pt-4">
              <Button
                id="deletePrompt"
                variant="quiet"
                hidden={!selected}
                icon={<Trash2 className="size-4" aria-hidden="true" />}
                disabled={promptLocked}
                onClick={() => void remove()}
              >
                {t('删除')}
              </Button>
              <div className="ml-auto flex flex-none items-center gap-2">
                <Button
                  id="usePrompt"
                  variant="default"
                  title={t('只填到测试表单，不发请求')}
                  disabled={promptLocked || !body.trim()}
                  onClick={useInConsole}
                >
                  {t('填入模型测试')}
                </Button>
                <Button id="savePrompt" type="submit" variant="primary" disabled={promptLocked || !dirty}>
                  {t('保存')}
                </Button>
              </div>
            </div>
          </form>
        </Panel>
      </div>
    </section>
  );
}
