import { useId, useState } from "react";
import { Save, X } from "lucide-react";
import type { ServerInfoResponse, OverwriteServerRequest } from "@/types";
import { useTranslation } from "@/i18n";
import { cn } from "@/cn";

interface ServerEditFormProps {
  server: ServerInfoResponse;
  isPending: boolean;
  error: string | null;
  onSave: (data: OverwriteServerRequest) => void;
  onCancel: () => void;
}

const inputClass =
  "w-full bg-app-elevated border border-border rounded-lg px-3 py-1.5 text-sm text-slate-200 focus:outline-none focus:ring-1 focus:ring-indigo-500 focus:border-indigo-500 transition-colors";

const labelClass = "text-xs text-slate-400 block mb-1";

function Toggle({ value, onChange, label }: { value: boolean; onChange: (v: boolean) => void; label: string }) {
  return (
    <div className="flex items-center justify-between">
      <span className="text-xs text-slate-400">{label}</span>
      <button
        type="button"
        role="switch"
        aria-checked={value}
        aria-label={label}
        onClick={() => onChange(!value)}
        className={cn("relative w-9 h-5 rounded-full transition-colors duration-150", value ? "bg-indigo-600" : "bg-border")}
      >
        <span
          className={cn(
            "absolute top-0.5 left-0.5 w-4 h-4 rounded-full bg-white shadow transition-transform duration-150 ease-out motion-reduce:transition-none",
            value ? "translate-x-4" : "translate-x-0",
          )}
        />
      </button>
    </div>
  );
}

const changed = <T,>(next: T, current: T): T | null => (next === current ? null : next);

export const ServerEditForm = ({ server, isPending, error, onSave, onCancel }: ServerEditFormProps) => {
  const { t } = useTranslation();
  const id = useId();
  const currentPing = server.ping !== null ? String(server.ping) : "";

  const [versionName, setVersionName] = useState(server.version_name);
  const [protocol, setProtocol] = useState(String(server.protocol));
  const [isOnlineMode, setIsOnlineMode] = useState(server.license);
  const [requiresMods, setRequiresMods] = useState(server.requires_mods);
  const [isOnline, setIsOnline] = useState(server.was_online);
  const [ping, setPing] = useState(currentPing);
  const [favicon, setFavicon] = useState(server.favicon ?? "");

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    const protocolNum = protocol.trim() === "" ? null : Number.parseInt(protocol, 10);
    onSave({
      server_id: server.id,
      port: null,
      version_name: versionName ? changed(versionName, server.version_name) : null,
      protocol: protocolNum === null || Number.isNaN(protocolNum) ? null : changed(protocolNum, server.protocol),
      is_online_mode: changed(isOnlineMode, server.license),
      requires_mods: changed(requiresMods, server.requires_mods),
      is_online: changed(isOnline, server.was_online),
      ping: ping && ping !== currentPing && /^\d+$/.test(ping) ? BigInt(ping) : null,
      favicon: favicon ? changed(favicon, server.favicon ?? "") : null,
      is_checked: null,
      join_status: null,
      is_crashed: null,
    });
  };

  return (
    <form onSubmit={handleSubmit} className="enter space-y-3">
      <div>
        <label htmlFor={`${id}-version`} className={labelClass}>
          {t.serverInfo.versionName}
        </label>
        <input id={`${id}-version`} type="text" value={versionName} onChange={(e) => setVersionName(e.target.value)} className={inputClass} />
      </div>

      <div>
        <label htmlFor={`${id}-protocol`} className={labelClass}>
          {t.serverInfo.protocol}
        </label>
        <input id={`${id}-protocol`} type="number" inputMode="numeric" value={protocol} onChange={(e) => setProtocol(e.target.value)} className={inputClass} />
      </div>

      <div>
        <label htmlFor={`${id}-ping`} className={labelClass}>
          {t.serverInfo.ping}
        </label>
        <input id={`${id}-ping`} type="number" min={0} inputMode="numeric" value={ping} onChange={(e) => setPing(e.target.value)} className={inputClass} />
      </div>

      <div>
        <label htmlFor={`${id}-favicon`} className={labelClass}>
          {t.serverInfo.favicon}
        </label>
        <input
          id={`${id}-favicon`}
          type="text"
          value={favicon}
          onChange={(e) => setFavicon(e.target.value)}
          placeholder="data:image/png;base64,..."
          className={cn(inputClass, "placeholder-faint")}
        />
      </div>

      <div className="pt-1 space-y-2.5">
        <Toggle label={t.serverInfo.licensed} value={isOnlineMode} onChange={setIsOnlineMode} />
        <Toggle label={t.serverInfo.modsRequired} value={requiresMods} onChange={setRequiresMods} />
        <Toggle label={t.serverInfo.isOnline} value={isOnline} onChange={setIsOnline} />
      </div>

      {error && (
        <p role="alert" className="enter text-xs text-red-400">
          {error}
        </p>
      )}

      <div className="flex gap-2 pt-1">
        <button
          type="button"
          onClick={onCancel}
          className="flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium bg-surface border border-border text-slate-400 hover:text-slate-200"
        >
          <X className="w-3 h-3" />
          {t.serverInfo.cancelEdit}
        </button>
        <button
          type="submit"
          disabled={isPending}
          className="flex-1 flex items-center justify-center gap-1.5 px-3 py-1.5 rounded-lg text-xs font-medium bg-indigo-600 hover:bg-indigo-500 text-white disabled:opacity-50"
        >
          <Save className="w-3 h-3" />
          {isPending ? t.common.loading : t.serverInfo.saveChanges}
        </button>
      </div>
    </form>
  );
};
