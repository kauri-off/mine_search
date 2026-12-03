import { useIsMutating, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Code } from "@connectrpc/connect";
import { advancedApi, errorCode, serverApi } from "@/api/client";
import { CopyButton, ErrorState, Spinner, StatusBlock } from "@/components";
import { PLAYER_STATUSES, PLAYER_STATUS_COLOR } from "@/constants/serverDetail";
import { playerWriteKey, refreshPlayerQueries } from "@/hooks/useServerStream";
import { useTranslation } from "@/i18n";
import type { UpdatePlayerRequest } from "@/types";
import { absoluteTime, relativeTime } from "@/utils/time";

type PlayerChange =
  | { kind: "permission"; playerId: number; level?: number }
  | { kind: "role"; body: UpdatePlayerRequest };

export const AdvancedPlayers = ({ serverId }: { serverId: number }) => {
  const { t } = useTranslation();
  const a = t.advanced;
  const queryClient = useQueryClient();
  const queryKey = ["advancedPlayers", serverId];
  const mutationKey = playerWriteKey(serverId);
  const isChanging = useIsMutating({ mutationKey }) > 0;
  const players = useQuery({
    queryKey,
    queryFn: ({ signal }) => advancedApi.listPlayers(serverId, signal),
    retry: (count, error) => count < 1 && errorCode(error) !== Code.Unimplemented,
  });
  const change = useMutation({
    mutationKey,
    mutationFn: (command: PlayerChange) => command.kind === "permission"
      ? advancedApi.setPermission(serverId, command.playerId, command.level)
      : serverApi.updatePlayer(command.body),
    onSuccess: async (_response, command) => {
      if (command.kind === "role") {
        await refreshPlayerQueries(queryClient, serverId, command.body);
      } else {
        await queryClient.cancelQueries({ queryKey });
        queryClient.setQueryData<Awaited<ReturnType<typeof advancedApi.listPlayers>>>(queryKey, (rows) =>
          rows?.map((row) => row.player.id === command.playerId
            ? { ...row, manualPermissionLevel: command.level }
            : row),
        );
        await queryClient.invalidateQueries({ queryKey });
      }
    },
  });

  if (players.isPending) return <Spinner className="w-5 h-5" />;
  if (players.isError) {
    return (
      <ErrorState
        compact
        message={errorCode(players.error) === Code.Unimplemented ? a.panelUnsupported : t.feedback.playersError}
        onRetry={() => players.refetch()}
      />
    );
  }
  if (players.data.length === 0) return <p className="text-sm text-faint">{t.playersTable.empty}</p>;

  const permissionLabel = (level: number | undefined) =>
    level !== undefined && a.permissionLevels[level] ? `${level} · ${a.permissionLevels[level]}` : a.unknown;
  return (
    <div className="space-y-2">
      {isChanging && <p role="status" className="text-sm text-muted">{a.savingPlayer}</p>}
      {change.isSuccess && <p role="status" className="text-sm text-muted">{t.feedback.saved}</p>}
      {change.isError && (
        <p role="alert" className="text-sm text-red-400">
          {errorCode(change.error) === Code.Unimplemented ? a.panelUnsupported : t.feedback.playerUpdateError}
        </p>
      )}
      <fieldset disabled={isChanging} className="min-w-0 overflow-x-auto disabled:opacity-70">
        <table className="w-full text-left text-sm">
          <caption className="sr-only">{a.serverPlayers}</caption>
          <thead>
            <tr className="border-b border-border text-muted [&>th]:pr-4 [&>th]:pb-2 [&>th]:text-xs [&>th]:font-medium">
              <th scope="col">{t.playersTable.name}</th>
              <th scope="col">{a.manualRole}</th>
              <th scope="col">{a.observedPermission}</th>
              <th scope="col">{a.manualPermission}</th>
              <th scope="col">{a.effectivePermission}</th>
            </tr>
          </thead>
          <tbody>
            {players.data.map(({ player, manualPermissionLevel, observedPermissionLevel, observedAt }) => (
              <tr key={player.id} className="border-b border-surface last:border-0 [&>td]:py-2 [&>td]:pr-4">
                <td>
                  <div className="flex items-center gap-2">
                    <span className="break-all">{player.name}</span>
                    <CopyButton text={player.name} />
                  </div>
                  <p className="text-xs text-faint" title={absoluteTime(player.last_seen_at, t.dateFnsLocale)}>
                    {relativeTime(player.last_seen_at, t.dateFnsLocale)}
                  </p>
                </td>
                <td>
                  <div role="group" aria-label={`${a.manualRole} · ${player.name}`} className="flex flex-wrap gap-1">
                    {PLAYER_STATUSES.map((status) => (
                      <StatusBlock
                        key={status}
                        label={t.playerStatus.values[status]}
                        active={player.status === status}
                        activeColor={PLAYER_STATUS_COLOR[status]}
                        onClick={() => {
                          if (player.status !== status) change.mutate({ kind: "role", body: { id: player.id, status } });
                        }}
                      />
                    ))}
                  </div>
                </td>
                <td className="min-w-36">
                  {permissionLabel(observedPermissionLevel)}
                  {observedAt && (
                    <time dateTime={observedAt} className="block text-xs text-faint">
                      {absoluteTime(observedAt, t.dateFnsLocale)}
                    </time>
                  )}
                </td>
                <td>
                  <select
                    aria-label={`${a.manualPermission} · ${player.name}`}
                    value={manualPermissionLevel ?? ""}
                    onChange={(event) => {
                      const value = event.currentTarget.value;
                      change.mutate({ kind: "permission", playerId: player.id, level: value === "" ? undefined : Number(value) });
                    }}
                    className="rounded-lg border border-border bg-surface px-2 py-1.5 text-sm"
                  >
                    <option value="">{a.noOverride}</option>
                    {a.permissionLevels.map((_label, level) => (
                      <option key={level} value={level}>{permissionLabel(level)}</option>
                    ))}
                  </select>
                </td>
                <td>{permissionLabel(manualPermissionLevel ?? observedPermissionLevel)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </fieldset>
    </div>
  );
};
