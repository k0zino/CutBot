import { useEffect, useRef, useState, type ReactNode } from 'react';
import { Check } from '@/components/icons';
import { cn } from '@/lib/cn';

export interface MenuEntry {
  /** Section heading (non-interactive). */
  section?: string;
  /** Hairline between groups. */
  separator?: boolean;
  label?: ReactNode;
  icon?: ReactNode;
  /** Right-aligned hint, usually a shortcut. */
  hint?: ReactNode;
  /** Renders as a check item; `onSelect` toggles it. */
  checked?: boolean;
  disabled?: boolean;
  danger?: boolean;
  onSelect?: () => void;
}

interface MenuProps {
  /** Accessible name of the trigger. */
  label: string;
  /** Trigger content; defaults to the label. */
  trigger?: ReactNode;
  triggerClassName?: string;
  entries: MenuEntry[];
  align?: 'start' | 'end';
}

/**
 * Title-bar overflow menu: a trigger plus a keyboard-navigable list. Everything
 * that is not needed on every click lives here, the way a desktop app keeps its
 * menu bar from eating the window.
 */
export function Menu({ label, trigger, triggerClassName, entries, align = 'start' }: MenuProps) {
  const [open, setOpen] = useState(false);
  const [above, setAbove] = useState(false);
  const root = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      if (!root.current?.contains(event.target as Node)) setOpen(false);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        setOpen(false);
        triggerRef.current?.focus();
        return;
      }
      if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
      const items = [...(root.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)') ?? [])];
      if (!items.length) return;
      event.preventDefault();
      const current = items.indexOf(document.activeElement as HTMLButtonElement);
      const next = event.key === 'ArrowDown' ? (current + 1) % items.length : (current - 1 + items.length) % items.length;
      items[next]?.focus();
    };
    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [open]);

  return (
    <div ref={root} className="relative flex-none">
      <button
        ref={triggerRef}
        type="button"
        aria-label={label}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={event => {
          const rect = event.currentTarget.getBoundingClientRect();
          setAbove(rect.bottom > window.innerHeight - 156 && rect.top >= 156);
          setOpen(value => !value);
        }}
        className={cn(
          'btn inline-flex h-[var(--control-md)] items-center gap-1.5 rounded-md border border-transparent px-1.5 text-[12px] text-fg-2',
          'hover:bg-hover hover:text-fg',
          open && 'bg-active text-fg',
          triggerClassName,
        )}
      >
        {trigger ?? label}
      </button>
      {open && (
        <div
          role="menu"
          aria-label={label}
          className={cn(
            'absolute z-50 max-h-[70dvh] w-[260px] overflow-y-auto rounded-lg border border-line-strong bg-elevated py-1.5 shadow-pop',
            above ? 'bottom-[calc(100%+4px)]' : 'top-[calc(100%+4px)]',
            align === 'end' ? 'right-0' : 'left-0',
          )}
        >
          {entries.map((entry, index) => {
            if (entry.separator) return <div key={`sep-${index}`} className="my-1 h-px bg-line" />;
            if (entry.section) {
              return (
                <p key={`sec-${index}`} className="px-2.5 pt-1.5 pb-1 text-[10.5px] text-fg-3">
                  {entry.section}
                </p>
              );
            }
            return (
              <button
                key={`item-${index}`}
                type="button"
                role="menuitem"
                disabled={entry.disabled}
                onClick={() => {
                  setOpen(false);
                  entry.onSelect?.();
                }}
                className={cn(
                  'flex w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-[12px]',
                  entry.danger ? 'text-danger hover:bg-hover' : 'text-fg hover:bg-hover',
                  'disabled:text-fg-disabled disabled:hover:bg-transparent',
                )}
              >
                <span className="flex size-3.5 flex-none items-center justify-center text-fg-3">
                  {entry.checked !== undefined ? (
                    <Check className={cn('size-3', entry.checked ? 'opacity-100' : 'opacity-0')} weight="bold" />
                  ) : (
                    entry.icon
                  )}
                </span>
                <span className="min-w-0 flex-1 truncate">{entry.label}</span>
                {entry.hint && <span className="flex-none text-[10.5px] text-fg-3">{entry.hint}</span>}
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
