import { useRef, useState, type ReactNode } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Circle, Cpu, Pencil } from "lucide-react";
import { toast } from "sonner";
import { workerApi } from "@/api/client";
import type { WorkerInfo } from "@/gen/api_pb";
import { useTranslation } from "@/i18n";
import { cn } from "@/cn";
import { relativeTime } from "@/utils/time";
import { WorkerConfigForm } from "./WorkerConfigForm";

function formatUptime(secs: number, u: { h: string; m: string; s: string }): string {
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  if (h > 0) return `${h}${u.h} ${m}${u.m}`;
  return `${m}${u.m} ${secs % 60}${u.s}`;
}

const Metric = ({ label, value }: { label: string; value: string }) => (
  <div className="flex flex-col">
    <span className="text-xs text-muted">{label}</span>
    <span className="text-sm font-medium tabular-nums text-slate-200">{value}</span>
  </div>
);

const SectionHeader = ({ label, chip }: { label: string; chip: ReactNode }) => (
  <div className="flex items-center justify-between mb-2">
    <span className="text-xs font-medium text-slate-400">{label}</span>
    {chip}
  </div>
);

const StateChip = ({ active, label, tone }: { active: boolean; label: string; tone: "green" | "indigo" }) => (
  <span
    className={cn(
      "flex items-center gap-1.5 text-[11px] px-2 py-0.5 rounded-md border",
      active
        ? tone === "green"
          ? "bg-green-900/30 text-green-400 border-green-700/40"
          : "bg-indigo-900/30 text-indigo-300 border-indigo-700/40"
        : "bg-surface text-faint border-border",
    )}
  >
    <Circle className={cn("w-2 h-2", active && "fill-current")} aria-hidden="true" />
    {label}
  </span>
);

