import { cn } from "@/cn";

export interface SegmentedOption<T> {
  value: T;
  label: string;
  pillClass?: string;
  textClass?: string;
  borderClass?: string;
}

interface SegmentedSwitchProps<T> {
  value: T;
  onChange: (value: T) => void;
  options: SegmentedOption<T>[];
  labelledBy?: string;
  label?: string;
}

export function SegmentedSwitch<T>({ value, onChange, options, labelledBy, label }: SegmentedSwitchProps<T>) {
  const activeIdx = Math.max(0, options.findIndex((o) => o.value === value));
  const active = options[activeIdx];

  const handleKey = (e: React.KeyboardEvent<HTMLButtonElement>, idx: number) => {
    const delta = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    if (delta === 0) return;
    e.preventDefault();
    const next = (idx + delta + options.length) % options.length;
    onChange(options[next].value);
    const radios = e.currentTarget.parentElement?.querySelectorAll<HTMLButtonElement>('[role="radio"]');
    radios?.[next].focus();
  };

  return (
    <div
      role="radiogroup"
      aria-labelledby={labelledBy}
      aria-label={label}
      className={cn(
        "relative flex w-full rounded-lg border bg-surface overflow-hidden transition-colors duration-150",
        active.borderClass ?? "border-border",
      )}
    >
      <span
        aria-hidden="true"
        className={cn("segment-pill absolute inset-y-0 left-0 rounded-md", active.pillClass ?? "bg-indigo-600/40")}
        style={{ width: `${100 / options.length}%`, transform: `translateX(${activeIdx * 100}%)` }}
      />
      {options.map((option, idx) => {
        const selected = idx === activeIdx;
        return (
          <button
            key={option.label}
            type="button"
            role="radio"
            aria-checked={selected}
            tabIndex={selected ? 0 : -1}
            onClick={() => onChange(option.value)}
            onKeyDown={(e) => handleKey(e, idx)}
            className={cn(
              "relative z-10 flex-1 py-1.5 text-xs font-medium transition-colors duration-150",
              "focus:outline-none focus-visible:ring-1 focus-visible:ring-inset focus-visible:ring-indigo-400",
              selected ? (option.textClass ?? "text-indigo-200") : "text-faint hover:text-slate-300",
            )}
          >
            {option.label}
          </button>
        );
      })}
    </div>
  );
}
