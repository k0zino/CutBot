import { useEffect, useState } from 'react';
import { Button } from '@/components/ui/Button';
import { Notice } from '@/components/ui/feedback';
import { Modal } from '@/components/ui/Modal';
import { Field } from '@/components/ui/surfaces';
import { errorMessage, post } from '@/lib/api';
import type { PromptEntry } from '@/lib/types';
import { useApp } from '@/store/app';
import { useAssistant } from '@/store/assistant';
import { toast } from '@/store/ui';
import { t } from '@/lib/i18n';

/** Review a skill the assistant drafted before it enters the skill library. */
export function SkillReviewDialog() {
  const draft = useAssistant(state => state.skillDraft);
  const busy = useApp(state => state.busy);
  const [title, setTitle] = useState('');
  const [body, setBody] = useState('');

  useEffect(() => {
    if (!draft) return;
    setTitle(draft.title);
    setBody(draft.body);
    useApp.getState().notice('skillStatus');
  }, [draft]);

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    const app = useApp.getState();
    await app.work(async () => {
      try {
        await post<PromptEntry>('/api/prompts', { purpose: 'skill', title, body });
        useAssistant.getState().setSkillDraft(null);
        await useAssistant.getState().loadSkills();
        toast('已保存到技能库，使用时请勾选');
      } catch (error) {
        app.notice('skillStatus', errorMessage(error), true);
      }
    }, 'skillDialog');
  }

  return (
    <Modal
      id="skillDialog"
      open={!!draft}
      onOpenChange={open => {
        if (!open) useAssistant.getState().setSkillDraft(null);
      }}
      locked={busy}
      size="md"
      title={t('审阅剪辑技能')}
      footer={
        <Button type="submit" form="reviewSkill" variant="primary" data-lock disabled={busy}>
          {t('保存到技能库')}
        </Button>
      }
    >
      <form id="reviewSkill" className="grid gap-3" onSubmit={submit}>
        <p className="text-[11px] leading-relaxed text-fg-3">
          {t('删去私人信息，只留下想复用的剪法。保存后可在技能库修改，每次勾选才会使用。')}
        </p>
        <Field label={t('名称')} htmlFor="skillTitle">
          <input id="skillTitle" value={title} maxLength={64} required onChange={event => setTitle(event.target.value)} />
        </Field>
        <Field label={t('做法')} htmlFor="skillBody">
          <textarea id="skillBody" rows={9} value={body} required onChange={event => setBody(event.target.value)} />
        </Field>
        <Notice slot="skillStatus" />
      </form>
    </Modal>
  );
}
