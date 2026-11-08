import { useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { Link2, Radio, Server, Wifi } from "lucide-react";
import { toast } from "sonner";
import { serverApi, workerApi } from "@/api/client";
import { useTranslation } from "@/i18n";

interface PingControlProps {
  serverId: number;
  isPinging: boolean;
  onStart: () => void;
  onFailed: () => void;
}

type Step = { name: "idle" } | { name: "worker" } | { name: "type"; workerId: string };

const option =
  "w-full py-2 px-3 rounded-lg text-sm font-medium bg-surface hover:bg-indigo-600/20 text-slate-400 hover:text-indigo-300 border border-border hover:border-indigo-600/30 flex items-center justify-center gap-2";

export const PingControl = ({ serverId, isPinging, onStart, onFailed }: PingControlProps) => {
  const { t } = useTranslation();
  const [step, setStep] = useState<Step>({ name: "idle" });

  const { data: workers } = useQuery({
    queryKey: ["workers"],
    queryFn: workerApi.listWorkers,
    enabled: step.name === "worker",
    refetchInterval: step.name === "worker" ? 3000 : false,
  });
  const online = (workers ?? []).filter((w) => w.online);

  const ping = useMutation({
    mutationFn: (vars: { workerId: string; withConnection: boolean }) =>
      serverApi.pingServer({ server_id: serverId, with_connection: vars.withConnection, worker_id: vars.workerId }),
    onError: () => {
      toast.error(t.feedback.pingError);
      onFailed();
    },
  });

  const send = (workerId: string, withConnection: boolean) => {
    setStep({ name: "idle" });
    onStart();
    ping.mutate({ workerId, withConnection });
  };

  const cancel = (
    <button type="button" onClick={() => setStep({ name: "idle" })} className="w-full py-1 text-xs text-faint hover:text-slate-300">
      {t.feedback.pingCancel}
    </button>
  );

  if (isPinging) {
    return (
      <button
        type="button"
        disabled
        className="w-full py-2 px-3 rounded-lg text-sm bg-indigo-950/40 text-indigo-400 border border-indigo-900/30 flex items-center justify-center gap-2 cursor-not-allowed"
      >
        <Radio className="w-4 h-4 animate-pulse" />
        {t.serverInfo.pinging}
      </button>
    );
  }

  if (step.name === "worker") {
    return (
      <div className="enter space-y-2">
        <p className="text-xs text-muted text-center">{t.serverInfo.chooseWorker}</p>
        {online.length === 0 ? (
          <p className="text-xs text-faint text-center py-2">{t.serverInfo.noWorkersOnline}</p>
        ) : (
          online.map((w) => (
            <button key={w.workerId} type="button" onClick={() => setStep({ name: "type", workerId: w.workerId })} className={option}>
              <Server className="w-4 h-4 shrink-0" />
              <span className="truncate">{w.name || w.workerId}</span>
            </button>
          ))
        )}
        {cancel}
      </div>
    );
  }

  if (step.name === "type") {
    return (
      <div className="enter space-y-2">
        <p className="text-xs text-muted text-center">{t.serverInfo.choosePingType}</p>
        <button type="button" onClick={() => send(step.workerId, true)} className={option}>
          <Link2 className="w-4 h-4" />
          {t.serverInfo.withConnection}
        </button>
        <button type="button" onClick={() => send(step.workerId, false)} className={option}>
          <Wifi className="w-4 h-4" />
          {t.serverInfo.withoutConnection}
        </button>
        {cancel}
      </div>
    );
  }

  return (
    <button type="button" onClick={() => setStep({ name: "worker" })} className={option}>
      <Radio className="w-4 h-4" />
      {t.serverInfo.pingServer}
    </button>
  );
};
