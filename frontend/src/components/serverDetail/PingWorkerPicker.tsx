import { useEffect, useRef } from "react";
import { useQuery } from "@tanstack/react-query";
import { Server } from "lucide-react";
import { workerApi } from "@/api/client";
import { useTranslation } from "@/i18n";

export const pingOptionClass =
  "w-full py-2 px-3 rounded-lg text-sm font-medium bg-surface hover:bg-indigo-600/20 text-slate-400 hover:text-indigo-300 border border-border hover:border-indigo-600/30 disabled:opacity-70 disabled:cursor-not-allowed flex items-center justify-center gap-2";

interface PingWorkerPickerProps {
  capability?: "advanced" | "permissions";
  onSelect: (workerId: string) => void;
  onCancel: () => void;
}

export const PingWorkerPicker = ({ capability, onSelect, onCancel }: PingWorkerPickerProps) => {
  const { t } = useTranslation();
  const prompt = useRef<HTMLParagraphElement>(null);
  useEffect(() => {
    prompt.current?.focus();
  }, []);
  const { data: workers, isError, isPending } = useQuery({
    queryKey: ["workers"],
    queryFn: workerApi.listWorkers,
    refetchInterval: 3000,
  });
  const online = (workers ?? []).filter((worker) => worker.online);
  const choices = online.filter((worker) => {
    if (capability === "advanced") return worker.supportsAdvancedChecks;
    if (capability === "permissions") return worker.supportsPermissionRefresh;
    return true;
  });
  const unavailable = capability === "permissions" ? t.permissionRefresh.noCapableWorkers : t.advancedPing.noCapableWorkers;
  const emptyMessage = isPending ? t.common.loading
    : isError ? t.feedback.loadError
    : online.length > 0 ? unavailable : t.serverInfo.noWorkersOnline;

  return (
    <div className="enter space-y-2">
      <p ref={prompt} tabIndex={-1} className="text-xs text-muted text-center outline-none">{t.serverInfo.chooseWorker}</p>
      {choices.length === 0 ? (
        <p className="text-xs text-faint text-center py-2" role="status">{emptyMessage}</p>
      ) : choices.map((worker) => (
        <button key={worker.workerId} type="button" onClick={() => onSelect(worker.workerId)} className={pingOptionClass}>
          <Server className="w-4 h-4 shrink-0" />
          <span className="truncate">{worker.name || worker.workerId}</span>
        </button>
      ))}
      <button type="button" onClick={onCancel} className="w-full py-1 text-xs text-faint hover:text-slate-300">
        {t.feedback.pingCancel}
      </button>
    </div>
  );
};
