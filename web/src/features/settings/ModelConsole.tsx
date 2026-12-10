import { useEffect, useMemo, useRef, useState, type FormEvent } from 'react';
import { ChevronRight } from '@/components/icons';
import { Button } from '@/components/ui/Button';
import { Field } from '@/components/ui/surfaces';
import { errorMessage, post } from '@/lib/api';
import { readyProviders, useApp, useLocked } from '@/store/app';
import { useSettings } from '@/store/settings';
import { modelLabel } from './servicesModel';
import { t } from '@/lib/i18n';

interface ModelReply {
  provider: string;
  model: string;
  text: string;
  usage: unknown;
  finish_reason?: string | null;
  request_id?: string | null;
}

const DEFAULT_PROMPT = '请用一句话介绍你自己。';

/** Tokens already acted on, so a remount does not replay an old intent. */
let consumedConsoleToken = 0;

export function ModelConsole() {
  const providers = useApp(state => state.providers);
  const locked = useLocked();
  const consoleToken = useSettings(state => state.consoleOpenToken);
  const [open, setOpen] = useState(false);
  const [providerId, setProviderId] = useState('');
  const [prompt, setPrompt] = useState(() => t(DEFAULT_PROMPT));
  const [output, setOutput] = useState<string | null>(null);
  const [focusPending, setFocusPending] = useState(false);
  const promptRef = useRef<HTMLTextAreaElement>(null);

  const ready = useMemo(() => readyProviders(providers), [providers]);
  // Keep the previous choice while it still exists, otherwise fall back to the first one.
  const selected = ready.some(item => item.id === providerId) ? providerId : (ready[0]?.id ?? '');

  // Another page asked to test a prompt here: fill, open, focus, then drop the draft.
  useEffect(() => {
    if (consoleToken === consumedConsoleToken) return;
    consumedConsoleToken = consoleToken;
    const draft = useSettings.getState().modelDraft;
    if (draft !== null) setPrompt(draft);
    setOpen(true);
    setFocusPending(true);
    useSettings.getState().clearModelDraft();
  }, [consoleToken]);

  useEffect(() => {
    if (!open || !focusPending) return;
    setFocusPending(false);
    promptRef.current?.focus();
  }, [open, focusPending]);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!selected) return;
    await useApp.getState().work(async () => {
      setOutput('正在等待模型回复…');
      try {
        const response = await post<ModelReply>('/api/model/generate', {
          provider: selected,
          messages: [{ role: 'user', content: [{ type: 'text', text: prompt }] }],
          max_output_tokens: 1024,
          budget: { max_provider_calls: 1, max_output_tokens: 1024 },
        });
        const { model, provider: used, usage, finish_reason, request_id } = response;
        setOutput(
          `${response.text || t('（无文本响应）')}\n\n${JSON.stringify(
            { provider: used, model, usage, finish_reason, request_id },
            null,
            2,
          )}`,
        );
      } catch (error) {
        setOutput(`${t('调用失败：')}${errorMessage(error)}`);
      }
    });
  }

  return (
    <details
      id="modelConsole"
      open={open}
      onToggle={event => setOpen(event.currentTarget.open)}
      className="group border-t border-line"
    >
      <summary className="flex cursor-pointer list-none items-center gap-2 px-3 py-2 text-[13px] text-fg select-none [&::-webkit-details-marker]:hidden">
        <span>{t('测试模型连接')}</span>
        <ChevronRight
          className="size-4 text-fg-3 transition-transform group-open:rotate-90"
          aria-hidden="true"
        />
      </summary>
      <div className="grid gap-3 border-t border-line bg-inset px-3 py-3">
        <p className="text-[11px] leading-relaxed text-fg-3">
          {t('密钥在本机配置中引用。单次测试可能产生费用，不会修改剪辑工程。')}
        </p>
        <form id="modelForm" className="grid gap-3" onSubmit={submit}>
          <Field label={t('测试模型')} htmlFor="modelProvider">
            <select
              id="modelProvider"
              value={selected}
              onChange={event => setProviderId(event.target.value)}
            >
              {ready.length ? (
                ready.map(item => (
                  <option
                    key={item.id}
                    value={item.id}
                    title={`${item.serviceName ?? item.id} · ${item.default_model}`}
                  >
                    {modelLabel(item, ready)}
                  </option>
                ))
              ) : (
                <option value="">{t('请先添加模型')}</option>
              )}
            </select>
          </Field>
          <Field label={t('提示词')} htmlFor="modelPrompt">
            <textarea
              id="modelPrompt"
              ref={promptRef}
              rows={2}
              required
              value={prompt}
              onChange={event => setPrompt(event.target.value)}
            />
          </Field>
          <div className="flex justify-end">
            <Button id="generateModel" type="submit" variant="primary" disabled={locked || !selected}>
              {t('调用一次模型')}
            </Button>
          </div>
        </form>
        <pre
          id="modelResponse"
          aria-live="polite"
          hidden={output === null}
          className="max-h-[320px] overflow-auto rounded-md border border-line bg-panel p-2.5 font-mono text-xs whitespace-pre-wrap break-words text-fg-2"
        >
          {output ?? ''}
        </pre>
      </div>
    </details>
  );
}
