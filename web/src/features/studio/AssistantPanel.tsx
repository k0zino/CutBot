import { useEffect, useRef } from 'react';
import { X } from '@/components/icons';
import { Button, IconButton } from '@/components/ui/Button';
import { Notice } from '@/components/ui/feedback';
import { Panel, PanelHeader } from '@/components/ui/surfaces';
import { modelLabel } from '@/features/settings/servicesModel';
import { goTo } from '@/lib/router';
import type { AssistantTurn } from '@/lib/types';
import { useApp, useLocked } from '@/store/app';
import { ACTION_NAMES, useAssistant } from '@/store/assistant';
import { useRoughCut } from '@/store/roughcut';
import { useSettings } from '@/store/settings';
import { confirmAction, toast } from '@/store/ui';
import { SkillPicker } from './SkillPicker';
import { RoughCutPanel } from '@/features/roughcut/RoughCutPanel';
import { t } from '@/lib/i18n';

function ReplyText({ text }: { text: string }) {
  // The harness returns plain text; only **bold** spans carry structure.
  return (
    <p className="verbatim text-[13px] leading-relaxed whitespace-pre-wrap break-words">
      {text.split(/\*\*([^*\n]+)\*\*/g).map((part, index) =>
        index % 2 ? (
          <strong key={index} className="font-semibold text-fg">
            {part}
          </strong>
        ) : (
          part
        ),
      )}
    </p>
  );
}

