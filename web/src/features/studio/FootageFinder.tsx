import { useEffect } from 'react';
import { Copy, Search } from '@/components/icons';
import { Button } from '@/components/ui/Button';
import { Notice } from '@/components/ui/feedback';
import { Field } from '@/components/ui/surfaces';
import { modelLabel } from '@/features/settings/servicesModel';
import { goTo } from '@/lib/router';
import { useApp, useLocked } from '@/store/app';
import { useAssistant } from '@/store/assistant';
import { useBin } from '@/store/bin';
import { useRoughCut } from '@/store/roughcut';
import { useSettings } from '@/store/settings';
import { toast } from '@/store/ui';
import { t } from '@/lib/i18n';

function ShotCard({ line }: { line: string }) {
  const setQuery = useBin(state => state.setQuery);
  const setKind = useBin(state => state.setKind);
  const setFinderOpen = useAssistant(state => state.setFinderOpen);
  const parts = line.split(/[|｜]/).map(part => part.trim()).filter(Boolean);
  if (parts.length !== 3) {
    return <article className="shot-card rounded-lg border border-line bg-elevated p-3 text-[13px]">{line}</article>;
  }
  const [quote, scene, keywords] = parts;
  return (
    <article className="shot-card grid gap-2 rounded-lg border border-line bg-elevated p-3">
      <p className="text-xs text-fg-3">{quote}</p>
      <p className="text-[13px]">{scene}</p>
      <input aria-label={t('搜索词')} defaultValue={keywords} className="text-xs" />
      <div className="flex items-center gap-2">
        <Button
          variant="quiet"
          size="sm"
          icon={<Copy className="size-3.5" aria-hidden="true" />}
          onClick={async event => {
            const field = event.currentTarget.parentElement?.previousElementSibling as HTMLInputElement | null;
            try {
              await navigator.clipboard.writeText(field?.value ?? keywords);
              toast('已复制');
            } catch {
              field?.select();
              toast('请复制选中的搜索词');
            }
          }}
        >
          {t('复制搜索词')}
        </Button>
        <Button
          variant="default"
          size="sm"
          icon={<Search className="size-3.5" aria-hidden="true" />}
          onClick={() => {
            setKind('');
            setQuery(keywords);
            setFinderOpen(false);
          }}
        >
          {t('查素材库')}
        </Button>
      </div>
    </article>
  );
}

export function FootageFinder() {
  const providers = useApp(state => state.providers);
  const locked = useLocked();
  const script = useAssistant(state => state.script);
  const footage = useAssistant(state => state.footage);
  const providerId = useAssistant(state => state.providerId);
  const history = useAssistant(state => state.history);
  const service = providers.find(item => item.id === providerId && item.default_model) ??
    providers.find(item => item.configured && item.adapter_available && item.default_model);

  useEffect(() => {
    if (!history) void useAssistant.getState().loadHistory();
  }, [history]);

  useEffect(() => {
    if (service && service.id !== providerId) useAssistant.getState().setProvider(service.id);
  }, [service, providerId]);
  const model = service?.default_model;

  return (
    <section id="footageFinder" aria-label={t('按口播找素材')} className="flex min-h-0 flex-1 flex-col gap-2 overflow-auto p-3">
      <Field label={t('口播稿')} htmlFor="footageScript">
        <textarea
          id="footageScript"
          rows={4}
          maxLength={8000}
          readOnly={locked}
          value={script}
          placeholder={t('粘贴口播稿，AI 会按顺序建议画面和搜索词。')}
          onChange={event => useAssistant.getState().setScript(event.target.value)}
        />
      </Field>
      <div className="flex items-center gap-2">
        <select
          id="finderModel"
          aria-label={t('配画面模型')}
          className="max-w-[65%]"
          value={service?.id ?? ''}
          disabled={locked || !providers.length}
          onChange={event => useAssistant.getState().setProvider(event.target.value)}
        >
          {providers.length ? (
            providers.map(item => (
              <option key={item.id} value={item.id}>
                {modelLabel(item, providers)}
              </option>
            ))
          ) : (
            <option value="">{t('请添加模型')}</option>
          )}
        </select>
        <Button
          id="planFootage"
          variant="primary"
          size="sm"
          disabled={locked || (!!model && (!script.trim() || !history))}
          onClick={() => {
            if (!model) {
              goTo('settings');
              useSettings.getState().openServiceDialog();
              return;
            }
            void useAssistant.getState().ask('footage');
          }}
        >
          {model ? t('AI 配画面') : t('添加服务')}
        </Button>
      </div>
      <p className="text-[11px] leading-relaxed text-fg-3">
        {t('生成建议会把文稿和工程概要发给所选模型。搜索词只匹配本工程的文件名。')}
      </p>
      <Notice slot="footageStatus" />

      <div id="footagePlan" className="grid gap-2">
        {footage && (
          <>
            <h3 className="mt-2 text-sm font-semibold">{t('画面建议')}</h3>
            <details className="skill-picker">
              <summary className="cursor-pointer text-xs text-fg-3">{t('查看这份建议对应的口播稿')}</summary>
              <p className="verbatim mt-1 text-xs whitespace-pre-wrap break-words text-fg-2">{footage.text}</p>
            </details>
            {footage.reply
              .split('\n')
              .filter(line => line.trim())
              .map((line, index) => (
                <ShotCard key={index} line={line} />
              ))}
            <Button
              variant="default"
              size="sm"
              onClick={() =>
                useRoughCut.getState().openWith({
                  brief: `${t('按口播顺序选择画面\n')}${footage.reply}`,
                  provider: providerId,
                })
              }
            >
              {t('把画面建议带入粗剪')}
            </Button>
          </>
        )}
      </div>
    </section>
  );
}
