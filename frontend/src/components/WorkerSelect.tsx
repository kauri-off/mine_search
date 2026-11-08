import { useEffect, useId } from "react";
import { useQuery } from "@tanstack/react-query";
import { workerApi } from "@/api/client";
import { useTranslation } from "@/i18n";

interface WorkerSelectProps {
  value: string;
  onChange: (workerId: string) => void;
}

export const WorkerSelect = ({ value, onChange }: WorkerSelectProps) => {
  const { t } = useTranslation();
  const id = useId();
  const { data: workers } = useQuery({
    queryKey: ["workers"],
    queryFn: workerApi.listWorkers,
    refetchInterval: 3000,
  });
  const online = (workers ?? []).filter((w) => w.online);
  const onlyWorker = online.length === 1 ? online[0].workerId : "";
  const valueIsOnline = online.some((w) => w.workerId === value);
  const resolved = valueIsOnline ? value : onlyWorker;

  useEffect(() => {
    if (resolved !== value && workers) onChange(resolved);
  }, [resolved, value, workers, onChange]);

  return (
    <div className="space-y-1.5">
      <label htmlFor={id} className="text-xs text-slate-400">
        {t.workerSelect.label}
      </label>
      {online.length === 0 ? (
        <p className="text-xs text-faint">{t.workerSelect.none}</p>
      ) : (
        <select
          id={id}
          value={resolved}
          onChange={(e) => onChange(e.target.value)}
          className="w-full bg-surface border border-border rounded-lg px-3 py-2.5 text-sm text-slate-200 focus:outline-none focus:ring-1 focus:ring-indigo-500 focus:border-indigo-500 transition-colors"
        >
          <option value="" disabled>
            {t.workerSelect.placeholder}
          </option>
          {online.map((w) => (
            <option key={w.workerId} value={w.workerId}>
              {w.name || w.workerId}
            </option>
          ))}
        </select>
      )}
    </div>
  );
};