function Turn({ turn }: { turn: AssistantTurn }) {
  const assistant = useAssistant.getState();
  return (
    <>
      {turn.text && (
        <p className="chat-user ml-auto w-fit max-w-[90%] rounded-xl rounded-br-sm bg-accent-soft px-3 py-2 text-[13px] whitespace-pre-wrap break-words">
          {turn.text}
        </p>
      )}
      <article className="chat-reply mt-3 mb-5">
        <p className="mb-1.5 text-[11px] break-words text-accent" title={turn.provider}>
          {t(ACTION_NAMES[turn.action] ?? turn.action)} · {turn.model} · R{turn.project_revision}
          {turn.thumbnail ? t(' · 1 张图') : ''}
          {turn.skills.length ? ` · ${turn.skills.length}${t(' 项技能')}` : ''}
        </p>
        {turn.action === 'skill' || turn.action === 'footage' ? (
          <p className="verbatim text-[13px] whitespace-pre-wrap break-words">
            {turn.action === 'skill' ? turn.reply.split('\n')[0] : t('已按稿子写出画面建议，可以逐条查看。')}
          </p>
        ) : (
          <ReplyText text={turn.reply} />
        )}
        {turn.action === 'skill' && (
          <Button
            variant="default"
            size="sm"
            className="mt-2"
            onClick={() => {
              const [first, ...lines] = turn.reply.split('\n');
              assistant.setSkillDraft({
                title: first.replace(/^#+\s*|\*\*/g, '').trim().slice(0, 64),
                body: lines.join('\n').trim(),
              });
            }}
          >
            {t('审阅并保存')}
          </Button>
        )}
        {turn.action === 'brief' && (
          <Button
            variant="default"
            size="sm"
            className="mt-2"
            onClick={() => {
              const app = useApp.getState();
              if (!app.data?.health.filmcraft?.available || app.busy) {
                toast('请先安装 FilmCraft CLI，并等当前操作完成');
                return;
              }
              useRoughCut.getState().openWith({ brief: turn.reply, provider: assistant.providerId });
            }}
          >
            {t('带入粗剪')}
          </Button>
        )}
        {turn.action === 'footage' && (
          <Button
            variant="default"
            size="sm"
            className="mt-2"
            onClick={() => {
              assistant.setFootage(turn);
              assistant.setFinderOpen(true);
              assistant.setPanelOpen(false);
            }}
          >
            {t('查看画面清单')}
          </Button>
        )}
      </article>
    </>
  );
}

export function AssistantPanel({ hidden }: { hidden: boolean }) {
  const providers = useApp(state => state.providers);
  const project = useApp(state => state.data?.project);
  const preview = useApp(state => state.preview);
  const locked = useLocked();
  const busy = useApp(state => state.busy);
  const providerId = useAssistant(state => state.providerId);
  const history = useAssistant(state => state.history);
  const input = useAssistant(state => state.input);
  const attachImage = useAssistant(state => state.attachImage);
  const turnsRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);

  const service = providers.find(item => item.id === providerId);
  const model = service?.default_model;
  const turns = history?.turns ?? [];
  const cutOpen = useRoughCut(state => state.open);
  const cutReview = useRoughCut(state => state.review);
  const cutLocal = useRoughCut(state => state.local);
  const taskTitle = cutLocal ? t('局部修改') : cutReview ? t('审片与返修') : t('AI 粗剪');
  const unavailable = locked || !model || !history;
  // A disabled button must say why, otherwise it looks broken.
  const blocked = locked
    ? t('上一个操作还没结束，稍等一下。')
    : !model
      ? providers.length
        ? t('没有可用的模型，请到「设置 → 模型服务」检查。')
        : t('请先添加一个模型')
      : !history
        ? t('正在读取本工程对话…')
        : null;
  const canAttach = !!service?.capabilities.vision && !!preview && preview.kind !== 'audio';

  // The composer needs the project history; load it whenever it is missing so
  // opening the panel from anywhere (menu, rough cut, guide) never dead-ends.
  useEffect(() => {
    if (!history && project) void useAssistant.getState().loadHistory();
  }, [history, project?.id]);

  // A select with an unknown value silently shows its first option, which looks
  // like a chosen model while the composer stays disabled. Pick a real default.
  useEffect(() => {
    const usable = providers.filter(item => item.configured && item.adapter_available && item.default_model);
    if (!usable.length) return;
    if (!usable.some(item => item.id === providerId)) useAssistant.getState().setProvider(usable[0].id);
  }, [providers, providerId]);

  useEffect(() => {
    const element = turnsRef.current;
    if (element) element.scrollTop = element.scrollHeight;
  }, [turns.length]);

  useEffect(() => {
    if (!canAttach && attachImage) useAssistant.getState().setAttachImage(false);
  }, [canAttach, attachImage]);

  async function clearHistory() {
    const accepted = await confirmAction(
      t('清空本工程对话'),
      t('本机对话、口播稿、画面建议和未保存的草稿会被删除。已保存的技能、剪辑方案和时间线会保留。'),
      t('清空'),
      true,
    );
    if (accepted) void useAssistant.getState().clearHistory();
  }

  return (
    <Panel id="assistantPanel" hidden={hidden} className="assistant border-l border-line">
      <PanelHeader
        title={cutOpen ? taskTitle : t('剪辑助手')}
        actions={
          cutOpen ? (
            <IconButton
              label={t('关闭')}
              size="sm"
              data-close="roughCutDialog"
              disabled={busy}
              onClick={() => useRoughCut.getState().close()}
            >
              <X className="size-4" />
            </IconButton>
          ) : (
            <IconButton
              id="hideAssistant"
              label={t('收起助手')}
              size="sm"
              onClick={() => {
                useAssistant.getState().setPanelOpen(false);
                document.getElementById('assistantVisibility')?.focus();
              }}
            >
              <X className="size-4" />
            </IconButton>
          )
        }
      />

      <div hidden={cutOpen} className="assistant-model flex items-center gap-2 px-3 pt-3">
        <select
          id="assistantProvider"
          aria-label={t('对话模型')}
          value={providerId}
          disabled={locked}
          onChange={event => useAssistant.getState().setProvider(event.target.value)}
        >
          {providers.length ? (
            <>
              {!providers.some(item => item.id === providerId) && (
                <option value="" disabled>{t('请选择模型')}</option>
              )}
              {providers.map(item => (
                <option key={item.id} value={item.id} title={`${item.serviceName ?? item.id} · ${item.default_model}`}>
                  {modelLabel(item, providers)}
                </option>
              ))}
            </>
          ) : (
            <option value="">{t('请添加模型')}</option>
          )}
        </select>
        <Button
          id="editServices"
          variant="quiet"
          size="sm"
          onClick={() => {
            goTo('settings');
            if (!providers.length) useSettings.getState().openServiceDialog();
          }}
        >
          {providers.length ? t('管理') : t('添加服务')}
        </Button>
      </div>

      <details id="assistantSettings" hidden={cutOpen} className="border-b border-line px-3.5 py-2">
        <summary className="cursor-pointer text-xs text-fg-3">
          {service ? `${t('发送给 ')}${service.serviceName ?? service.id}${t(' 的工程信息')}` : t('发送哪些工程信息？')}
        </summary>
        <div className="grid gap-2 py-2">
          <p className="text-[11px] leading-relaxed text-fg-3">
            {t('每次发送或请 AI 整理，会分享工程名称、要求、素材名和时长、上次粗剪选段、已选技能及最近 8 轮文字的节选。本机保留最近 80 轮。不会上传原视频。')}
          </p>
          <Button
            id="clearAssistant"
            variant="quiet"
            size="sm"
            className="justify-self-start"
            disabled={locked || !turns.length}
            onClick={() => void clearHistory()}
          >
            {t('清空本工程对话')}
          </Button>
        </div>
      </details>

      <div
        id="assistantTurns"
        ref={turnsRef}
        role={cutOpen ? undefined : 'log'}
        aria-label={cutOpen ? taskTitle : t('工程对话')}
        className={cutOpen ? 'cut-task-scroll min-h-0 flex-1 overflow-hidden' : 'min-h-0 flex-1 overflow-auto px-4 py-4'}
      >
        {!cutOpen && (
          <>
            {!turns.length && (
              <div className="assistant-empty flex h-full flex-col items-start justify-center gap-2">
                <h3 className="text-base font-semibold">{t('这条视频想怎么剪？')}</h3>
                <p className="mb-2 text-xs text-fg-3">{t('可以边聊边改要求，整理好后带入粗剪。')}</p>
                {[t('帮我设计一个抓人的开头'), t('我想把这条片子剪成 30 秒')].map(example => (
                  <Button
                    key={example}
                    variant="default"
                    size="sm"
                    className="font-normal"
                    onClick={() => {
                      useAssistant.getState().setInput(example);
                      inputRef.current?.focus();
                    }}
                  >
                    {example}
                  </Button>
                ))}
                <Button
                  variant="quiet"
                  size="sm"
                  onClick={() => {
                    useAssistant.getState().setFinderOpen(true);
                    useAssistant.getState().setPanelOpen(false);
                  }}
                >
                  {t('只有口播稿？去找素材')}
                </Button>
              </div>
            )}
            {turns.map((turn, index) => (
              <Turn key={`${history?.revision}-${index}`} turn={turn} />
            ))}
          </>
        )}
        {/* The open task replaces the conversation until it is closed. */}
        <RoughCutPanel />
      </div>

      <div hidden={cutOpen} className="assistant-bottom grid flex-none gap-2 border-t border-line p-3">
        <Notice slot="assistantStatus" />
        {blocked && <p className="text-[11px] text-fg-3">{blocked}</p>}
        <SkillPicker id="assistantSkills" />

        <form
          id="assistantForm"
          className="overflow-hidden rounded-lg border border-line bg-inset focus-within:border-accent"
          onSubmit={event => {
            event.preventDefault();
            if (!model) {
              goTo('settings');
              useSettings.getState().openServiceDialog();
              return;
            }
            void useAssistant.getState().ask('chat');
          }}
        >
          <textarea
            id="assistantInput"
            ref={inputRef}
            aria-label={t('给剪辑助手的消息')}
            maxLength={8000}
            rows={3}
            readOnly={locked}
            value={input}
            placeholder={t('问个问题，或说说你想怎么剪…')}
            className="!min-h-[64px] !max-h-[25dvh] !border-0 !bg-transparent !shadow-none focus:!ring-0"
            onChange={event => useAssistant.getState().setInput(event.target.value)}
            onKeyDown={event => {
              if (!event.nativeEvent.isComposing && event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
                event.preventDefault();
                void useAssistant.getState().ask('chat');
              }
            }}
          />
          <div className="flex items-center justify-between gap-2 px-2.5 pb-2">
            <label
              className="flex min-w-0 items-center gap-1.5 text-xs text-fg-3"
              title={t('先点素材库中的图片或视频，只发送这一张缩略图')}
            >
              <input
                id="assistantImage"
                type="checkbox"
                checked={attachImage && canAttach}
                disabled={locked || !canAttach}
                onChange={event => useAssistant.getState().setAttachImage(event.target.checked)}
              />
              {t('附预览素材缩略图')}
            </label>
            <Button
              id="assistantSend"
              type="submit"
              variant="primary"
              size="sm"
              title={t('Ctrl / ⌘ + Enter 发送')}
              disabled={unavailable || !input.trim()}
            >
              {t('发送')}
            </Button>
          </div>
        </form>

        <div className="assistant-actions flex gap-2">
          <Button
            id="assistantSkill"
            variant="default"
            size="sm"
            className="flex-1"
            title={t('让 AI 根据对话和已执行的粗剪起草技能')}
            disabled={unavailable || !(project?.brief || input.trim() || turns.length)}
            onClick={() => void useAssistant.getState().ask('skill')}
          >
            {t('总结技能')}
          </Button>
          <Button
            id="assistantBrief"
            variant="default"
            size="sm"
            className="flex-1"
            title={t('让 AI 整理要求，然后由你审阅')}
            disabled={unavailable || !(project?.brief || input.trim() || turns.length)}
            onClick={() => void useAssistant.getState().ask('brief')}
          >
            {t('整理要求去粗剪')}
          </Button>
        </div>
      </div>
    </Panel>
  );
}
