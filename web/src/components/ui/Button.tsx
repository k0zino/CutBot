import { forwardRef, type ButtonHTMLAttributes, type ReactNode } from 'react';
import { cn } from '@/lib/cn';

export type ButtonVariant = 'primary' | 'default' | 'quiet' | 'danger';
export type ButtonSize = 'sm' | 'md' | 'lg';

/**
 * Native-tool button language: flat, monochrome, one hairline at most.
 *
 * Colour is reserved for the single primary action, selected tools and state.
 * Everything else stays neutral:
 *   primary  the page or dialog's main action (high contrast)
 *   default  ordinary dialog/form button
 *   quiet    borderless text action, like a menu item
 *   danger   same chrome as `default`, red label only
 */
const VARIANTS: Record<ButtonVariant, string> = {
  primary:
    'bg-primary text-primary-fg border border-primary-border hover:bg-primary-hover disabled:bg-raised disabled:text-fg-disabled disabled:border-line',
  default:
    'bg-raised text-fg border border-line-strong hover:bg-raised-hover disabled:bg-raised disabled:text-fg-disabled disabled:border-line',
  quiet:
    'text-fg-2 border border-transparent hover:bg-hover hover:text-fg disabled:text-fg-disabled disabled:hover:bg-transparent',
  danger:
    'bg-raised text-danger border border-line-strong hover:bg-raised-hover hover:border-danger-soft disabled:bg-raised disabled:text-fg-disabled disabled:border-line',
};

/* One control scale shared with inputs and selects: 28 / 32 / 36. */
const SIZES: Record<ButtonSize, string> = {
  sm: 'h-[var(--control-sm)] px-2.5 text-[12px] gap-1.5',
  md: 'h-[var(--control-md)] px-3 text-[12.5px] gap-1.5',
  lg: 'h-[var(--control-lg)] px-3.5 text-[13px] gap-2',
};

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: ButtonSize;
  icon?: ReactNode;
}

export const Button = forwardRef<HTMLButtonElement, ButtonProps>(function Button(
  { variant = 'default', size = 'md', icon, className, children, type = 'button', ...rest },
  ref,
) {
  return (
    <button
      ref={ref}
      type={type}
      className={cn(
        'btn inline-flex flex-none items-center justify-center rounded-md font-medium whitespace-nowrap select-none',
        'disabled:cursor-default',
        VARIANTS[variant],
        SIZES[size],
        className,
      )}
      {...rest}
    >
      {icon}
      {children}
    </button>
  );
});

export interface IconButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  /** Required: an icon-only control must still name itself for assistive tech. */
  label: string;
  /** Extra tooltip text (keyboard shortcut, caveat); aria-label stays `label`. */
  hint?: string;
  size?: 'sm' | 'md';
  /** Pressed state: the tool is on (panel visible, mode active). */
  active?: boolean;
  /** Tint the icon only — AI and destructive tools are marked by glyph, not fill. */
  tone?: 'ai' | 'danger';
}

/** Toolbar button: no border, no fill, hover and pressed states only. */
export const IconButton = forwardRef<HTMLButtonElement, IconButtonProps>(function IconButton(
  { label, hint, size = 'md', active = false, tone, className, children, type = 'button', ...rest },
  ref,
) {
  return (
    <button
      ref={ref}
      type={type}
      aria-label={label}
      title={hint ?? label}
      aria-pressed={active || undefined}
      className={cn(
        'btn inline-flex flex-none items-center justify-center rounded-md border border-transparent',
        size === 'sm' ? 'size-[var(--control-sm)]' : 'size-[var(--control-md)]',
        active ? 'bg-active text-fg' : 'text-fg-2 hover:bg-hover hover:text-fg',
        tone === 'ai' && !active && 'text-ai hover:text-ai',
        tone === 'danger' && 'hover:text-danger',
        'disabled:text-fg-disabled disabled:hover:bg-transparent',
        className,
      )}
      {...rest}
    >
      {children}
    </button>
  );
});

/** Vertical hairline between toolbar groups. */
export function ToolbarDivider() {
  return <span aria-hidden="true" className="mx-1 h-4 w-px flex-none bg-line-strong" />;
}
