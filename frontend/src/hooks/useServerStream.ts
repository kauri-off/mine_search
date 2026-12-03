import { useCallback, useEffect, useRef, useState } from "react";
import { replaceEqualDeep, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { Code } from "@connectrpc/connect";
import { errorCode, serverApi, type advancedApi } from "@/api/client";
import type { PlayerResponse, ServerInfoResponse, UpdatePlayerRequest } from "@/types";

const PING_FALLBACK_MS = 15_000;
const RECONNECT_MS = 2000;

export const serverUpdateKey = (serverId: number) => ["server-update", serverId];
export const serverSummaryKey = (serverId: number | undefined) => ["serverSummary", serverId];
export const playerWriteKey = (serverId: number) => ["serverPlayerWrite", serverId];

export async function invalidateServerSummary(queryClient: QueryClient, serverId: number) {
  const queryKey = serverSummaryKey(serverId);
  await queryClient.cancelQueries({ queryKey });
  await queryClient.invalidateQueries({ queryKey });
}

export async function refreshPlayerQueries(
  queryClient: QueryClient,
  serverId: number,
  confirmedRole?: UpdatePlayerRequest,
) {
  const rosterKey = ["playerList", serverId];
  const advancedRosterKey = ["advancedPlayers", serverId];
  const keys = [rosterKey, advancedRosterKey, ["players"]];
  await Promise.all(keys.map((queryKey) => queryClient.cancelQueries({ queryKey })));
  if (confirmedRole) {
    const updateRole = (player: PlayerResponse) =>
      player.id === confirmedRole.id ? { ...player, status: confirmedRole.status } : player;
    queryClient.setQueryData<PlayerResponse[]>(rosterKey, (players) => players?.map(updateRole));
    queryClient.setQueryData<Awaited<ReturnType<typeof advancedApi.listPlayers>>>(advancedRosterKey, (players) =>
      players?.map((row) => ({ ...row, player: updateRole(row.player) })),
    );
  }
  await Promise.all([
    ...keys.map((queryKey) => queryClient.invalidateQueries({ queryKey })),
    invalidateServerSummary(queryClient, serverId),
  ]);
}

export function useServerStream(serverId: number) {
  const queryClient = useQueryClient();
  const [isPinging, setIsPinging] = useState(false);
  const [missingId, setMissingId] = useState<number>();
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);

  const stopPing = useCallback(() => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
    setIsPinging(false);
  }, []);

  const startPing = useCallback(() => {
    setIsPinging(true);
    if (timer.current) clearTimeout(timer.current);
    timer.current = setTimeout(stopPing, PING_FALLBACK_MS);
  }, [stopPing]);

  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    let lastInfo: ServerInfoResponse | undefined;

    (async () => {
      while (!signal.aborted) {
        try {
          let isSnapshot = true;
          for await (const info of serverApi.streamServerInfo(serverId, signal)) {
            if (signal.aborted) return;
            const isUpdate = lastInfo !== undefined &&
              (!isSnapshot || replaceEqualDeep(lastInfo, info) !== lastInfo);
            isSnapshot = false;
            lastInfo = info;

            if (queryClient.isMutating({ mutationKey: serverUpdateKey(serverId) }) === 0) {
              queryClient.setQueryData<ServerInfoResponse>(["server", serverId], info);
            }
            if (!isUpdate) continue;
            queryClient.invalidateQueries({ queryKey: ["serverData", info.id] });
            queryClient.invalidateQueries({ queryKey: ["playerList", info.id] });
            void invalidateServerSummary(queryClient, info.id);
            stopPing();
          }
        } catch (e) {
          if (signal.aborted) return;
          if (errorCode(e) === Code.NotFound) {
            setMissingId(serverId);
            void queryClient.invalidateQueries({ queryKey: ["server", serverId], refetchType: "none" });
            void queryClient.invalidateQueries({ queryKey: ["servers"] });
            stopPing();
            return;
          }
        }
        if (signal.aborted) return;
        await new Promise((resolve) => setTimeout(resolve, RECONNECT_MS));
      }
    })();

    return () => {
      controller.abort();
      if (timer.current) clearTimeout(timer.current);
      timer.current = null;
    };
  }, [serverId, queryClient, stopPing]);

  return { isPinging, isMissing: missingId === serverId, startPing, stopPing };
}
