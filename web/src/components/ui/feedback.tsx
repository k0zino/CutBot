import { Check } from '@/components/icons';
import { cn } from '@/lib/cn';
import { useApp } from '@/store/app';
import { useUi } from '@/store/ui';
import { Button } from './Button';
import { Modal } from './Modal';
import { t } from '@/lib/i18n';

/**
 * Inline status line for one slot. The element always exists (hidden when
 * empty) so ids stay stable for assistive tech and for the verification scripts.
 */
export function Notice({ slot, className, tone = 'default' }: { slot: string; className?: string; tone?: 'default' | 'bare' }) {
  const notice = useApp(state => state.notices[slot]);
  return (
    <p
      id={slot}
      role="status"
      hidden={!notice}
      className={cn(
        'text-xs whitespace-pre-wrap break-words',
        tone === 'bare'
          ? 'text-fg-2'
          : 'border border-line-strong border-l-2 border-l-accent bg-inset px-2.5 py-1.5 text-fg-2',
        notice?.error && 'border-l-danger text-danger',
        className,
      )}
    >
      {notice?.text ?? ''}
    </p>
  );
}

export function ToastHost() {
  const toasts = useUi(state => state.toasts);
  if (!toasts.length) return null;
  return (
    <div className="pointer-events-none fixed inset-x-0 bottom-4 z-50 flex flex-col items-center gap-2">
      {toasts.map(item => (
        <div
          key={item.id}
          role="status"
          aria-live="polite"
          className="pointer-events-auto flex max-w-[min(460px,calc(100vw-32px))] items-center gap-2 rounded-md border border-line-strong bg-elevated px-2.5 py-1.5 text-[12px] text-fg shadow-pop"
        >
          <Check className="size-4 flex-none text-ok" />
          <span className="break-words">{item.text}</span>
        </div>
      ))}
    </div>
  );
}

/** Promise-based confirmation; the accept button keeps the `#confirmAccept` id. */
export function ConfirmHost() {
  const request = useUi(state => state.confirm);
  return (
    <Modal
      id="confirmDialog"
      open={!!request}
      onOpenChange={open => {
        if (!open) useUi.getState().settleConfirm(false);
      }}
      size="sm"
      title={request?.title ?? ''}
      titleId="confirmTitle"
      description={request?.message}
      descriptionId="confirmMessage"
      footer={
        <>
          <Button variant="default" onClick={() => useUi.getState().settleConfirm(false)}>
            {t('取消')}
          </Button>
          <Button
            id="confirmAccept"
            variant={request?.danger ? 'danger' : 'primary'}
            onClick={() => useUi.getState().settleConfirm(true)}
          >
            {request?.label}
          </Button>
        </>
      }
    >
      <span className="sr-only">{t('确认操作')}</span>
    </Modal>
  );
}