export const WorkerCard = ({ worker }: { worker: WorkerInfo }) => {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const m = worker.metrics;
  const serversFound = m ? Number(m.serversFound) : 0;
  const updateDone = m ? Number(m.updateDone) : 0;
  const updateTotal = m ? Number(m.updateTotal) : 0;
  const updateRatio = updateTotal > 0 ? Math.min(1, updateDone / updateTotal) : 0;

  const [editingName, setEditingName] = useState(false);
  const cancelRename = useRef(false);
  const rename = useMutation({
    mutationFn: (name: string) => workerApi.setWorkerName(worker.workerId, name),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["workers"] }),
    onError: () => toast.error(t.workers.renameError),
  });

  const commitRename = (value: string) => {
    setEditingName(false);
    if (cancelRename.current) {
      cancelRename.current = false;
      return;
    }
    const next = value.trim();
    if (next !== (worker.name ?? "")) rename.mutate(next);
  };

  const control = useMutation({
    mutationFn: (fn: (id: string) => Promise<unknown>) => fn(worker.workerId),
    onSettled: () => qc.invalidateQueries({ queryKey: ["workers"] }),
    onError: () => toast.error(t.workers.controlError),
  });
  const busy = control.isPending || !worker.online;
  const lastUpdate = m ? Number(m.lastUpdateUnix) : 0;

  return (
    <div className="p-4 bg-panel border border-border rounded-xl space-y-4 min-w-0">
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-2 min-w-0 flex-1">
          <Cpu className="w-4 h-4 text-indigo-400 shrink-0" aria-hidden="true" />
          {editingName ? (
            <input
              autoFocus
              aria-label={t.feedback.rename}
              defaultValue={worker.name ?? ""}
              placeholder={worker.workerId}
              onKeyDown={(e) => {
                if (e.key === "Enter") e.currentTarget.blur();
                else if (e.key === "Escape") {
                  cancelRename.current = true;
                  e.currentTarget.blur();
                }
              }}
              onBlur={(e) => commitRename(e.target.value)}
              className="min-w-0 flex-1 px-2 py-0.5 bg-surface border border-indigo-500 rounded-md text-sm font-semibold text-slate-100 focus:outline-none focus:ring-1 focus:ring-indigo-500"
            />
          ) : (
            <>
              <span
                onDoubleClick={() => setEditingName(true)}
                title={t.workers.renameHint}
                className="text-sm font-semibold text-slate-100 truncate cursor-text"
              >
                {worker.name || worker.workerId}
              </span>
              <button
                type="button"
                onClick={() => setEditingName(true)}
                aria-label={t.feedback.rename}
                title={t.feedback.rename}
                className="p-1 rounded text-faint hover:text-slate-300 shrink-0"
              >
                <Pencil className="w-3 h-3" />
              </button>
            </>
          )}
        </div>
        <span
          className={cn(
            "flex items-center gap-1.5 text-xs px-2 py-0.5 rounded-md border shrink-0",
            worker.online ? "bg-green-900/30 text-green-400 border-green-700/40" : "bg-surface text-faint border-border",
          )}
        >
          <Circle className="w-2 h-2 fill-current" aria-hidden="true" />
          {worker.online ? t.workers.online : t.workers.offline}
        </span>
      </div>

      <div className="border-b border-border pb-3">
        <Metric label={t.workers.uptime} value={m ? formatUptime(Number(m.uptimeSecs), t.workers.uptimeUnits) : "-"} />
      </div>

      <div>
        <SectionHeader
          label={t.workers.searchMetrics}
          chip={<StateChip active={!!m?.searching} tone="green" label={m?.searching ? t.workers.scanning : t.workers.paused} />}
        />
        <div className="grid grid-cols-2 gap-3">
          <Metric label={t.workers.serversFound} value={m ? serversFound.toLocaleString() : "-"} />
          <Metric label={t.workers.scanRate} value={m ? `${m.scanRate.toFixed(1)}/s` : "-"} />
        </div>
      </div>

      <div>
        <SectionHeader
          label={t.workers.updateMetrics}
          chip={<StateChip active={!!m?.updating} tone="indigo" label={m?.updating ? t.workers.updating : t.workers.idle} />}
        />
        <div className="mb-3">
          <div className="flex items-center justify-between text-xs mb-1">
            <span className="text-muted">{t.workers.updateProgress}</span>
            <span className="text-slate-300 tabular-nums">
              {m ? `${updateDone.toLocaleString()} / ${updateTotal.toLocaleString()}` : "-"}
              {m && updateTotal > 0 ? `  ·  ${(updateRatio * 100).toFixed(0)}%` : ""}
            </span>
          </div>
          <div
            role="progressbar"
            aria-label={t.workers.updateProgress}
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={Math.round(updateRatio * 100)}
            className="h-1.5 rounded-full bg-surface overflow-hidden"
          >
            <div className="progress-fill h-full bg-indigo-500 rounded-full" style={{ transform: `scaleX(${updateRatio})` }} />
          </div>
        </div>
        <div className="grid grid-cols-2 gap-3">
          <Metric label={t.workers.updateRate} value={m ? `${m.updateRate.toFixed(1)}/s` : "-"} />
          <Metric
            label={t.workers.lastUpdate}
            value={lastUpdate > 0 ? relativeTime(new Date(lastUpdate * 1000), t.dateFnsLocale) : t.workers.never}
          />
        </div>
      </div>

      <div className="border-t border-border pt-3 space-y-2">
        <div className="text-xs font-medium text-slate-400">{t.workers.controls}</div>
        <div className="grid grid-cols-2 gap-2">
          <button
            type="button"
            onClick={() => control.mutate(m?.searching ? workerApi.pauseSearch : workerApi.resumeSearch)}
            disabled={busy}
            className="py-2 px-2 rounded-lg text-sm font-medium bg-surface hover:bg-border text-slate-300 disabled:opacity-50 disabled:cursor-not-allowed"
          >
            {m?.searching ? t.workers.pauseSearch : t.workers.resumeSearch}
          </button>
          <button
            type="button"
            onClick={() => control.mutate(workerApi.triggerUpdate)}
            disabled={busy || m?.updating}
            className="py-2 px-2 rounded-lg text-sm font-medium bg-indigo-600/20 border border-indigo-600/40 text-indigo-300 hover:bg-indigo-600/30 disabled:opacity-50 disabled:cursor-not-allowed"
          >
            {t.workers.triggerUpdate}
          </button>
          <button
            type="button"
            onClick={() => control.mutate(workerApi.abortUpdate)}
            disabled={busy || !m?.updating}
            className="col-span-2 py-2 rounded-lg text-sm font-medium bg-red-600/20 border border-red-600/40 text-red-300 hover:bg-red-600/30 disabled:opacity-50 disabled:cursor-not-allowed"
          >
            {t.workers.abortUpdate}
          </button>
        </div>
      </div>

      <WorkerConfigForm worker={worker} />
    </div>
  );
};
