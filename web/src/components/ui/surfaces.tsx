import * as SwitchPrimitive from '@radix-ui/react-switch';
import { Children, isValidElement, useEffect, useMemo, useRef, type ReactNode } from 'react';
import { CaretRight } from '@/components/icons';
import { cn } from '@/lib/cn';

/* --- panels ------------------------------------------------------------- */

interface PanelProps extends React.HTMLAttributes<HTMLElement> {
  children: ReactNode;
}

/** A docked region using the shared panel surface geometry. */
export function Panel({ children, className, ...rest }: PanelProps) {
  return (
    <section className={cn('flex min-h-0 min-w-0 flex-col bg-panel', className)} {...rest}>
      {children}
    </section>
  );
}

interface PanelHeaderProps {
  title?: ReactNode;
  actions?: ReactNode;
  children?: ReactNode;
  className?: string;
}

/** 36px panel title bar, the way native editors label a docked panel. */
export function PanelHeader({ title, actions, children, className }: PanelHeaderProps) {
  return (
    <header
      className={cn(
        'flex h-[var(--control-lg)] flex-none items-center gap-2 border-b border-line bg-panel px-3 text-[12px]',
        className,
      )}
    >
      {title && <h2 className="min-w-0 truncate font-medium text-fg-2">{title}</h2>}
      {children}
      {actions && <div className="ml-auto flex flex-none items-center gap-0.5">{actions}</div>}
    </header>
  );
}

interface EmptyStateProps {
  icon?: ReactNode;
  title: ReactNode;
  description?: ReactNode;
  action?: ReactNode;
  className?: string;
}

/** Native editors say "nothing here" in one muted line; they do not illustrate it. */
export function EmptyState({ icon, title, description, action, className }: EmptyStateProps) {
  return (
    <div className={cn('flex flex-1 flex-col items-center justify-center gap-2 px-6 py-12 text-center', className)}>
      {icon && <div className="text-fg-disabled">{icon}</div>}
      <p className="text-[14px] font-medium text-fg-2">{title}</p>
      {description && <p className="max-w-md text-xs leading-relaxed text-fg-3">{description}</p>}
      {action && <div className="mt-1">{action}</div>}
    </div>
  );
}

/* --- segmented ---------------------------------------------------------- */

interface SegmentedOption<T extends string> {
  value: T;
  label: ReactNode;
  title?: string;
}

interface SegmentedProps<T extends string> {
  options: SegmentedOption<T>[];
  value: T;
  onChange: (value: T) => void;
  className?: string;
  size?: 'sm' | 'md';
  /** Extra attributes per option, e.g. data-filter / data-layout. */
  attributes?: (value: T) => Record<string, string>;
}

/** Pressed-button group for filters and layout switches. */
export function Segmented<T extends string>({ options, value, onChange, className, size = 'md', attributes }: SegmentedProps<T>) {
  return (
    <div role="group" className={cn('inline-flex flex-none items-center gap-0 overflow-hidden rounded-md border border-line-strong bg-inset', className)}>
      {options.map(option => (
        <button
          key={option.value}
          type="button"
          title={option.title}
            aria-label={option.title}
          aria-pressed={value === option.value}
          onClick={() => onChange(option.value)}
          className={cn(
            'btn inline-flex items-center gap-1.5 font-medium whitespace-nowrap',
            size === 'sm' ? 'h-[var(--control-sm)] px-2 text-[11px]' : 'h-[var(--control-md)] px-2.5 text-[12px]',
            value === option.value ? 'lit' : 'text-fg-3 hover:bg-hover hover:text-fg-2',
          )}
          {...(attributes?.(option.value) ?? {})}
        >
          {option.label}
        </button>
      ))}
    </div>
  );
}

/* --- small parts -------------------------------------------------------- */

export function Badge({
  children,
  tone = 'neutral',
  className,
}: {
  children: ReactNode;
  tone?: 'neutral' | 'accent' | 'ok' | 'warn' | 'danger' | 'ai';
  className?: string;
}) {
  const tones = {
    neutral: 'bg-active text-fg-2',
    accent: 'bg-accent text-on-accent',
    ok: 'bg-ok/15 text-ok',
    warn: 'bg-warn/15 text-warn',
    danger: 'bg-danger/15 text-danger',
    ai: 'bg-ai-soft text-ai',
  };
  return (
    <span className={cn('inline-flex items-center gap-1 rounded-sm px-1.5 py-0.5 text-[10.5px] leading-none', tones[tone], className)}>
      {children}
    </span>
  );
}

export function Kbd({ children }: { children: ReactNode }) {
  return (
    <kbd className="rounded-sm border border-line-strong bg-inset px-1 py-0.5 font-mono text-[10px] text-fg-3">{children}</kbd>
  );
}

export function StatusDot({ tone = 'idle' }: { tone?: 'idle' | 'ok' | 'problem' }) {
  return (
    <i
      aria-hidden="true"
      className={cn(
        'inline-block size-1.5 flex-none rounded-full',
        tone === 'ok' ? 'bg-ok' : tone === 'problem' ? 'bg-danger' : 'bg-fg-3',
      )}
    />
  );
}

