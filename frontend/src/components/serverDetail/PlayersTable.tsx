import { useState } from "react";
import { RefreshCw, Trash2 } from "lucide-react";
import type { PlayerResponse } from "@/types";
import { CopyButton, ErrorState } from "@/components";
import { PlayerPermission } from "@/components/PlayerPermission";
import { useTranslation } from "@/i18n";
import { absoluteTime, relativeTime } from "@/utils/time";
import { PingWorkerPicker } from "./PingWorkerPicker";

interface PlayersTableProps {
  players: PlayerResponse[] | undefined;
  isLoading?: boolean;
  isError?: boolean;
  refreshingNames: ReadonlySet<string>;
  onRetry?: () => void;
  onDeletePlayer: (playerId: number) => void;
  onRefreshPermissions: (workerId: string, names: string[]) => void;
}

const SkeletonRows = () => (
  <div aria-busy="true" className="animate-pulse">
    {Array.from({ length: 3 }).map((_, i) => (
      <div key={i} className="flex items-center justify-between py-2.5 px-1 border-b border-surface last:border-0">
        <div className="space-y-1.5">
          <div className="h-3.5 w-28 bg-surface rounded" />
          <div className="h-2.5 w-20 bg-surface rounded" />
        </div>
        <div className="h-5 w-36 bg-surface rounded" />
      </div>
    ))}
  </div>
);

export const PlayersTable = ({ players, isLoading, isError, refreshingNames, onRetry, onDeletePlayer, onRefreshPermissions }: PlayersTableProps) => {
  const { t } = useTranslation();
  const [confirmDeleteId, setConfirmDeleteId] = useState<number | null>(null);
  const [selectedNames, setSelectedNames] = useState<string[] | null>(null);
  const displayedNames = players?.map((player) => player.name) ?? [];
  const anyRefreshing = displayedNames.some((name) => refreshingNames.has(name));

  const refreshRow = (name: string) => {
    const pending = refreshingNames.has(name);
    return (
      <button
        type="button"
        onClick={() => setSelectedNames([name])}
        disabled={pending}
        aria-busy={pending}
        aria-label={`${t.permissionRefresh.action}: ${name}`}
        title={t.permissionRefresh.action}
        className="p-1 rounded text-faint hover:text-indigo-300 hover:bg-indigo-950/30 disabled:opacity-70"
      >
        <RefreshCw className={`w-3.5 h-3.5 ${pending ? "animate-spin" : ""}`} />
      </button>
    );
  };

  return (
    <div className="bg-panel border border-border rounded-xl p-5">
      <div className="flex items-center justify-between gap-3 mb-4">
        <h3 className="text-sm font-semibold text-slate-300">{t.playersTable.title}</h3>
        {(!isLoading && !isError) && (
          <button
            type="button"
            onClick={() => setSelectedNames(displayedNames)}
            disabled={displayedNames.length === 0 || anyRefreshing}
            className="flex items-center gap-1.5 px-2 py-1 rounded-lg text-xs text-muted hover:text-indigo-300 hover:bg-indigo-950/30 disabled:opacity-70"
          >
            <RefreshCw className="w-3.5 h-3.5" />
            {t.permissionRefresh.action}
          </button>
        )}
      </div>
      {selectedNames && (
        <div className="mb-4">
          <PingWorkerPicker
            capability="permissions"
            onCancel={() => setSelectedNames(null)}
            onSelect={(workerId) => {
              setSelectedNames(null);
              if (!selectedNames.some((name) => refreshingNames.has(name))) {
                onRefreshPermissions(workerId, selectedNames);
              }
            }}
          />
        </div>
      )}

      {isLoading ? (
        <SkeletonRows />
      ) : isError ? (
        <ErrorState compact message={t.feedback.playersError} onRetry={onRetry} />
      ) : players?.length ? (
        <div className="overflow-x-auto -mx-1">
          <table className="w-full text-sm min-w-full">
            <thead>
              <tr className="border-b border-border text-muted text-left">
                <th scope="col" className="pb-2.5 pl-1 text-xs font-medium">
                  {t.playersTable.name}
                </th>
                <th scope="col" className="pb-2.5 text-xs font-medium text-right">
                  {t.playersTable.permissionLevel}
                </th>
                <th scope="col" className="pb-2.5 pr-1 w-12">
                  <span className="sr-only">{t.permissionRefresh.rowActions}</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {players?.map((player) => (
                <tr key={player.id} className="border-b border-surface last:border-0 hover:bg-white/[0.02] transition-colors duration-150">
                  <td className="py-2.5 pl-1 pr-3">
                    <div className="flex items-center gap-2">
                      <div className="min-w-0">
                        <span className="text-slate-200 break-all">{player.name}</span>
                        <p className="text-xs text-faint mt-0.5" title={absoluteTime(player.last_seen_at, t.dateFnsLocale)}>
                          {relativeTime(player.last_seen_at, t.dateFnsLocale)}
                        </p>
                      </div>
                      <CopyButton text={player.name} />
                    </div>
                  </td>
                  <td className="py-2.5 px-2 text-right">
                    <PlayerPermission level={player.permission_level} />
                  </td>
                  <td className="py-2.5 pr-1">
                    <div className="flex items-center justify-end gap-1">
                      {refreshRow(player.name)}
                      {confirmDeleteId === player.id ? (
                        <div className="enter flex items-center gap-1" role="group" aria-label={t.playersTable.deleteConfirm}>
                          <button
                            type="button"
                            onClick={() => {
                              onDeletePlayer(player.id);
                              setConfirmDeleteId(null);
                            }}
                            className="px-1.5 py-0.5 rounded text-xs bg-red-900/40 text-red-300 hover:bg-red-600 hover:text-white"
                          >
                            {t.playersTable.deleteYes}
                          </button>
                          <button
                            type="button"
                            onClick={() => setConfirmDeleteId(null)}
                            className="px-1.5 py-0.5 rounded text-xs bg-surface text-slate-400 hover:text-slate-200"
                          >
                            {t.playersTable.deleteNo}
                          </button>
                        </div>
                      ) : (
                        <button
                          type="button"
                          onClick={() => setConfirmDeleteId(player.id)}
                          aria-label={`${t.playersTable.deletePlayer}: ${player.name}`}
                          title={t.playersTable.deletePlayer}
                          className="p-1 rounded text-faint hover:text-red-400 hover:bg-red-950/30"
                        >
                          <Trash2 className="w-3.5 h-3.5" />
                        </button>
                      )}
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        <p className="text-sm text-faint">{t.playersTable.empty}</p>
      )}
    </div>
  );
};
