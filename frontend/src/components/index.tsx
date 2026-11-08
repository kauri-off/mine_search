import { cn } from "@/cn";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { Copy, Check } from "lucide-react";
import { toast } from "sonner";
import { useTranslation } from "@/i18n";
import { copyText } from "@/utils/clipboard";

interface CopyButtonProps {
  text: string;
  label?: string;
  className?: string;
}

export const CopyButton = ({ text, label, className }: CopyButtonProps) => {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(
    () => () => {
      if (timer.current) clearTimeout(timer.current);
    },
    [],
  );

  const handleCopy = async () => {
    if (!(await copyText(text))) {
      toast.error(t.common.copyFailed);
      return;
    }
    setCopied(true);
    if (timer.current) clearTimeout(timer.current);
    timer.current = setTimeout(() => setCopied(false), 1500);
  };

  const name = copied ? t.copyButton.copied : (label ?? t.copyButton.copy);

  return (
    <button
      type="button"
      onClick={handleCopy}
      title={name}
      aria-label={name}
      className={cn(
        "relative inline-flex items-center justify-center w-6 h-6 rounded-md shrink-0 before:absolute before:-inset-2",
        copied
          ? "bg-green-900/40 text-green-400"
          : "bg-surface hover:bg-border text-faint hover:text-slate-300",
        className,
      )}
    >
      <Copy className="icon-swap absolute w-3 h-3" data-hidden={copied} aria-hidden="true" />
      <Check className="icon-swap absolute w-3 h-3" data-hidden={!copied} aria-hidden="true" />
    </button>
  );
};

interface WordmarkProps {
  className?: string;
}

export const Wordmark = ({ className }: WordmarkProps) => (
  <span className={cn("font-bold text-slate-100 tracking-tight", className)}>
    Mine<span className="text-indigo-400">Search</span>
  </span>
);

interface ToggleButtonProps {
  label: string;
  active: boolean;
  onClick: () => void;
  color?: "blue" | "red";
}

export const ToggleButton = ({ label, active, onClick, color = "blue" }: ToggleButtonProps) => {
  const { t } = useTranslation();
  return (
    <button
      type="button"
      onClick={onClick}
      aria-pressed={active}
      className={cn(
        "w-full py-2 px-3 rounded-lg text-sm font-medium flex justify-between items-center gap-3 text-left",
        active
          ? color === "red"
            ? "bg-red-600/20 border border-red-600/40 text-red-300"
            : "bg-indigo-600/20 border border-indigo-600/40 text-indigo-300"
          : "bg-surface border border-border text-faint hover:text-slate-300 hover:border-border-hover",
      )}
    >
      <span>{label}</span>
      <span aria-hidden="true" className="text-xs px-1.5 py-0.5 rounded font-medium bg-black/20 shrink-0">
        {active ? t.common.on : t.common.off}
      </span>
    </button>
  );
};

const STATUS_COLORS: Record<string, string> = {
  gray: "bg-slate-600/30 text-slate-300 border-slate-500/50",
  blue: "bg-indigo-600/20 text-indigo-300 border-indigo-500/40",
  amber: "bg-amber-500/20 text-amber-300 border-amber-500/40",
  green: "bg-green-500/20 text-green-300 border-green-500/40",
  purple: "bg-purple-500/20 text-purple-300 border-purple-500/40",
  red: "bg-red-500/20 text-red-300 border-red-500/40",
};

interface StatusBlockProps {
  label: string;
  active: boolean;
  activeColor: string;
  onClick?: () => void;
}

export const StatusBlock = ({ label, active, activeColor, onClick }: StatusBlockProps) => {
  const classes = cn(
    "px-2 py-0.5 rounded border text-xs font-medium whitespace-nowrap",
    active
      ? (STATUS_COLORS[activeColor] ?? STATUS_COLORS.gray)
      : "bg-surface text-faint border-border",
  );

  if (!onClick) return <span className={classes}>{label}</span>;

  return (
    <button
      type="button"
      onClick={onClick}
      aria-pressed={active}
      className={cn(classes, !active && "hover:border-slate-500 hover:text-slate-300")}
    >
      {label}
    </button>
  );
};

interface SpinnerProps {
  className?: string;
}

export const Spinner = ({ className }: SpinnerProps) => {
  const { t } = useTranslation();
  return (
    <svg
      className={cn("animate-spin w-8 h-8 text-indigo-500", className)}
      xmlns="http://www.w3.org/2000/svg"
      fill="none"
      viewBox="0 0 24 24"
      aria-label={t.common.loading}
      role="status"
    >
      <circle className="opacity-25" cx="12" cy="12" r="10" stroke="currentColor" strokeWidth="4" />
      <path className="opacity-75" fill="currentColor" d="M4 12a8 8 0 018-8V0C5.373 0 0 5.373 0 12h4z" />
    </svg>
  );
};

interface ErrorStateProps {
  message: string;
  onRetry?: () => void;
  action?: ReactNode;
  compact?: boolean;
}

export const ErrorState = ({ message, onRetry, action, compact }: ErrorStateProps) => {
  const { t } = useTranslation();
  return (
    <div role="alert" className={cn("flex flex-col items-center gap-3 text-center", compact ? "py-6" : "py-16")}>
      <p className="text-sm text-red-400">{message}</p>
      {onRetry && (
        <button
          type="button"
          onClick={onRetry}
          className="px-4 py-2 rounded-lg text-sm font-medium bg-surface border border-border text-slate-300 hover:border-border-hover"
        >
          {t.common.retry}
        </button>
      )}
      {action}
    </div>
  );
};

export const Kbd = ({ children }: { children: ReactNode }) => (
  <kbd className="inline-flex items-center justify-center min-w-5 h-5 px-1.5 rounded border border-border bg-surface font-mono text-[11px] text-slate-300">
    {children}
  </kbd>
);