export function Switch({
  checked,
  onCheckedChange,
  id,
  disabled,
  label,
}: {
  checked: boolean;
  onCheckedChange: (checked: boolean) => void;
  id?: string;
  disabled?: boolean;
  label?: string;
}) {
  return (
    <SwitchPrimitive.Root
      id={id}
      checked={checked}
      onCheckedChange={onCheckedChange}
      disabled={disabled}
      aria-label={label}
      className={cn(
        'relative h-[14px] w-[24px] flex-none rounded-full border border-transparent transition-colors',
        checked ? 'bg-accent' : 'bg-line-strong',
        disabled && 'opacity-50',
      )}
    >
      <SwitchPrimitive.Thumb className="block size-[10px] translate-x-[2px] rounded-full bg-fg-2 transition-transform data-[state=checked]:translate-x-[12px] data-[state=checked]:bg-on-accent" />
    </SwitchPrimitive.Root>
  );
}

interface FieldProps {
  label: ReactNode;
  hint?: ReactNode;
  children: ReactNode;
  className?: string;
  htmlFor?: string;
}

/** Label above control, optional hint below. */
export function Field({ label, hint, children, className, htmlFor }: FieldProps) {
  return (
    <label className={cn('grid min-w-0 gap-1', className)} htmlFor={htmlFor}>
      <span className="text-xs font-medium text-fg-2">{label}</span>
      {children}
      {hint && <span className="text-[10.5px] leading-relaxed text-fg-3">{hint}</span>}
    </label>
  );
}

export function CheckLabel({
  children,
  className,
  ...rest
}: { children: ReactNode; className?: string } & React.InputHTMLAttributes<HTMLInputElement>) {
  const labelClass = cn('inline-flex min-w-0 items-center gap-1.5 text-[12px] text-fg-2', className);
  // Some callers bring their own <input> (it carries an id the scripts rely on);
  // rendering a second box would show two checkboxes for one option.
  const bringsInput = Children.toArray(children).some(child => isValidElement(child) && child.type === 'input');
  if (bringsInput) {
    const { id, hidden, title } = rest as { id?: string; hidden?: boolean; title?: string };
    return (
      <label className={labelClass} id={id} hidden={hidden} title={title}>
        {children}
      </label>
    );
  }
  return (
    <label className={labelClass}>
      <input type="checkbox" {...rest} />
      <span className="min-w-0">{children}</span>
    </label>
  );
}

/** Search box with a leading icon; the input keeps its own id for labels and scripts. */
export function SearchField({
  id,
  value,
  onChange,
  placeholder,
  label,
  icon,
  className,
}: {
  id: string;
  value: string;
  onChange: (value: string) => void;
  placeholder: string;
  label: string;
  icon: ReactNode;
  className?: string;
}) {
  return (
    <label
      className={cn(
        'flex h-[var(--control-md)] min-w-0 items-center gap-2 rounded-md border border-line-strong bg-inset px-2.5 text-fg-3',
        'focus-within:border-accent',
        className,
      )}
    >
      {icon}
      <input
        id={id}
        type="search"
        value={value}
        aria-label={label}
        placeholder={placeholder}
        onChange={event => onChange(event.target.value)}
        className="!h-auto !min-h-0 !border-0 !bg-transparent !p-0 !shadow-none"
      />
    </label>
  );
}

/* --- collapsible sections ----------------------------------------------- */

interface CollapseProps {
  id?: string;
  title: ReactNode;
  /** Right-aligned summary shown while collapsed, e.g. "9 条 · 2 个文件". */
  meta?: ReactNode;
  defaultOpen?: boolean;
  /** Persist the open state under this localStorage key. */
  storageKey?: string;
  children: ReactNode;
  className?: string;
  bodyClassName?: string;
}

function readOpen(key: string | undefined, fallback: boolean): boolean {
  if (!key) return fallback;
  try {
    const stored = localStorage.getItem(`cutbot.collapse.${key}`);
    return stored === null ? fallback : stored === '1';
  } catch {
    return fallback;
  }
}

/**
 * Panel section that folds away, the way editors keep secondary stacks out of
 * the way. Native <details> for keyboard and assistive tech; the open state is
 * remembered so a workspace keeps its shape between sessions.
 */
export function Collapse({
  id,
  title,
  meta,
  defaultOpen = true,
  storageKey,
  children,
  className,
  bodyClassName,
}: CollapseProps) {
  const ref = useRef<HTMLDetailsElement>(null);
  const initial = useMemo(() => readOpen(storageKey, defaultOpen), [storageKey, defaultOpen]);

  useEffect(() => {
    const element = ref.current;
    if (!element) return;
    element.open = initial;
    if (!storageKey) return;
    const onToggle = () => {
      try {
        localStorage.setItem(`cutbot.collapse.${storageKey}`, element.open ? '1' : '0');
      } catch {
        /* Private mode: the fold simply does not persist. */
      }
    };
    element.addEventListener('toggle', onToggle);
    return () => element.removeEventListener('toggle', onToggle);
  }, [storageKey, initial]);

  return (
    <details id={id} ref={ref} open={initial} className={cn('fold', className)}>
      <summary className="fold-summary">
        <CaretRight className="fold-caret" aria-hidden="true" />
        <span className="fold-title">{title}</span>
        {meta && <span className="fold-meta">{meta}</span>}
      </summary>
      <div className={cn('fold-body', bodyClassName)}>{children}</div>
    </details>
  );
}
