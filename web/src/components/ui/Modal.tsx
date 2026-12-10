import { useEffect, useRef, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { X } from '@/components/icons';
import { cn } from '@/lib/cn';
import { IconButton } from './Button';
import { t } from '@/lib/i18n';

interface ModalProps {
  /** Stable id: verification scripts and aria-labelledby rely on it. */
  id: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: ReactNode;
  description?: ReactNode;
  icon?: ReactNode;
  children: ReactNode;
  footer?: ReactNode;
  /** While a write is in flight the dialog must not be dismissable. */
  locked?: boolean;
  size?: 'sm' | 'md' | 'lg' | 'xl';
  className?: string;
  bodyClassName?: string;
  titleId?: string;
  descriptionId?: string;
}

const SIZES = {
  sm: 'max-w-[440px]',
  md: 'max-w-[540px]',
  lg: 'max-w-[700px]',
  xl: 'max-w-[940px]',
};

const FOCUSABLE =
  'a[href], button:not(:disabled), input:not(:disabled):not([type="hidden"]), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])';

function elementId(node: ReactNode): string | undefined {
  if (node && typeof node === 'object' && 'props' in node) {
    const props = (node as { props?: { id?: unknown } }).props;
    if (props && typeof props.id === 'string') return props.id;
  }
  return undefined;
}

/**
 * Portal dialog with a focus trap, Escape/overlay dismissal and a CSSOM scroll
 * lock. Hand-rolled on purpose: Radix's dialog injects a `<style>` element for
 * its scroll lock, which the console's `default-src 'self'` CSP blocks.
 */
export function Modal({
  id,
  open,
  onOpenChange,
  title,
  description,
  icon,
  children,
  footer,
  locked = false,
  size = 'md',
  className,
  bodyClassName,
  titleId,
  descriptionId,
}: ModalProps) {
  const content = useRef<HTMLDivElement>(null);
  const restore = useRef<HTMLElement | null>(null);
  const dismiss = useRef(onOpenChange);
  dismiss.current = onOpenChange;
  const lockedRef = useRef(locked);
  lockedRef.current = locked;

  useEffect(() => {
    if (!open) return;
    restore.current = document.activeElement as HTMLElement | null;
    const previousOverflow = document.body.style.overflow;
    document.body.style.overflow = 'hidden';

    const element = content.current;
    const preferred = element?.querySelector<HTMLElement>('[autofocus]');
    if (!element?.contains(document.activeElement)) (preferred ?? element)?.focus({ preventScroll: true });

    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        if (!lockedRef.current) {
          event.preventDefault();
          dismiss.current(false);
        }
        return;
      }
      if (event.key !== 'Tab' || !content.current) return;
      const focusable = [...content.current.querySelectorAll<HTMLElement>(FOCUSABLE)].filter(
        node => node.offsetParent !== null,
      );
      if (!focusable.length) {
        event.preventDefault();
        return;
      }
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const active = document.activeElement as HTMLElement | null;
      if (event.shiftKey && (active === first || !content.current.contains(active))) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && active === last) {
        event.preventDefault();
        first.focus();
      }
    };
    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      document.removeEventListener('keydown', onKeyDown, true);
      document.body.style.overflow = previousOverflow;
      restore.current?.focus?.();
    };
  }, [open]);

  if (!open) return null;

  const labelId = titleId ?? elementId(title) ?? `${id}-title`;
  const describedBy = description ? (descriptionId ?? elementId(description) ?? `${id}-description`) : undefined;

  return createPortal(
    <>
      <div
        className="dialog-overlay fixed inset-0 z-40 bg-black/60 backdrop-blur-[3px]"
        onPointerDown={() => {
          if (!locked) onOpenChange(false);
        }}
      />
      <div
        id={id}
        ref={content}
        role="dialog"
        aria-modal="true"
        aria-labelledby={labelId}
        aria-describedby={describedBy}
        tabIndex={-1}
        className={cn(
          'fixed top-1/2 left-1/2 z-50 flex max-h-[calc(100dvh-48px)] w-[calc(100vw-48px)] -translate-x-1/2 -translate-y-1/2',
          'flex-col overflow-hidden rounded-xl border border-line-strong bg-elevated shadow-dialog focus:outline-none',
          SIZES[size],
          className,
        )}
      >
        <header className="flex flex-none items-start gap-3 border-b border-line px-5 py-4">
          {icon && <span className="mt-0.5 text-accent">{icon}</span>}
          <div className="min-w-0 flex-1">
            <h2 id={labelId === `${id}-title` ? labelId : undefined} className="text-[15px] font-semibold tracking-[-0.01em] text-fg">
              {title}
            </h2>
            {description && (
              <p id={describedBy === `${id}-description` ? describedBy : undefined} className="mt-1.5 text-xs leading-relaxed text-fg-3">
                {description}
              </p>
            )}
          </div>
          <IconButton
            label={t('关闭')}
            size="sm"
            data-close={id}
            disabled={locked}
            onClick={() => onOpenChange(false)}
          >
            <X className="size-4" />
          </IconButton>
        </header>
        <div className={cn('min-h-0 flex-1 overflow-y-auto px-5 py-4', bodyClassName)}>{children}</div>
        {footer && (
          <footer className="flex flex-none items-center justify-end gap-2 border-t border-line bg-inset px-5 py-3">
            {footer}
          </footer>
        )}
      </div>
    </>,
    document.body,
  );
}
