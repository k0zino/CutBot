import { Button } from '@/components/ui/Button';
import { goTo } from '@/lib/router';
import { useAssistant } from '@/store/assistant';
import { useLocked } from '@/store/app';
import { useRoughCut } from '@/store/roughcut';
import { t } from '@/lib/i18n';

/** Shared by the assistant panel and the rough-cut dialog: pick up to four skills. */
export function SkillPicker({ id, className }: { id: string; className?: string }) {
  const skills = useAssistant(state => state.skills);
  const chosen = useAssistant(state => state.chosen);
  const locked = useLocked();
  const count = Object.keys(chosen).length;

  return (
    <details id={id} className={`skill-picker min-w-0 ${className ?? ''}`}>
      <summary className="cursor-pointer text-xs text-fg-3 hover:text-accent">
        {count ? `${t('剪辑技能 · 已选 ')}${count}${t(' 项')}` : t('剪辑技能 · 未使用')}
      </summary>
      <div className="skill-list mt-1.5 max-h-[24dvh] overflow-auto rounded-lg bg-inset p-2">
        <p className="text-[11px] text-fg-3">
          {skills.length ? t('最多选 4 项。具体要求优先。') : t('还没有技能。可让助手总结，或去技能库手写。')}
        </p>
        {skills.map(skill => (
          <div key={skill.id}>
            <label className="mt-2 flex items-start gap-2 text-[13px] text-fg-2">
              <input
                type="checkbox"
                disabled={locked}
                checked={chosen[skill.id] !== undefined}
                onChange={() => useAssistant.getState().toggleSkill(skill)}
              />
              <strong className="font-medium break-words text-fg">{skill.draft.title}</strong>
            </label>
            <details className="ml-6">
              <summary className="cursor-pointer text-[11px] text-fg-3">{t('查看做法')}</summary>
              <p className="verbatim mt-1 text-xs leading-relaxed whitespace-pre-wrap break-words text-fg-2">
                {skill.draft.body}
              </p>
            </details>
          </div>
        ))}
        <Button
          variant="quiet"
          size="sm"
          className="mt-2"
          onClick={() => {
            useRoughCut.getState().close();
            goTo('prompts');
          }}
        >
          {t('管理技能')}
        </Button>
      </div>
    </details>
  );
}
