import { useState } from "react";
import { Activity, Link2, Radio, Wifi } from "lucide-react";
import { useTranslation } from "@/i18n";
import { PingWorkerPicker, pingOptionClass } from "./PingWorkerPicker";

interface PingControlProps {
  isPinging: boolean;
  isAdvancedPinging: boolean;
  onPing: (workerId: string, withConnection: boolean) => void;
  onAdvancedPing: (workerId: string) => void;
}

type Step = { name: "idle" } | { name: "worker"; advanced: boolean } | { name: "type"; workerId: string };

export const PingControl = ({ isPinging, isAdvancedPinging, onPing, onAdvancedPing }: PingControlProps) => {
  const { t } = useTranslation();
  const [step, setStep] = useState<Step>({ name: "idle" });

  const send = (workerId: string, withConnection: boolean) => {
    setStep({ name: "idle" });
    onPing(workerId, withConnection);
  };

  const cancel = () => setStep({ name: "idle" });

  if (step.name === "worker") {
    return (
      <PingWorkerPicker
        capability={step.advanced ? "advanced" : undefined}
        onCancel={cancel}
        onSelect={(workerId) => {
          if (step.advanced) {
            cancel();
            onAdvancedPing(workerId);
          } else {
            setStep({ name: "type", workerId });
          }
        }}
      />
    );
  }

  if (step.name === "type") {
    return (
      <div className="enter space-y-2">
        <p className="text-xs text-muted text-center">{t.serverInfo.choosePingType}</p>
        <button type="button" onClick={() => send(step.workerId, true)} className={pingOptionClass}>
          <Link2 className="w-4 h-4" />
          {t.serverInfo.withConnection}
        </button>
        <button type="button" onClick={() => send(step.workerId, false)} className={pingOptionClass}>
          <Wifi className="w-4 h-4" />
          {t.serverInfo.withoutConnection}
        </button>
        <button type="button" onClick={cancel} className="w-full py-1 text-xs text-faint hover:text-slate-300">
          {t.feedback.pingCancel}
        </button>
      </div>
    );
  }

  const disabled = isPinging || isAdvancedPinging;
  return (
    <div className="space-y-2">
      <button type="button" disabled={disabled} onClick={() => setStep({ name: "worker", advanced: false })} className={pingOptionClass}>
        <Radio className={isPinging ? "w-4 h-4 animate-pulse" : "w-4 h-4"} />
        {isPinging ? t.serverInfo.pinging : t.serverInfo.pingServer}
      </button>
      <button type="button" disabled={disabled} onClick={() => setStep({ name: "worker", advanced: true })} className={pingOptionClass}>
        <Activity className={isAdvancedPinging ? "w-4 h-4 animate-pulse" : "w-4 h-4"} />
        {isAdvancedPinging ? t.advancedPing.pending : t.advancedPing.action}
      </button>
    </div>
  );
};
