import { useState } from "react";
import { Trash2 } from "lucide-react";
import type { PlayerResponse, PlayerStatus } from "@/types";
import { CopyButton, ErrorState, StatusBlock } from "@/components";
import { PLAYER_STATUSES, PLAYER_STATUS_COLOR } from "@/constants/serverDetail";
import { useTranslation } from "@/i18n";
import { absoluteTime, relativeTime } from "@/utils/time";

interface PlayersTableProps {
  players: PlayerResponse[] | undefined;
  isLoading?: boolean;
  isError?: boolean;
  isUpdatingStatus?: boolean;
  onRetry?: () => void;
  onUpdateStatus: (playerId: number, status: PlayerStatus) => void;
  onDeletePlayer: (playerId: number) => void;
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

export const PlayersTable = ({ players, isLoading, isError, isUpdatingStatus, onRetry, onUpdateStatus, onDeletePlayer }: PlayersTableProps) => {
  const { t } = useTranslation();
  const [confirmDeleteId, setConfirmDeleteId] = useState<number | null>(null);

  return (
    <div className="bg-panel border border-border rounded-xl p-5">
      <h3 className="text-sm font-semibold text-slate-300 mb-4">{t.playersTable.title}</h3>

      {isLoading ? (
        <SkeletonRows />
      ) : isError ? (
        <ErrorState compact message={t.feedback.playersError} onRetry={onRetry} />
      ) : players && players.length > 0 ? (
        <div className="overflow-x-auto -mx-1">
          <table className="w-full text-sm min-w-full">
            <thead>
              <tr className="border-b border-border text-muted text-left">
                <th scope="col" className="pb-2.5 pl-1 text-xs font-medium">
                  {t.playersTable.name}
                </th>
                <th scope="col" className="pb-2.5 text-xs font-medium text-right">
                  {t.playersTable.status}
                </th>
                <th scope="col" className="pb-2.5 pr-1 w-8">
                  <span className="sr-only">{t.playersTable.deletePlayer}</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {players.map((player) => (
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
                  <td className="py-2.5 px-2">
                    <fieldset disabled={isUpdatingStatus} className="flex items-center justify-end gap-1 disabled:opacity-70">
                      {PLAYER_STATUSES.map((status) => (
                        <StatusBlock
                          key={status}
                          label={t.playerStatus.values[status]}
                          active={player.status === status}
                          activeColor={PLAYER_STATUS_COLOR[status]}
                          onClick={() => {
                            if (player.status !== status) onUpdateStatus(player.id, status);
                          }}
                        />
                      ))}
                    </fieldset>
                  </td>
                  <td className="py-2.5 pr-1">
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
